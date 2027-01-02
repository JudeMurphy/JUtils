//! `git log --oneline -5`, `git show REV:FILE` and `git rev-parse HEAD` without starting Git.
//! Reads refs, packs and settings only. None leaves the call to Git before any output:
//! every setting, file or name that could change the answer in another way ends here.
use std::cell::{OnceCell, RefCell};
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) mod difference;
mod edits;
mod entries;
mod graph;
pub(crate) mod grep;
mod ignored;
mod patch;
mod patterns;
mod picture;
mod places;
pub(crate) mod race;
mod reader;
pub(crate) mod search;
mod state;
pub(crate) mod status;

type Id = [u8; 20];
const LARGEST: usize = 8 << 20;
/// Git counts the commits of longer ways. What was read until then must not cost much more than
/// Git itself.
const FAR: usize = 4000;
const COMMIT: u8 = 1;
const TREE: u8 = 2;
const BLOB: u8 = 3;
const TAG: u8 = 4;

type Uncompress = unsafe extern "C" fn(
    out: *mut u8,
    size: *mut libc::c_ulong,
    data: *const u8,
    len: *mut libc::c_ulong,
) -> libc::c_int;

/// Linking zlib would load it for every other command too.
fn uncompress() -> Option<Uncompress> {
    static FOUND: OnceLock<Option<Uncompress>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: both names end in NUL. The library stays loaded, and the function has this type.
        unsafe {
            let zlib = libc::dlopen(c"/usr/lib/libz.1.dylib".as_ptr(), libc::RTLD_LAZY);
            if zlib.is_null() {
                return None;
            }
            let found = libc::dlsym(zlib, c"uncompress2".as_ptr());
            (!found.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, Uncompress>(found))
        }
    })
}

/// The output, and how many bytes of the data belong to it. None in the second place means that the
/// output needs more room.
fn inflate(data: &[u8], room: usize) -> Option<Option<(Vec<u8>, usize)>> {
    let mut out = vec![0; room];
    let mut size = room as libc::c_ulong;
    let mut used = data.len() as libc::c_ulong;
    let uncompress = uncompress()?;
    // SAFETY: both lengths are those of the buffers.
    match unsafe { uncompress(out.as_mut_ptr(), &mut size, data.as_ptr(), &mut used) } {
        0 => {
            out.truncate(size as usize);
            Some(Some((out, used as usize)))
        }
        // Z_BUF_ERROR
        -5 => Some(None),
        _ => None,
    }
}

/// The first bytes of the output.
fn start(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0; 32];
    let (mut size, mut used) = (out.len() as libc::c_ulong, data.len() as libc::c_ulong);
    let uncompress = uncompress()?;
    // SAFETY: both lengths are those of the buffers.
    let done = unsafe { uncompress(out.as_mut_ptr(), &mut size, data.as_ptr(), &mut used) };
    out.truncate(size as usize);
    // With Z_BUF_ERROR the output is full and there would be more.
    matches!(done, 0 | -5).then_some(out)
}

/// A number with its low bits first, seven in a byte. The first byte can have fewer.
fn number(bytes: &mut impl Iterator<Item = u8>, first: u32) -> Option<usize> {
    let mut b = bytes.next()?;
    let (mut number, mut shift) = (usize::from(b) & ((1 << first) - 1), first);
    while b & 0x80 != 0 {
        b = bytes.next()?;
        number |= usize::from(b & 0x7f).checked_shl(shift)?;
        shift += 7;
    }
    Some(number)
}

fn hex(text: &[u8]) -> Option<Id> {
    let mut id = [0; 20];
    if text.len() != 40 {
        return None;
    }
    for (byte, pair) in id.iter_mut().zip(text.chunks(2)) {
        // from_str_radix takes a sign too.
        if !pair.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(id)
}

fn text(id: &[u8]) -> String {
    let halves = id.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    halves
        .map(|half| char::from(b"0123456789abcdef"[usize::from(half)]))
        .collect()
}

/// Opens a file to read it, with its length. A named pipe is an error at once, as there may never
/// be anybody who writes to it.
fn opened(path: &Path) -> std::io::Result<(File, u64)> {
    let mut options = File::options();
    let file = options
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if meta.file_type().is_fifo() {
        return Err(ErrorKind::Unsupported.into());
    }
    Ok((file, meta.len()))
}

/// Git takes a folder for a repository only when it can enter these two.
fn enters(common: &Path) -> bool {
    ["objects", "refs"].into_iter().all(|name| {
        let path = common.join(name);
        let open = |path: CString| {
            // SAFETY: the path ends with NUL.
            unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
        };
        path.is_dir() && CString::new(path.into_os_string().into_vec()).is_ok_and(open)
    })
}

/// A small text file. The outer None is an error, the inner one a missing file.
fn small(path: &Path) -> Option<Option<Vec<u8>>> {
    Some(kept(path)?.map(|(text, _)| text))
}

/// The same with the open file.
fn kept(path: &Path) -> Option<Option<(Vec<u8>, File)>> {
    let (file, len) = match opened(path) {
        Ok(found) => found,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Some(None);
        }
        Err(_) => return None,
    };
    let len = len.min(LARGEST as u64);
    // With room to spare one call reads it all and the next one finds the end.
    let mut data = Vec::with_capacity(len as usize + 32);
    (&file).take(LARGEST as u64).read_to_end(&mut data).ok()?;
    (data.len() < LARGEST).then_some(Some((data, file)))
}

/// Whether something has this name, as Git asks it. None is an error that Git ends with.
fn there(path: &Path) -> Option<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Some(true),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Some(false),
        Err(_) => None,
    }
}

fn missing(path: &Path) -> bool {
    there(path) == Some(false)
}

struct Pack {
    index: File,
    path: PathBuf,
    /// For each first byte of a name, how many names there are up to its last one.
    ends: Vec<usize>,
    /// Those names, read when one of them is needed.
    names: Vec<OnceLock<Option<Vec<u8>>>>,
    /// The file with the objects and its length, opened with the first object.
    data: OnceLock<Option<(File, u64)>>,
}

/// What a pack holds at one place.
enum Record {
    Object(u8),
    /// The steps from another object to this one. That one is at this place in the same pack.
    From(u64),
    /// The same, with the name of the other object.
    Named(Id),
}

impl Pack {
    fn open(path: PathBuf) -> Option<Self> {
        let (index, len) = opened(&path).ok()?;
        let mut head = [0; 8 + 1024];
        index.read_exact_at(&mut head, 0).ok()?;
        let (start, rows) = head.split_at(8);
        let rows = rows.as_chunks::<4>().0.iter();
        let ends: Vec<_> = rows.map(|row| u32::from_be_bytes(*row) as usize).collect();
        let count = ends[255] as u64;
        let whole = 8 + 1024 + count * 28 + 40;
        let good = start == b"\xfftOc\0\0\0\x02" && ends.is_sorted();
        // Places behind the first 2 GiB have a table of their own, but never the first object.
        let most = whole + count.saturating_sub(1) * 8;
        (good && (whole..=most).contains(&len)).then(|| Self {
            index,
            path: path.with_extension("pack"),
            ends,
            names: vec![OnceLock::new(); 256],
            data: OnceLock::new(),
        })
    }

    fn count(&self) -> usize {
        self.ends[255]
    }

    /// The names that start with this byte, and the place of the first one.
    fn names(&self, first: u8) -> Option<(usize, &[Id])> {
        let first = usize::from(first);
        let low = first.checked_sub(1).map_or(0, |before| self.ends[before]);
        let names = self.names[first].get_or_init(|| {
            let size = (self.ends[first] - low) * 20;
            // A file with a hole can claim more names than the memory holds.
            if size > LARGEST {
                return None;
            }
            let mut names = vec![0; size];
            let at = 8 + 1024 + low as u64 * 20;
            self.index.read_exact_at(&mut names, at).ok()?;
            Some(names)
        });
        Some((low, names.as_ref()?.as_chunks().0))
    }

    /// The inner None is a pack without this object.
    fn find(&self, id: &Id) -> Option<Option<u64>> {
        let (low, names) = self.names(id[0])?;
        let Ok(at) = names.binary_search(id) else {
            return Some(None);
        };
        let start = 8 + 1024 + self.count() as u64 * 24;
        let mut place = [0; 4];
        self.index
            .read_exact_at(&mut place, start + (low + at) as u64 * 4)
            .ok()?;
        let place = u32::from_be_bytes(place);
        // Larger packs have a second table.
        (place < 1 << 31).then_some(Some(place.into()))
    }

    /// The file with the objects and its length.
    fn data(&self) -> Option<&(File, u64)> {
        let open = || {
            let (file, end) = opened(&self.path).ok()?;
            let mut head = [0; 12];
            file.read_exact_at(&mut head, 0).ok()?;
            let count = (self.count() as u32).to_be_bytes();
            // The checksum of a pack is its end, and stands in its index too.
            let (mut sum, mut known) = ([0; 20], [0; 20]);
            file.read_exact_at(&mut sum, end.checked_sub(20)?).ok()?;
            let at = self.index.metadata().ok()?.len().checked_sub(40)?;
            self.index.read_exact_at(&mut known, at).ok()?;
            let fits = head[..] == [*b"PACK", [0, 0, 0, 2], count].concat() && sum == known;
            fits.then_some((file, end))
        };
        self.data.get_or_init(open).as_ref()
    }

    /// How many bytes an object has. Like Git this reads only the start of its record.
    fn size(&self, at: u64) -> Option<usize> {
        let (file, end) = self.data()?;
        let mut head = [0; 1024];
        let n = usize::try_from(end.checked_sub(at)?).ok()?.min(head.len());
        file.read_exact_at(&mut head[..n], at).ok()?;
        let mut rest = head[..n].iter().copied();
        let size = number(&mut rest, 4)?;
        match head[0] >> 4 & 7 {
            1..=4 => return Some(size),
            // The place of another object, or its name.
            6 => while rest.next()? & 0x80 != 0 {},
            7 => drop(rest.nth(19)?),
            _ => return None,
        }
        // The steps from there start with the sizes of both.
        let steps = start(&head[n - rest.len()..n])?;
        let mut steps = steps.iter().copied();
        number(&mut steps, 7)?;
        number(&mut steps, 7)
    }

    /// None also for more than `most` bytes.
    fn record(&self, at: u64, most: usize) -> Option<(Record, Vec<u8>)> {
        let (file, end) = self.data()?;
        // Room for a whole commit.
        let mut start = [0; 1024];
        let n = usize::try_from(end.checked_sub(at)?).ok()?.min(start.len());
        file.read_exact_at(&mut start[..n], at).ok()?;
        let start = &start[..n];
        let head = Head::read(start, at, most)?;
        let at = at + head.start as u64;
        let most = head.most().min(usize::try_from(end - at).ok()?);
        if let Some(data) = start.get(head.start..head.start + most) {
            return head.record(data);
        }
        let mut more = vec![0; most];
        file.read_exact_at(&mut more, at).ok()?;
        head.record(&more)
    }
}

/// The first bytes of an object in a pack.
struct Head {
    record: Record,
    /// Where its data starts.
    start: usize,
    /// The length of its data without compression.
    size: usize,
}

impl Head {
    /// `at` is the place of the object in its pack. None also for more than `most` bytes.
    fn read(head: &[u8], at: u64, most: usize) -> Option<Self> {
        let mut next = 0;
        let mut byte = || {
            next += 1;
            head.get(next - 1).copied()
        };
        let mut b = byte()?;
        let kind = b >> 4 & 7;
        let mut size = usize::from(b & 15);
        let mut shift = 4;
        while b & 0x80 != 0 {
            b = byte()?;
            size |= usize::from(b & 0x7f).checked_shl(shift)?;
            shift += 7;
        }
        let record = match kind {
            1..=4 => Record::Object(kind),
            6 => {
                b = byte()?;
                let mut back = u64::from(b & 0x7f);
                while b & 0x80 != 0 {
                    b = byte()?;
                    back = back.checked_add(1)?.checked_mul(128)? | u64::from(b & 0x7f);
                }
                Record::From(at.checked_sub(back).filter(|_| back > 0)?)
            }
            7 => {
                let id = head.get(next..next + 20)?;
                next += 20;
                Record::Named(id.try_into().ok()?)
            }
            _ => return None,
        };
        (size <= most).then_some(Self {
            record,
            start: next,
            size,
        })
    }

    /// Data that does not get smaller grows by less than this.
    fn most(&self) -> usize {
        self.size + self.size / 1000 + 128
    }

    fn record(self, data: &[u8]) -> Option<(Record, Vec<u8>)> {
        let data = &data[..data.len().min(self.most())];
        let (data, _) = inflate(data, self.size.max(1))??;
        (data.len() == self.size).then_some((self.record, data))
    }
}

/// The result of one step of a pack's chain, up to `most` bytes.
fn patched(base: &[u8], delta: &[u8], most: usize) -> Option<Vec<u8>> {
    let mut rest = delta.iter().copied();
    let mut size = || {
        let (mut size, mut shift) = (0usize, 0);
        loop {
            let b = rest.next()?;
            size |= usize::from(b & 0x7f).checked_shl(shift)?;
            shift += 7;
            if b & 0x80 == 0 {
                return Some(size);
            }
        }
    };
    let (before, after) = (size()?, size()?);
    if before != base.len() || after > most {
        return None;
    }
    let mut out = Vec::with_capacity(after);
    while let Some(b) = rest.next() {
        // Without this a few bytes could ask for all the memory there is.
        if out.len() > after {
            return None;
        }
        if b & 0x80 == 0 {
            let old = out.len();
            out.extend(rest.by_ref().take(usize::from(b)));
            if b == 0 || out.len() - old != usize::from(b) {
                return None;
            }
            continue;
        }
        let mut part = |bits: std::ops::Range<u32>| {
            let mut value = 0;
            for (i, bit) in bits.enumerate() {
                if b >> bit & 1 == 1 {
                    value |= usize::from(rest.next()?) << (8 * i);
                }
            }
            Some(value)
        };
        let from = part(0..4)?;
        let len = match part(4..7)? {
            0 => 0x10000,
            len => len,
        };
        out.extend_from_slice(base.get(from..from + len)?);
    }
    (out.len() == after).then_some(out)
}

/// An object as it is in a file of its own.
fn unpacked(whole: &[u8], most: usize) -> Option<(u8, Vec<u8>)> {
    let mut room = (whole.len() * 4).max(4096);
    let data = loop {
        if room > most {
            return None;
        }
        match inflate(whole, room)? {
            // Git takes no object with something behind its end.
            Some((data, used)) => break (used == whole.len()).then_some(data)?,
            None => room *= 2,
        }
    };
    let end = memchr::memchr(0, &data)?;
    let (kind, size) = std::str::from_utf8(&data[..end]).ok()?.split_once(' ')?;
    let kind = match kind {
        "commit" => COMMIT,
        "tree" => TREE,
        "blob" => BLOB,
        "tag" => TAG,
        _ => return None,
    };
    let body = &data[end + 1..];
    (size.parse() == Ok(body.len())).then(|| (kind, body.to_vec()))
}

struct Objects {
    folder: PathBuf,
    packs: Vec<Pack>,
    /// Whether a multi-pack-index names the objects of several packs.
    joined: bool,
    /// For each first byte, the names of the objects outside of packs, in their order. A folder is
    /// read when one of them is needed.
    loose: Vec<OnceLock<Option<Vec<Id>>>>,
}

impl Objects {
    fn open(folder: PathBuf) -> Option<Self> {
        // Objects of another repository.
        if !missing(&folder.join("info/alternates")) {
            return None;
        }
        let (mut packs, mut joined) = (Vec::new(), false);
        match fs::read_dir(folder.join("pack")) {
            Ok(entries) => {
                for entry in entries {
                    let path = entry.ok()?.path();
                    match path.extension().and_then(OsStr::to_str) {
                        Some("idx") => packs.push(Pack::open(path)?),
                        // Objects that a server still holds, and a chain of such lists.
                        Some("promisor" | "d") => return None,
                        _ => joined |= path.ends_with("multi-pack-index"),
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        Some(Self {
            folder,
            packs,
            joined,
            loose: vec![OnceLock::new(); 256],
        })
    }

    /// The pack that holds an object and its place there. The inner None is one without a pack.
    fn place(&self, id: &Id) -> Option<Option<(&Pack, u64)>> {
        for pack in &self.packs {
            if let Some(at) = pack.find(id)? {
                return Some(Some((pack, at)));
            }
        }
        Some(None)
    }

    fn read(&self, id: &Id) -> Option<(u8, Vec<u8>)> {
        self.built(id, LARGEST, |id| self.outside(id, LARGEST))
    }

    /// The bytes of a file, up to this many.
    fn blob(&self, id: &Id, most: usize) -> Option<Vec<u8>> {
        let (kind, data) = self.built(id, most, |id| self.outside(id, most))?;
        (kind == BLOB).then_some(data)
    }

    /// How many bytes a file has. Git ends when it cannot find it.
    fn size(&self, id: &Id) -> Option<usize> {
        if let Some((pack, at)) = self.place(id)? {
            return pack.size(at);
        }
        let name = text(id);
        let head = start(&small(&self.folder.join(&name[..2]).join(&name[2..]))??)?;
        let end = memchr::memchr(0, &head)?;
        let size = head[..end].strip_prefix(b"blob ")?;
        std::str::from_utf8(size).ok()?.parse().ok()
    }

    /// The same without opening a file: None for an object that has one of its own.
    fn packed(&self, id: &Id) -> Option<(u8, Vec<u8>)> {
        self.built(id, LARGEST, |_| None)
    }

    fn built(
        &self,
        id: &Id,
        most: usize,
        outside: impl Fn(&Id) -> Option<(u8, Vec<u8>)>,
    ) -> Option<(u8, Vec<u8>)> {
        let mut place = self.place(id)?;
        let (mut last, mut steps, mut total) = (*id, Vec::new(), 0);
        let (kind, mut data) = loop {
            let Some((pack, at)) = place else {
                break outside(&last)?;
            };
            let (record, data) = pack.record(at, most)?;
            match record {
                Record::Object(kind) => break (kind, data),
                Record::From(at) => place = Some((pack, at)),
                Record::Named(id) => {
                    place = self.place(&id)?;
                    last = id;
                }
            }
            total += data.len();
            steps.push(data);
            // Git itself makes chains of at most 50 steps, 250 with `gc --aggressive`.
            if steps.len() > 300 || total > 4 * LARGEST {
                return None;
            }
        };
        for step in steps.iter().rev() {
            data = patched(&data, step, most)?;
        }
        Some((kind, data))
    }

    /// An object that has a file of its own.
    fn outside(&self, id: &Id, most: usize) -> Option<(u8, Vec<u8>)> {
        let name = text(id);
        unpacked(
            &small(&self.folder.join(&name[..2]).join(&name[2..]))??,
            most,
        )
    }
    /// The names of the objects outside of packs that start with this byte.
    fn loose(&self, first: u8) -> Option<&[Id]> {
        let read = || {
            let mut ids = Vec::new();
            let start = text(&[first]);
            let entries = match fs::read_dir(self.folder.join(&start)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == ErrorKind::NotFound => return Some(ids),
                Err(_) => return None,
            };
            for entry in entries {
                let name = entry.ok()?.file_name();
                ids.extend(hex(&[start.as_bytes(), name.as_bytes()].concat()));
            }
            ids.sort_unstable();
            Some(ids)
        };
        self.loose[usize::from(first)].get_or_init(read).as_deref()
    }

    /// The length of a short name in this repository, before looking for equal ones.
    fn shortest(&self) -> Option<usize> {
        let length = |count: usize| {
            let bits = (usize::BITS - count.leading_zeros()) as usize;
            bits.div_ceil(2).max(7)
        };
        // Git leaves out the objects outside of packs. One in two packs counts twice, unless a
        // multi-pack-index joins them, and then both ways have to agree.
        let counts = || self.packs.iter().map(Pack::count);
        let all = length(counts().sum());
        if self.joined {
            let (file, _) = opened(&self.folder.join("pack/multi-pack-index")).ok()?;
            let fewest = joined(&file)?.max(counts().max()?);
            return (length(fewest) == all).then_some(all);
        }
        Some(all)
    }

    /// Shortest name of an object that no other one starts with.
    fn short(&self, id: &Id, mut len: usize) -> Option<usize> {
        let packs = self.packs.iter().map(|pack| Some(pack.names(id[0])?.1));
        for names in packs.chain([self.loose(id[0])]) {
            let names = names?;
            // They are in order, so the ones beside it are the most alike.
            let at = names.partition_point(|name| name < id);
            let after = at + usize::from(names.get(at) == Some(id));
            let near = at.checked_sub(1).into_iter().chain([after]);
            for name in near.filter_map(|at| names.get(at)) {
                let same = name.iter().zip(id).take_while(|(a, b)| a == b).count();
                // A pack can hold an object twice. Git then looks beside one of them only.
                let half = name.get(same)? >> 4 == id[same] >> 4;
                len = len.max(same * 2 + usize::from(half) + 1);
            }
        }
        Some(len)
    }

    /// The only object whose name starts like this. None also for what cannot be such a start.
    fn only(&self, start: &str) -> Option<Id> {
        let first = u8::from_str_radix(start.get(..2)?, 16).ok()?;
        let digits = start.chars().map(|digit| digit.to_digit(16));
        let digits = digits.collect::<Option<Vec<_>>>()?;
        if digits.len() > 40 {
            return None;
        }
        let like = |id: &&Id| {
            digits.iter().enumerate().all(|(i, digit)| {
                let half = [id[i / 2] >> 4, id[i / 2] & 15][i % 2];
                u32::from(half) == *digit
            })
        };
        let mut found = self.loose(first)?.iter().filter(like).collect::<Vec<_>>();
        for pack in &self.packs {
            found.extend(pack.names(first)?.1.iter().filter(like));
        }
        let id = found.first()?;
        found.iter().all(|other| other == id).then_some(**id)
    }
}

/// The number of objects in a multi-pack-index.
fn joined(file: &File) -> Option<usize> {
    let mut head = [0; 12];
    file.read_exact_at(&mut head, 0).ok()?;
    if head[..6] != *b"MIDX\x01\x01" {
        return None;
    }
    for i in 0..u64::from(head[6]) {
        let mut row = [0; 12];
        file.read_exact_at(&mut row, 12 + i * 12).ok()?;
        if row[..4] == *b"OIDF" {
            let at = u64::from_be_bytes(row[4..].try_into().ok()?);
            let mut count = [0; 4];
            let last = at.checked_add(255 * 4)?;
            file.read_exact_at(&mut count, last).ok()?;
            return Some(u32::from_be_bytes(count) as usize);
        }
    }
    None
}

/// What `HEAD` says. None for a symbolic link, the old form of a branch.
fn head(own: &Path) -> Option<Vec<u8>> {
    let path = own.join("HEAD");
    if fs::symlink_metadata(&path).ok()?.is_symlink() {
        return None;
    }
    small(&path)?
}

/// The folder that all working trees of a repository share. Git ends at an empty name.
fn common(own: &Path) -> Option<PathBuf> {
    let Some(line) = small(&own.join("commondir"))? else {
        return Some(own.to_owned());
    };
    let line = line.trim_ascii_end();
    (!line.is_empty()).then(|| own.join(OsStr::from_bytes(line)))
}

/// The list of references that have no file of their own.
struct Packed {
    /// What tells the file of the list from a later one. None is a missing file.
    file: Option<(u64, i64, i64)>,
    rows: Vec<u8>,
}

impl Packed {
    fn file(common: &Path) -> Option<Option<(u64, i64, i64)>> {
        match fs::metadata(common.join("packed-refs")) {
            Ok(meta) => Some(Some((meta.ino(), meta.ctime(), meta.ctime_nsec()))),
            Err(e) if e.kind() == ErrorKind::NotFound => Some(None),
            Err(_) => None,
        }
    }

    fn read(common: &Path) -> Option<Self> {
        // The look at the file comes first, so a list that is written meanwhile is read again.
        let file = Self::file(common)?;
        let rows = small(&common.join("packed-refs"))?.unwrap_or_default();
        // History that is replaced.
        let usual = memchr::memmem::find(&rows, b" refs/replace/").is_none();
        usual.then_some(Self { file, rows })
    }
}

struct Repository {
    /// The folder of the files.
    tree: PathBuf,
    /// The folder of this working tree, and the one that all of them share.
    own: PathBuf,
    common: PathBuf,
    packed: RefCell<Packed>,
    /// The history of a shallow clone ends with these commits, and this is their list.
    last: Vec<Id>,
    list: Option<File>,
    /// Opened with the first object, a name alone needs none.
    objects: OnceCell<Option<Objects>>,
    abbrev: Option<usize>,
    ignore_case: bool,
    links: Links,
}

/// The settings of branches and servers: section, name, key and value.
type Links = Vec<[String; 4]>;

/// Settings that change nothing in these answers. All others leave the call to Git.
fn harmless(key: &str, value: &str) -> bool {
    let (section, rest) = key.split_once('.').unwrap_or((key, ""));
    match section {
        "user" | "author" | "committer" | "credential" | "remote" | "branch" | "url" | "http"
        | "push" | "pull" | "fetch" | "merge" | "rebase" | "commit" | "tag" | "filter" | "lfs"
        | "alias" | "init" | "gc" | "maintenance" | "submodule" | "receive" | "transfer"
        | "advice" | "rerere" | "stash" | "status" | "protocol" | "pack" | "difftool"
        | "mergetool" | "gui" | "gitk" | "sequence" | "clone" | "checkout" | "am" | "apply"
        | "help" | "hook" | "blame" | "clean" | "worktree" => true,
        "core" => match rest {
            "repositoryformatversion" => matches!(value, "0" | "1"),
            "bare" => value == "false",
            "filemode" | "ignorecase" | "logallrefupdates" | "precomposeunicode" | "editor"
            | "excludesfile" | "attributesfile" | "hookspath" | "autocrlf" | "safecrlf" | "eol"
            | "fsmonitor" | "untrackedcache" | "symlinks" | "sshcommand" | "askpass"
            | "whitespace" | "quotepath" | "pager" | "abbrev" | "preloadindex" | "fsync"
            | "commitgraph" | "multipackindex" | "compression" | "trustctime" | "checkstat" => true,
            _ => false,
        },
        "extensions" => rest == "worktreeconfig" && matches!(value, "true" | "false"),
        // Colors in a pipe come only with this word.
        "color" => matches!(value, "auto" | "true" | "false" | "never"),
        // A program that turns a file into text.
        "diff" => rest != "textconv",
        _ => false,
    }
}

/// Whether the quotes of a value are closed and its escapes known. Git ends at any other one.
fn complete(value: &str) -> bool {
    let (mut quoted, mut bytes) = (false, value.bytes());
    while let Some(b) = bytes.next() {
        match b {
            b'"' => quoted = !quoted,
            b'\\' => {
                if !matches!(bytes.next(), Some(b'n' | b't' | b'b' | b'\\' | b'"')) {
                    return false;
                }
            }
            b'#' | b';' if !quoted => break,
            _ => {}
        }
    }
    !quoted
}

/// Every setting of one file. None for a line that is not in the usual form.
fn settings(
    path: &Path,
    abbrev: &mut Option<usize>,
    tree: &mut bool,
    status: bool,
    ignore_case: &mut bool,
    links: &mut Links,
) -> Option<()> {
    let Some(data) = small(path)? else {
        return Some(());
    };
    let (mut section, mut own) = (String::new(), String::new());
    for line in std::str::from_utf8(&data).ok()?.lines() {
        let line = line.trim_matches([' ', '\t']);
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(head) = line.strip_prefix('[') {
            // Includes and all rare forms of a section end here.
            let head = head.strip_suffix(']')?;
            let name = head.split(' ').next()?;
            let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
            if name.is_empty() || !name.chars().all(plain) || head.contains('\\') {
                return None;
            }
            let sub = head[name.len()..].trim_start_matches(' ');
            let quoted = sub.len() > 1 && sub.starts_with('"') && sub.ends_with('"');
            // Behind a space Git wants a second name.
            if head != name && (!quoted || sub.matches('"').count() != 2) {
                return None;
            }
            section = name.to_ascii_lowercase();
            own = sub.trim_matches('"').to_owned();
            // With a second name these are other sections.
            if !sub.is_empty() && matches!(section.as_str(), "core" | "extensions") {
                return None;
            }
            continue;
        }
        if line.ends_with('\\') || section.is_empty() {
            return None;
        }
        // A key alone means true.
        let (key, value) = line.split_once('=').unwrap_or((line, "true"));
        let key = key.trim_end_matches([' ', '\t']);
        let value = value.trim_start_matches([' ', '\t']);
        if !key.starts_with(|c: char| c.is_ascii_alphabetic())
            || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return None;
        }
        let word = key.to_ascii_lowercase();
        let key = format!("{section}.{word}");
        let known = harmless(&key, value) && (!status || status::setting(&key, value));
        if !known || !complete(value) {
            return None;
        }
        match key.as_str() {
            "core.abbrev" => {
                // A zero at the start makes it an octal number.
                if value.starts_with(['0', '+']) {
                    return None;
                }
                let len = value.parse().ok().filter(|len| (4..=40).contains(len))?;
                *abbrev = Some(len);
            }
            "extensions.worktreeconfig" => *tree = value != "false",
            "core.ignorecase" => *ignore_case = value == "true",
            "branch.remote" | "branch.merge" | "remote.fetch" | "remote.url" => {
                links.push([section.clone(), own.clone(), word, value.to_owned()]);
            }
            _ => {}
        }
    }
    Some(())
}

/// The variables of the caller that Git reads. A shell that asks here has its own.
pub(crate) struct Variables(Vec<(OsString, OsString)>);

impl Variables {
    pub(crate) fn new(all: impl Iterator<Item = (OsString, OsString)>) -> Self {
        const OTHERS: [&str; 9] = [
            "PATH",
            "HOME",
            "XDG_CONFIG_HOME",
            "DEVELOPER_DIR",
            "LANGUAGE",
            "LC_ALL",
            "LC_MESSAGES",
            "LANG",
            "COLUMNS",
        ];
        let read = |key: &OsStr| {
            key.as_bytes().starts_with(b"GIT_") || OTHERS.iter().any(|other| key == *other)
        };
        Self(all.filter(|(key, _)| read(key)).collect())
    }

    fn get(&self, key: &str) -> Option<&OsStr> {
        let found = self.0.iter().find(|(name, _)| name == key);
        found.map(|(_, value)| value.as_os_str())
    }

    /// The Git that a call without a path starts.
    fn git(&self) -> Option<PathBuf> {
        std::env::split_paths(self.get("PATH")?)
            .map(|folder| folder.join("git"))
            .find(|git| git.is_file())
    }

    /// No variable that changes what these commands read or write.
    fn usual(&self) -> bool {
        let known = |key: &OsStr| {
            let key = key.as_bytes();
            !key.starts_with(b"GIT_")
                || [
                    &b"GIT_EDITOR"[..],
                    b"GIT_SEQUENCE_EDITOR",
                    b"GIT_PAGER",
                    b"GIT_OPTIONAL_LOCKS",
                    b"GIT_TERMINAL_PROMPT",
                    b"GIT_ASKPASS",
                    b"GIT_SSH",
                    b"GIT_SSH_COMMAND",
                    b"GIT_CONFIG_GLOBAL",
                ]
                .contains(&key)
                || key.starts_with(b"GIT_AUTHOR_")
                || key.starts_with(b"GIT_COMMITTER_")
        };
        self.0.iter().all(|(key, value)| {
            known(key)
                || !crate::SESSION
                    && !crate::EMBEDDED
                    && key == "GIT_CONFIG_NOSYSTEM"
                    && value == "1"
        })
    }
}

/// The settings of the machine for this Git.
fn system(git: &Path, vars: &Variables) -> Option<Vec<PathBuf>> {
    let git = fs::canonicalize(git).ok()?;
    if git == Path::new("/usr/bin/git") {
        let real = Path::new(crate::git_config::apple_git());
        // Without Xcode it is not known which one `/usr/bin/git` starts.
        let folder = real.parent()?.parent()?;
        let known = real != git && vars.get("DEVELOPER_DIR").is_none();
        return known.then(|| {
            vec![
                folder.join("share/git-core/gitconfig"),
                "/etc/gitconfig".into(),
            ]
        });
    }
    // PREFIX/Cellar/git/VERSION/bin/git
    let version = git.parent()?.parent()?;
    let cellar = version.parent()?.parent()?;
    let known = cellar.ends_with("Cellar")
        && git.ends_with("bin/git")
        && version.file_name()?.to_str()?.starts_with("2.");
    known.then(|| vec![cellar.with_file_name("etc").join("gitconfig")])
}

impl Repository {
    fn open(start: &Path, program: &Path, vars: &Variables, status: bool) -> Option<Self> {
        // SAFETY: geteuid has no conditions.
        let user = unsafe { libc::geteuid() };
        let start = fs::canonicalize(start).ok()?;
        let device = fs::metadata(&start).ok()?.dev();
        let mut found = None;
        for folder in start.ancestors() {
            if fs::metadata(folder).ok()?.dev() != device {
                return None;
            }
            // Inside of a repository without a working tree, or of `.git` itself.
            if !missing(&folder.join("HEAD")) && !missing(&folder.join("objects")) {
                return None;
            }
            let git = folder.join(".git");
            match fs::symlink_metadata(&git) {
                Ok(meta) if meta.is_symlink() => return None,
                Ok(meta) => {
                    found = Some((folder, git, meta));
                    break;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        let (tree, git, meta) = found?;
        let own = if meta.is_dir() {
            git
        } else {
            let data = small(&git)??;
            let line = data.strip_prefix(b"gitdir: ")?.trim_ascii_end();
            tree.join(OsStr::from_bytes(line))
        };
        let common = common(&own)?;
        // Git trusts only the files of the caller here.
        if meta.uid() != user {
            return None;
        }
        for path in [tree, &own, &common] {
            if user == 0 || fs::metadata(path).ok()?.uid() != user {
                return None;
            }
        }
        let mut abbrev = None;
        let mut extra = false;
        // Git opens these from the top of the working tree, not from the current folder.
        let near = |name: &str| {
            let path = vars.get(name).unwrap_or_default();
            !path.is_empty() && Path::new(path).is_relative()
        };
        if near("GIT_CONFIG_GLOBAL") || near("XDG_CONFIG_HOME") || near("HOME") {
            return None;
        }
        let home = Path::new(vars.get("HOME").filter(|home| !home.is_empty())?);
        // Validate the executable even when Git skips the system config.
        // System attributes still apply independently of this setting.
        let mut files = system(program, vars)?;
        if vars.get("GIT_CONFIG_NOSYSTEM") == Some(OsStr::new("1")) {
            files.clear();
        }
        match vars.get("GIT_CONFIG_GLOBAL") {
            Some(file) => files.push(file.into()),
            None => {
                files.push(match vars.get("XDG_CONFIG_HOME") {
                    Some(folder) if !folder.is_empty() => Path::new(folder).join("git/config"),
                    _ => home.join(".config/git/config"),
                });
                files.push(home.join(".gitconfig"));
            }
        }
        files.push(common.join("config"));
        let (mut ignore_case, mut links) = (false, Links::new());
        for file in files {
            settings(
                &file,
                &mut abbrev,
                &mut extra,
                status,
                &mut ignore_case,
                &mut links,
            )?;
        }
        if extra {
            settings(
                &own.join("config.worktree"),
                &mut abbrev,
                &mut extra,
                status,
                &mut ignore_case,
                &mut links,
            )?;
        }
        // Git looks for these before it takes a folder as a repository.
        let head = head(&own)?;
        let head = head.trim_ascii_end();
        if !head.starts_with(b"ref: refs/") && hex(head).is_none() || !enters(&common) {
            return None;
        }
        // History that is replaced.
        for name in ["info/grafts", "refs/replace", "reftable"] {
            if !missing(&common.join(name)) {
                return None;
            }
        }
        let packed = RefCell::new(Packed::read(&common)?);
        let (last, list) = kept(&common.join("shallow"))?.unzip();
        // Git ends with an error at an empty line.
        let last = last
            .unwrap_or_default()
            .split_inclusive(|&b| b == b'\n')
            .map(|line| hex(line.strip_suffix(b"\n").unwrap_or(line)))
            .collect::<Option<_>>()?;
        Some(Self {
            last,
            list,
            tree: tree.to_owned(),
            objects: OnceCell::new(),
            own,
            common,
            packed,
            abbrev,
            ignore_case,
            links,
        })
    }

    fn objects(&self) -> Option<&Objects> {
        self.objects
            .get_or_init(|| Objects::open(self.common.join("objects")))
            .as_ref()
    }

    /// The branch of this working tree, empty when it stands on a commit.
    fn branch(&self) -> Option<String> {
        let head = small(&self.own.join("HEAD"))??;
        let line = head.trim_ascii_end();
        let Some(full) = line.strip_prefix(b"ref: ") else {
            return hex(line).map(|_| String::new());
        };
        let full = std::str::from_utf8(full).ok()?;
        let name = full
            .strip_prefix("refs/heads/")
            .filter(|name| usual(name))?;
        // A branch can stand for another one.
        let next = small(&self.common.join(full))?;
        next.is_none_or(|data| hex(data.trim_ascii_end()).is_some())
            .then(|| name.to_owned())
    }

    /// The reference that a branch follows on a server. The inner None: there is none.
    fn upstream(&self, branch: &str) -> Option<Option<String>> {
        let all = |section: &str, name: &str, key: &str| -> Vec<&str> {
            let links = self.links.iter();
            let same = links.filter(|link| link[..3] == [section, name, key]);
            same.map(|link| link[3].as_str()).collect()
        };
        let remotes = all("branch", branch, "remote");
        let merges = all("branch", branch, "merge");
        if remotes.is_empty() && merges.is_empty() {
            return Some(None);
        }
        let ([remote], [merge]) = (&remotes[..], &merges[..]) else {
            return None;
        };
        // Without an address Git also looks for the settings of old versions.
        let (fetches, urls) = (all("remote", remote, "fetch"), all("remote", remote, "url"));
        let ([fetch], [_, ..]) = (&fetches[..], &urls[..]) else {
            return None;
        };
        let (from, to) = fetch.strip_prefix('+').unwrap_or(fetch).split_once(':')?;
        let full = match (from.strip_suffix('*'), to.strip_suffix('*')) {
            (Some(from), Some(to)) => format!("{to}{}", merge.strip_prefix(from)?),
            // As `clone --single-branch` writes it.
            (None, None) if from == *merge => to.to_owned(),
            _ => return None,
        };
        (usual(&full) && !full.ends_with("/HEAD")).then_some(Some(full))
    }

    /// How many commits only the first history holds, and how many only the second one.
    fn apart(&self, one: Id, other: Id) -> Option<(usize, usize)> {
        if one == other {
            return Some((0, 0));
        }
        let mut sides = std::collections::HashMap::from([(one, 1u8), (other, 2)]);
        let mut waiting = std::collections::BinaryHeap::new();
        for id in [one, other] {
            let commit = self.commit(id)?;
            waiting.push((commit.date, id, commit.parents));
        }
        // Newest first, until all paths meet in one commit that both have. Every commit before it
        // leads down to it, so none of them can be below it, whatever its date is.
        let mut ended = false;
        let mut more = 0;
        while let Some((date, id, parents)) = waiting.pop() {
            let side = sides[&id];
            if side == 3 && waiting.iter().all(|(_, other, _)| sides[other] == 3) {
                if !ended && waiting.iter().all(|(_, other, _)| *other == id) {
                    break;
                }
                // Git stops soon after this, so a long way to such a commit is not worth it.
                more += 1;
                if more > 128 {
                    return None;
                }
            }
            ended |= parents.is_empty();
            for parent in parents {
                let known = sides.get(&parent).copied().unwrap_or(0);
                if known | side == known {
                    continue;
                }
                let commit = self.commit(parent)?;
                // The clock went back between the two.
                if commit.date > date {
                    return None;
                }
                sides.insert(parent, known | side);
                waiting.push((commit.date, parent, commit.parents));
            }
            if sides.len() > FAR {
                return None;
            }
        }
        let count = |side: u8| sides.values().filter(|known| **known == side).count();
        Some((count(1), count(2)))
    }

    /// The last commit that both histories have. None when there is not exactly one.
    fn base(&self, one: Id, other: Id) -> Option<Id> {
        const BOTH: u8 = 3;
        // Leads up to a commit that both have.
        const OLD: u8 = 4;
        if one == other {
            return Some(one);
        }
        let mut sides = std::collections::HashMap::from([(one, 1u8), (other, 2)]);
        let mut waiting = std::collections::BinaryHeap::new();
        for id in [one, other] {
            let commit = self.commit(id)?;
            waiting.push((commit.date, id, commit.parents));
        }
        let mut found = Vec::new();
        while waiting.iter().any(|(_, id, _)| sides[id] & OLD == 0) {
            let (date, id, parents) = waiting.pop()?;
            let mut side = sides[&id];
            if side == BOTH {
                found.push(id);
                side |= OLD;
            }
            for parent in parents {
                let known = sides.get(&parent).copied().unwrap_or(0);
                if known | side == known {
                    continue;
                }
                let commit = self.commit(parent)?;
                // The clock went back between the two.
                if commit.date > date {
                    return None;
                }
                sides.insert(parent, known | side);
                waiting.push((commit.date, parent, commit.parents));
            }
            if sides.len() > FAR {
                return None;
            }
        }
        found.retain(|id| sides[id] & OLD == 0);
        found.dedup();
        match found[..] {
            [base] => Some(base),
            _ => None,
        }
    }

    /// The line of `status --short --branch` in front of the files.
    fn heading(&self) -> Option<String> {
        let name = self.branch()?;
        if name.is_empty() {
            return Some("## HEAD (no branch)\n".into());
        }
        let own = self.reference(&format!("refs/heads/{name}"), 0)??;
        let Some(upstream) = self.upstream(&name)? else {
            return Some(format!("## {name}\n"));
        };
        // Git shows more of the name when a shorter one could be another reference.
        let short = upstream.strip_prefix("refs/remotes/")?;
        for form in ["refs/", "refs/tags/", "refs/heads/"] {
            if self.reference(&format!("{form}{short}"), 0)?.is_some() {
                return None;
            }
        }
        if !missing(&self.own.join(short)) || !missing(&self.common.join(short)) {
            return None;
        }
        let apart = match self.reference(&upstream, 0)? {
            None => " [gone]".into(),
            Some(id) => match self.apart(own, id)? {
                (0, 0) => String::new(),
                (ahead, 0) => format!(" [ahead {ahead}]"),
                (0, behind) => format!(" [behind {behind}]"),
                (ahead, behind) => format!(" [ahead {ahead}, behind {behind}]"),
            },
        };
        Some(format!("## {name}...{short}{apart}\n"))
    }

    /// `REV` or `REV:FILE`.
    fn object(&self, word: &str) -> Option<Id> {
        let Some((start, path)) = word.split_once(':') else {
            return self.named(word);
        };
        let commit = self.commit(self.named(start)?)?;
        let mut id = commit.tree()?;
        for part in path.split('/') {
            // `./` starts at the current folder.
            if matches!(part, "" | "." | "..") {
                return None;
            }
            let (kind, data) = self.objects()?.read(&id)?;
            if kind != TREE {
                return None;
            }
            id = entry(&data, part.as_bytes())?;
        }
        Some(id)
    }

    /// The inner None is a name that does not exist.
    fn reference(&self, name: &str, depth: usize) -> Option<Option<Id>> {
        let folder = match name.strip_prefix("refs/") {
            None => &self.own,
            // These belong to one working tree.
            Some(rest)
                if ["bisect/", "worktree/", "rewritten/"]
                    .iter()
                    .any(|p| rest.starts_with(p)) =>
            {
                return None;
            }
            Some(_) => &self.common,
        };
        let path = folder.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let data = small(&path)??;
                let line = data.trim_ascii_end();
                if let Some(target) = line.strip_prefix(b"ref: ") {
                    let target = std::str::from_utf8(target).ok()?;
                    if depth > 4 || !target.starts_with("refs/") || !usual(target) {
                        return None;
                    }
                    return self.reference(target, depth + 1);
                }
                return Some(Some(hex(line)?));
            }
            Ok(meta) if meta.is_dir() => {}
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            _ => return None,
        }
        if !name.starts_with("refs/") {
            return Some(None);
        }
        // Git can have moved the reference into the list just now, before it took the file away.
        let mut packed = self.packed.borrow_mut();
        if Packed::file(&self.common)? != packed.file {
            *packed = Packed::read(&self.common)?;
        }
        // Lines of a name, a space and the reference.
        let row = [b" ", name.as_bytes(), b"\n"].concat();
        for at in memchr::memmem::find_iter(&packed.rows, &row) {
            let id = packed.rows.get(at.checked_sub(40)?..at)?;
            if at == 40 || packed.rows[at - 41] == b'\n' {
                return Some(Some(hex(id)?));
            }
        }
        Some(None)
    }

    /// The object that a word of the command names.
    fn named(&self, word: &str) -> Option<Id> {
        let end = word.find(['~', '^']).unwrap_or(word.len());
        let (name, mut steps) = word.split_at(end);
        if !usual(name) {
            return None;
        }
        let is_hex = name.bytes().all(|b| b.is_ascii_hexdigit());
        let mut found = Vec::new();
        for form in ["", "refs/", "refs/tags/", "refs/heads/", "refs/remotes/"] {
            let full = format!("{form}{name}");
            if form.is_empty()
                && !name.starts_with("refs/")
                && !matches!(name, "HEAD" | "ORIG_HEAD")
            {
                // Any other file there, such as `config`, has its own meaning.
                if !missing(&self.own.join(name)) {
                    return None;
                }
                continue;
            }
            found.extend(self.reference(&full, 0)?);
        }
        found.extend(self.reference(&format!("refs/remotes/{name}/HEAD"), 0)?);
        let mut id = match found[..] {
            [id] if !(is_hex && name.len() >= 4) => id,
            [] if is_hex && name.len() == 40 => hex(name.as_bytes())?,
            [] if is_hex && name.len() >= 4 => self.objects()?.only(&name.to_ascii_lowercase())?,
            // Git warns when a name has two meanings.
            _ => return None,
        };
        while !steps.is_empty() {
            let line = steps.starts_with('~');
            steps = &steps[1..];
            let digits = steps.bytes().take_while(u8::is_ascii_digit).count();
            let count = match &steps[..digits] {
                "" => 1,
                count => count.parse::<usize>().ok().filter(|n| *n < 10_000)?,
            };
            steps = &steps[digits..];
            if !steps.is_empty() && !steps.starts_with(['~', '^']) {
                return None;
            }
            let mut commit = self.commit(id)?;
            for _ in 0..if line { count } else { count.min(1) } {
                let parent = if line { 0 } else { count - 1 };
                commit = self.commit(*commit.parents.get(parent)?)?;
            }
            id = commit.id;
        }
        Some(id)
    }

    /// The commit itself or the one that a tag stands for.
    fn commit(&self, mut id: Id) -> Option<Commit> {
        for _ in 0..8 {
            let (kind, data) = self.objects()?.read(&id)?;
            match kind {
                COMMIT => {
                    let mut commit = Commit::read(id, data)?;
                    if self.last.contains(&id) {
                        commit.parents.clear();
                    }
                    return Some(commit);
                }
                TAG => id = hex(data.strip_prefix(b"object ")?.get(..40)?)?,
                _ => return None,
            }
        }
        None
    }

    fn short(&self, id: &Id, len: usize) -> Option<String> {
        let len = self.objects()?.short(id, len)?;
        let mut name = text(id);
        name.truncate(len);
        Some(name)
    }

    fn length(&self) -> Option<usize> {
        match self.abbrev {
            None => self.objects()?.shortest(),
            len => len,
        }
    }
}

/// What a commit can name beside files and links: a folder and another repository.
const FOLDER: u32 = 0o040000;
const OTHER: u32 = 0o160000;

/// Mode, name and object of everything in a folder of a commit. None for a name that Git writes in
/// quotes and for a mode that it does not use today.
fn items(mut tree: &[u8]) -> Option<Vec<(u32, &str, Id)>> {
    let mut items = Vec::new();
    while !tree.is_empty() {
        let (space, end) = (memchr::memchr(b' ', tree)?, memchr::memchr(0, tree)?);
        let name = tree.get(space + 1..end)?;
        if name.is_empty() || !entries::plain(name) || name.contains(&b'/') {
            return None;
        }
        let mode = match &tree[..space] {
            b"40000" => FOLDER,
            b"100644" => 0o100644,
            b"100755" => 0o100755,
            b"120000" => entries::LINK,
            b"160000" => OTHER,
            _ => return None,
        };
        let id = tree.get(end + 1..end + 21)?.try_into().ok()?;
        items.push((mode, std::str::from_utf8(name).ok()?, id));
        tree = &tree[end + 21..];
    }
    Some(items)
}

/// The object of one name in a folder: mode, space, name, NUL and 20 bytes for each.
fn entry(mut tree: &[u8], name: &[u8]) -> Option<Id> {
    while !tree.is_empty() {
        let start = memchr::memchr(b' ', tree)? + 1;
        let end = start + memchr::memchr(0, &tree[start..])?;
        let id = tree.get(end + 1..end + 21)?;
        if &tree[start..end] == name {
            return id.try_into().ok();
        }
        tree = &tree[end + 21..];
    }
    None
}

/// Names that need no check of Git's rules for them.
fn usual(name: &str) -> bool {
    !name.is_empty()
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with(['.', '-'])
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && !part.contains("..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

struct Commit {
    id: Id,
    parents: Vec<Id>,
    date: u64,
    data: Vec<u8>,
    message: usize,
}

impl Commit {
    fn tree(&self) -> Option<Id> {
        hex(self.data.strip_prefix(b"tree ")?.get(..40)?)
    }

    fn read(id: Id, data: Vec<u8>) -> Option<Self> {
        let message = memchr::memmem::find(&data, b"\n\n")? + 2;
        let mut parents = Vec::new();
        let mut lines = data[..message - 1].split(|&b| b == b'\n');
        lines.next()?.strip_prefix(b"tree ")?;
        let mut line = lines.next()?;
        while let Some(parent) = line.strip_prefix(b"parent ") {
            parents.push(hex(parent)?);
            line = lines.next()?;
        }
        // Git reads the date only at this place, and a commit without it is the oldest one.
        line.strip_prefix(b"author ")?;
        let line = lines.next()?.strip_prefix(b"committer ")?;
        let end = memchr::memrchr(b'>', line)?;
        let date = std::str::from_utf8(line.get(end + 2..)?).ok()?;
        let date = date
            .split(' ')
            .next()
            .filter(|date| !date.starts_with('+'))?;
        let date = date.parse().ok()?;
        // Git turns a text with an encoding into UTF-8.
        if lines.any(|line| line.starts_with(b"encoding ")) || data.contains(&0) {
            return None;
        }
        Some(Self {
            id,
            parents,
            date,
            data,
            message,
        })
    }

    /// What stands behind the first paragraph.
    fn body(&self) -> &[u8] {
        let mut rest = &self.data[self.message..];
        // Empty lines, those of the subject, and empty lines again.
        for empty in [true, false, true] {
            while !rest.is_empty() {
                let end = memchr::memchr(b'\n', rest).map_or(rest.len(), |end| end + 1);
                if rest[..end].iter().all(|b| space(*b)) != empty {
                    break;
                }
                rest = &rest[end..];
            }
        }
        rest
    }

    /// The date of the author or committer, in the time zone of their line. None for an unusual one.
    fn date(&self, who: &[u8], form: u8, out: &mut Vec<u8>) -> Option<()> {
        let mut lines = self.data[..self.message - 1].split(|&b| b == b'\n');
        let line = lines.find_map(|line| line.strip_prefix(who))?;
        let end = memchr::memrchr(b'>', line)?;
        let date = std::str::from_utf8(line[end + 1..].strip_prefix(b" ")?).ok()?;
        let (date, zone) = date.split_once(' ')?;
        let (sign, zone) = zone.split_at_checked(1)?;
        let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
        let good =
            zone.len() == 4 && digits(zone) && (1..=11).contains(&date.len()) && digits(date);
        if !good || !line[..end].contains(&b'<') || lines.any(|line| line.starts_with(who)) {
            return None;
        }
        let zone: i64 = match (sign, zone.parse().ok()?) {
            ("+", zone) => zone,
            ("-", zone) => -zone,
            _ => return None,
        };
        let there = date.parse::<i64>().ok()? + (zone / 100 * 60 + zone % 100) * 60;
        // Git ends at a day before 1970. A year has four digits in these forms.
        if !(0..253_402_300_800).contains(&there) {
            return None;
        }
        let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
        // SAFETY: gmtime_r fills the parts when it returns them.
        let parts = unsafe {
            if libc::gmtime_r(&there, parts.as_mut_ptr()).is_null() {
                return None;
            }
            parts.assume_init()
        };
        let (year, month) = (parts.tm_year + 1900, parts.tm_mon + 1);
        let day = format!("{year:04}-{month:02}-{:02}", parts.tm_mday);
        let time = format!(
            "{:02}:{:02}:{:02}",
            parts.tm_hour, parts.tm_min, parts.tm_sec
        );
        let text = match form {
            b't' => date.to_owned(),
            b'd' => {
                const DAYS: &str = "SunMonTueWedThuFriSat";
                const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
                let name = |all: &'static str, i: i32| &all[i as usize * 3..][..3];
                let (day, month) = (name(DAYS, parts.tm_wday), name(MONTHS, parts.tm_mon));
                format!("{day} {month} {} {time} {year} {zone:+05}", parts.tm_mday)
            }
            b'i' => format!("{day} {time} {zone:+05}"),
            // Before 2.45 Git wrote +00:00 and not Z.
            b'I' if zone == 0 => return None,
            b'I' => {
                let (sign, zone) = (if zone < 0 { '-' } else { '+' }, zone.abs());
                format!("{day}T{time}{sign}{:02}:{:02}", zone / 100, zone % 100)
            }
            _ => day,
        };
        out.extend_from_slice(text.as_bytes());
        Some(())
    }

    /// The first paragraph in one line.
    fn subject(&self, out: &mut Vec<u8>) {
        let start = out.len();
        for line in self.data[self.message..].split(|&b| b == b'\n') {
            let end = line.iter().rposition(|b| !space(*b)).map_or(0, |i| i + 1);
            match (end, out.len() == start) {
                (0, true) => {}
                (0, false) => break,
                (_, first) => {
                    if !first {
                        out.push(b' ');
                    }
                    out.extend_from_slice(&line[..end]);
                }
            }
        }
    }
}

/// Git's own idea of a space.
fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Whether all parts of a format are among those that `Style::write` knows.
fn known(format: &str) -> bool {
    let mut rest = format.bytes();
    while rest.any(|b| b == b'%') {
        let known = match rest.next() {
            Some(b'a' | b'c') => matches!(rest.next(), Some(b'd' | b's' | b'i' | b'I' | b't')),
            next => matches!(next, Some(b'H' | b'h' | b's' | b'b' | b'B' | b'n' | b'%')),
        };
        if !known {
            return false;
        }
    }
    true
}

/// How `log` writes a commit.
#[derive(Default)]
struct Style<'a> {
    format: Option<&'a str>,
    /// Dates as year, month and day.
    days: bool,
}

impl<'a> Style<'a> {
    /// None for an option that is not known here.
    fn add(&mut self, arg: &'a str) -> Option<()> {
        if arg == "--date=short" {
            self.days = true;
            return Some(());
        }
        let value = arg
            .strip_prefix("--format=")
            .or_else(|| arg.strip_prefix("--pretty="));
        let format = match value {
            None if arg == "--oneline" => "%h %s",
            // A word is the name of a form, `format:` ends without a new line.
            Some(value) if value.contains('%') && !value.starts_with("format:") => {
                value.strip_prefix("tformat:").unwrap_or(value)
            }
            _ => return None,
        };
        (known(format) && self.format.replace(format).is_none()).then_some(())
    }

    /// The length of a short name, when there is one.
    fn length(&self, repo: &Repository) -> Option<usize> {
        if self.format?.contains("%h") {
            repo.length()
        } else {
            Some(0)
        }
    }

    /// One commit. Only the parts that need no other object and no names of people are known.
    fn write(&self, repo: &Repository, commit: &Commit, len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut rest = self.format?;
        while let Some(at) = rest.find('%') {
            out.extend_from_slice(&rest.as_bytes()[..at]);
            let mut size = 2;
            match &rest.as_bytes()[at + 1..] {
                [b'H', ..] => out.extend_from_slice(text(&commit.id).as_bytes()),
                [b'h', ..] => out.extend_from_slice(repo.short(&commit.id, len)?.as_bytes()),
                [b's', ..] => commit.subject(&mut out),
                [b'b', ..] => out.extend_from_slice(commit.body()),
                [b'B', ..] => out.extend_from_slice(&commit.data[commit.message..]),
                [b'n', ..] => out.push(b'\n'),
                [b'%', ..] => out.push(b'%'),
                [
                    who @ (b'a' | b'c'),
                    form @ (b'd' | b's' | b'i' | b'I' | b't'),
                    ..,
                ] => {
                    let who: &[u8] = if *who == b'a' {
                        b"author "
                    } else {
                        b"committer "
                    };
                    // `%ad` takes its form from `--date`, the others have one.
                    let form = if self.days && *form == b'd' {
                        b's'
                    } else {
                        *form
                    };
                    commit.date(who, form, &mut out)?;
                    size = 3;
                }
                _ => return None,
            }
            rest = &rest[at + size..];
        }
        out.extend_from_slice(rest.as_bytes());
        out.push(b'\n');
        Some(out)
    }
}

fn log(repo: &Repository, folder: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let (mut count, mut style, mut start) = (None, Style::default(), None);
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        let number = match arg {
            "-n" | "--max-count" => Some(*rest.next()?),
            _ => arg
                .strip_prefix("--max-count=")
                .or_else(|| arg.strip_prefix("-n"))
                .or_else(|| arg.strip_prefix('-').filter(|n| !n.starts_with('-'))),
        };
        if let Some(number) = number {
            let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
            count = Some(number.parse::<usize>().ok().filter(|_| digits)?);
        } else if !arg.starts_with('-') && start.is_none() {
            // A file of this name would need `--`.
            if !missing(&folder.join(arg)) {
                return None;
            }
            start = Some(arg);
        } else {
            style.add(arg)?;
        }
    }
    // Without an end Git shows the first lines earlier.
    let count = count.filter(|n| (1..=1000).contains(n))?;
    let len = style.length(repo)?;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // Newest first, and equal dates in the order in which they came.
    let first = repo.commit(repo.named(start.unwrap_or("HEAD"))?)?;
    seen.insert(first.id);
    let mut waiting = vec![first];
    for _ in 0..count {
        if waiting.is_empty() {
            break;
        }
        let commit = waiting.remove(0);
        out.extend(style.write(repo, &commit, len)?);
        // Git ends with an error when it cannot read one of them, also after the last commit.
        for &parent in &commit.parents {
            if seen.insert(parent) {
                let parent = repo.commit(parent)?;
                let at = waiting.partition_point(|other| other.date >= parent.date);
                waiting.insert(at, parent);
            }
        }
    }
    Some(out)
}

fn names(repo: &Repository, args: &[&str]) -> Option<Vec<u8>> {
    match args {
        ["--is-inside-work-tree"] => return Some(b"true\n".to_vec()),
        // Git can write other letters in another form than the folder has.
        ["--show-toplevel"] => {
            let path = repo.tree.to_str().filter(|path| path.is_ascii())?;
            return Some(format!("{path}\n").into_bytes());
        }
        _ => {}
    }
    let (short, words) = match args {
        ["--short", words @ ..] => (Some(repo.length()?), words),
        [first, words @ ..] if first.starts_with("--short=") => {
            let len = first["--short=".len()..].parse().ok();
            (Some(len.filter(|len| (4..=40).contains(len))?), words)
        }
        words => (None, words),
    };
    // Several short names have rules of their own.
    if words.is_empty() || short.is_some() && words.len() > 1 {
        return None;
    }
    let mut out = Vec::new();
    for word in words {
        let id = repo.object(word)?;
        let name = match short {
            Some(len) => {
                repo.objects()?.read(&id)?;
                repo.short(&id, len)?
            }
            None => text(&id),
        };
        out.extend_from_slice(name.as_bytes());
        out.push(b'\n');
    }
    Some(out)
}

fn contents(repo: &Repository, args: &[&str]) -> Option<Vec<u8>> {
    let &[option, word] = args else {
        return None;
    };
    let (kind, data) = repo.objects()?.read(&repo.object(word)?)?;
    match (option, kind) {
        ("-e", _) => Some(Vec::new()),
        ("-t", kind) => Some(match kind {
            COMMIT => b"commit\n".to_vec(),
            TREE => b"tree\n".to_vec(),
            BLOB => b"blob\n".to_vec(),
            _ => b"tag\n".to_vec(),
        }),
        ("-p", COMMIT | BLOB) | ("blob", BLOB) => Some(data),
        _ => None,
    }
}

/// The folder, the command and its words, if this can be one of the forms known here.
fn form<'a, 'b>(
    folder: &Path,
    mut args: &'b [&'a str],
) -> Option<(PathBuf, &'a str, &'b [&'a str])> {
    let mut folder = folder.to_owned();
    loop {
        match args {
            ["-C", path, rest @ ..] if !path.is_empty() => {
                folder.push(path);
                args = rest;
            }
            ["--no-pager", rest @ ..] => args = rest,
            _ => break,
        }
    }
    let (&tool, rest) = args.split_first()?;
    let known = match (tool, rest) {
        ("log", rest) => rest.iter().any(|arg| arg.starts_with("-") && arg.len() > 1),
        // Without a file it is a commit with its changes.
        ("show", [word]) => word.contains(':') && !word.starts_with('-'),
        ("cat-file", [option, _]) => matches!(*option, "-e" | "-t" | "-p" | "blob"),
        ("branch", ["--show-current"]) => true,
        ("rev-parse", _) => true,
        _ => false,
    };
    known.then_some((folder, tool, rest))
}

/// The whole answer to the arguments after `git`, for the Git of Xcode or the one on PATH.
pub(crate) fn answer(args: &[&str], apple: bool) -> Option<Vec<u8>> {
    let here = Path::new(".");
    // Decide before any file is read, most calls are for other commands.
    form(here, args)?;
    let vars = Variables::new(std::env::vars_os());
    let git = if apple {
        "/usr/bin/git".into()
    } else {
        vars.git()?
    };
    answer_in(here, &git, &vars, args)
}

/// The same for a caller with its own folder and variables that would start this Git.
pub(crate) fn answer_in(
    folder: &Path,
    git: &Path,
    vars: &Variables,
    args: &[&str],
) -> Option<Vec<u8>> {
    let (folder, tool, rest) = form(folder, args)?;
    if !vars.usual() {
        return None;
    }
    let repo = Repository::open(&folder, git, vars, false)?;
    match tool {
        "log" => log(&repo, &folder, rest),
        "show" => {
            let word = rest[0];
            let (kind, data) = repo.objects()?.read(&repo.object(word)?)?;
            // A file of this name would need `--`.
            (kind == BLOB && missing(&folder.join(word))).then_some(data)
        }
        "cat-file" => contents(&repo, rest),
        "branch" => repo.branch().map(|name| match &name[..] {
            "" => Vec::new(),
            name => format!("{name}\n").into_bytes(),
        }),
        _ => names(&repo, rest),
    }
}

/// `git pack-refs` writes a reference into the list and then takes its file away, also between two
/// looks of a reader.
#[test]
fn a_reference_that_moves_into_the_list_keeps_its_value() {
    let dir = tempfile::tempdir().unwrap();
    let (git, program) = (dir.path().join(".git"), "Cellar/git/2.0/bin/git");
    for folder in [".git/objects", ".git/refs/heads", "Cellar/git/2.0/bin"] {
        fs::create_dir_all(dir.path().join(folder)).unwrap();
    }
    fs::write(dir.path().join(program), "").unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let list = |digit: &str| format!("{} refs/heads/main\n", digit.repeat(40));
    // The list has an older value, or there is none yet.
    for before in [Some("1"), None] {
        match before {
            Some(digit) => fs::write(git.join("packed-refs"), list(digit)).unwrap(),
            None => fs::remove_file(git.join("packed-refs")).unwrap(),
        }
        fs::write(git.join("refs/heads/main"), "2".repeat(40) + "\n").unwrap();
        let vars = Variables(vec![("HOME".into(), dir.path().into())]);
        let found = Repository::open(dir.path(), &dir.path().join(program), &vars, false).unwrap();
        fs::write(git.join("new"), list("2")).unwrap();
        fs::rename(git.join("new"), git.join("packed-refs")).unwrap();
        fs::remove_file(git.join("refs/heads/main")).unwrap();
        assert_eq!(found.reference("HEAD", 0), Some(hex(&[b'2'; 40])));
    }
}

/// Git can put its objects into another pack at any time and remove the old one.
#[test]
fn a_pack_is_opened_once() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let done = std::process::Command::new("/usr/bin/git")
            .args(["-c", "user.name=A", "-c", "user.email=a@example.com"])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?} {done:?}");
        String::from_utf8(done.stdout).unwrap()
    };
    git(&["init", "-q"]);
    for message in ["one", "two"] {
        git(&["commit", "-q", "--allow-empty", "-m", message]);
    }
    let folder = dir.path().join(".git/objects");
    git(&["repack", "-q", "-a", "-d"]);
    let objects = Objects::open(folder.clone()).unwrap();
    let ids = git(&["rev-list", "HEAD"]);
    let ids: Vec<_> = ids.lines().map(|id| hex(id.as_bytes()).unwrap()).collect();
    assert_eq!(objects.read(&ids[0]).unwrap().0, COMMIT);
    fs::remove_dir_all(folder).unwrap();
    assert_eq!(objects.read(&ids[1]).unwrap().0, COMMIT);
}

#[test]
fn no_system_config_still_checks_git_and_the_other_config_files() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for folder in [".git/objects", ".git/refs", "Cellar/git/2.0/bin", "etc"] {
        fs::create_dir_all(home.join(folder)).unwrap();
    }
    let program = home.join("Cellar/git/2.0/bin/git");
    fs::write(&program, "").unwrap();
    fs::write(home.join("git"), "").unwrap();
    fs::write(home.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let unsupported = "[include]\npath = other\n";
    fs::write(home.join("etc/gitconfig"), unsupported).unwrap();
    let mut vars = Variables(vec![("HOME".into(), home.into())]);
    assert!(Repository::open(home, &program, &vars, true).is_none());
    for value in ["", "0", "true", "01", "yes", "bad"] {
        vars.0.push(("GIT_CONFIG_NOSYSTEM".into(), value.into()));
        assert!(!vars.usual());
        vars.0.pop();
    }
    vars.0.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    if crate::SESSION || crate::EMBEDDED {
        assert!(!vars.usual());
        return;
    }
    assert!(vars.usual());
    assert!(Repository::open(home, &program, &vars, true).is_some());
    assert!(Repository::open(home, &home.join("git"), &vars, true).is_none());
    for path in [".gitconfig", ".git/config"] {
        fs::write(home.join(path), unsupported).unwrap();
        assert!(Repository::open(home, &program, &vars, true).is_none());
        fs::remove_file(home.join(path)).unwrap();
    }
    vars.0
        .push(("GIT_CONFIG_SYSTEM".into(), "/dev/null".into()));
    assert!(!vars.usual());
}
