//! Reads many objects of a repository, on several threads and each one with little work.
//! Most of them are changes of another one, so each thread keeps the last ones.
use super::{Head, Id, LARGEST, Objects, Pack, Record, patched, text, unpacked};
use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// More objects are left to Git.
const MOST: usize = 4_000_000;
/// The bytes that a thread keeps of its last objects.
const KEPT: usize = 16 << 20;
/// So much of a pack is read at once, and so many of these parts are kept. Most objects are small,
/// and the next one can be anywhere.
const PART: u64 = 16 << 10;
const PARTS: usize = 4;

pub(super) type Object = Arc<(u8, Vec<u8>)>;
/// The number of a pack and a place in it.
pub(super) type Place = (usize, u64);

/// Where an object is.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Spot {
    Pack(Place),
    /// In a file of its own.
    File(Id),
}

struct Source<'a> {
    pack: &'a Pack,
    data: &'a File,
    end: u64,
    /// The names of all objects in their order, and behind them their checksums and places.
    names: Vec<u8>,
}

/// The packs of a repository with their whole tables.
pub(super) struct Store<'a> {
    sources: Vec<Source<'a>>,
    /// The folder of all objects.
    folder: File,
    /// Several threads that open files in one folder at the same time wait for each other inside
    /// macOS, and that takes five times as much of the processors as one after the other.
    turn: Mutex<()>,
}

impl<'a> Store<'a> {
    pub(super) fn open(objects: &'a Objects) -> Option<Self> {
        // The tables stay in memory.
        let count: usize = objects.packs.iter().map(Pack::count).sum();
        if count > MOST {
            return None;
        }
        let source = |pack: &'a Pack| {
            let (data, end) = pack.data()?;
            let mut names = vec![0; pack.count() * 28];
            pack.index.read_exact_at(&mut names, 8 + 1024).ok()?;
            Some(Source {
                pack,
                data,
                end: *end,
                names,
            })
        };
        let sources = objects.packs.iter().map(source);
        let mut sources = sources.collect::<Option<Vec<_>>>()?;
        sources.sort_by_key(|source| std::cmp::Reverse(source.pack.count()));
        let mut options = File::options();
        let folder = options.read(true).custom_flags(libc::O_DIRECTORY);
        Some(Self {
            sources,
            folder: folder.open(&objects.folder).ok()?,
            turn: Mutex::new(()),
        })
    }

    /// An object outside of packs. Its folder is open, so macOS does not walk the whole path.
    fn outside(&self, id: &Id) -> Option<(u8, Vec<u8>)> {
        let mut name = text(id);
        name.insert(2, '/');
        let name = CString::new(name).ok()?;
        let turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        // Without waiting for somebody who writes to a named pipe.
        let flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: the name ends with NUL, and a number from `openat` belongs to nobody else.
        let file = unsafe {
            let fd = libc::openat(self.folder.as_raw_fd(), name.as_ptr(), flags);
            (fd >= 0).then(|| File::from_raw_fd(fd))?
        };
        let meta = file.metadata().ok()?;
        let len = usize::try_from(meta.len()).ok()?;
        if !meta.is_file() || len >= LARGEST {
            return None;
        }
        let mut whole = vec![0; len];
        file.read_exact_at(&mut whole, 0).ok()?;
        drop(file);
        drop(turn);
        unpacked(&whole, LARGEST)
    }

    /// The inner None is an object outside of packs, or a missing one.
    pub(super) fn place(&self, id: &Id) -> Option<Option<Place>> {
        for (number, source) in self.sources.iter().enumerate() {
            let count = source.pack.count();
            let first = usize::from(id[0]);
            let ends = &source.pack.ends;
            let low = first.checked_sub(1).map_or(0, |before| ends[before]);
            let (names, rest) = source.names.split_at(count * 20);
            let names = &names.as_chunks::<20>().0[low..ends[first]];
            if let Ok(at) = names.binary_search(id) {
                let at = (count + low + at) * 4;
                let place = u32::from_be_bytes(rest[at..at + 4].try_into().ok()?);
                // Larger packs have a second table.
                return (place < 1 << 31).then_some(Some((number, place.into())));
            }
        }
        Some(None)
    }
}

/// Bytes of a pack.
struct Part {
    source: usize,
    at: u64,
    data: Vec<u8>,
    used: u64,
}

pub(super) struct Reader<'a> {
    store: &'a Store<'a>,
    parts: Vec<Part>,
    clock: u64,
    kept: HashMap<Spot, Object>,
    /// In the order in which they came.
    order: VecDeque<Spot>,
    held: usize,
}

/// At least `want` bytes from this place on, or all until the end.
fn part<'b>(
    parts: &'b mut Vec<Part>,
    clock: &mut u64,
    source: (usize, &Source<'_>),
    at: u64,
    want: usize,
) -> Option<&'b [u8]> {
    let (number, source) = source;
    let len = source.end.checked_sub(at)?.min(want as u64);
    *clock += 1;
    let holds = |part: &Part| {
        let end = part.at + part.data.len() as u64;
        part.source == number && part.at <= at && at + len <= end
    };
    let found = match parts.iter().position(holds) {
        Some(found) => found,
        None => {
            if parts.len() < PARTS {
                parts.push(Part {
                    source: 0,
                    at: 0,
                    data: Vec::new(),
                    used: 0,
                });
            }
            let oldest = (0..parts.len()).min_by_key(|&i| parts[i].used)?;
            let size = len.max(PART).min(source.end - at) as usize;
            let part = &mut parts[oldest];
            // Nothing is there until all of it is.
            part.source = usize::MAX;
            part.data.resize(size, 0);
            source.data.read_exact_at(&mut part.data, at).ok()?;
            (part.source, part.at) = (number, at);
            oldest
        }
    };
    let part = &mut parts[found];
    part.used = *clock;
    Some(&part.data[(at - part.at) as usize..])
}

impl<'a> Reader<'a> {
    pub(super) fn new(store: &'a Store<'a>) -> Self {
        Self {
            store,
            parts: Vec::new(),
            clock: 0,
            kept: HashMap::new(),
            order: VecDeque::new(),
            held: 0,
        }
    }

    pub(super) fn store(&self) -> &'a Store<'a> {
        self.store
    }

    fn record(&mut self, (number, at): Place) -> Option<(Record, Vec<u8>)> {
        let source = &self.store.sources[number];
        let (parts, clock) = (&mut self.parts, &mut self.clock);
        let head = Head::read(part(parts, clock, (number, source), at, 64)?, at, LARGEST)?;
        let start = head.start;
        let data = part(parts, clock, (number, source), at, start + head.most())?;
        head.record(&data[start..])
    }

    fn keep(&mut self, spot: Spot, object: &Object) {
        self.held += object.1.len();
        self.order.push_back(spot);
        self.kept.insert(spot, object.clone());
        while self.held > KEPT {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(object) = self.kept.remove(&oldest) {
                self.held -= object.1.len();
            }
        }
    }

    pub(super) fn read(&mut self, id: &Id) -> Option<Object> {
        match self.store.place(id)? {
            Some(place) => self.at(place),
            None => self.outside(id),
        }
    }

    fn outside(&mut self, id: &Id) -> Option<Object> {
        let spot = Spot::File(*id);
        if let Some(object) = self.kept.get(&spot) {
            return Some(object.clone());
        }
        let object = Arc::new(self.store.outside(id)?);
        self.keep(spot, &object);
        Some(object)
    }

    pub(super) fn at(&mut self, place: Place) -> Option<Object> {
        let (mut next, mut steps, mut total) = (place, Vec::new(), 0);
        let mut object = loop {
            if let Some(object) = self.kept.get(&Spot::Pack(next)) {
                break object.clone();
            }
            let (record, data) = self.record(next)?;
            let before = next;
            match record {
                Record::Object(kind) => {
                    let object = Arc::new((kind, data));
                    self.keep(Spot::Pack(next), &object);
                    break object;
                }
                Record::From(at) => next.1 = at,
                Record::Named(id) => match self.store.place(&id)? {
                    Some(place) => next = place,
                    None => {
                        steps.push((before, data));
                        break self.outside(&id)?;
                    }
                },
            }
            total += data.len();
            steps.push((before, data));
            // As many as one object may have.
            if steps.len() > 300 || total > 4 * LARGEST {
                return None;
            }
        };
        for (place, step) in steps.into_iter().rev() {
            object = Arc::new((object.0, patched(&object.1, &step, LARGEST)?));
            self.keep(Spot::Pack(place), &object);
        }
        Some(object)
    }
}

/// Runs `each` for all numbers below `total`, `step` of them at a time, and returns the answers in
/// their order. None as soon as one of them is.
pub(super) fn all<'a, T: Send>(
    readers: &mut [Reader<'a>],
    total: usize,
    step: usize,
    each: impl Fn(&mut Reader<'a>, usize) -> Option<T> + Sync,
) -> Option<Vec<T>> {
    let next = AtomicUsize::new(0);
    let work = |reader: &mut Reader<'a>| {
        let mut parts = Vec::new();
        loop {
            let start = next.fetch_add(step, Ordering::Relaxed);
            if start >= total {
                return Some(parts);
            }
            let part = (start..total.min(start + step)).map(|i| each(reader, i));
            let Some(part) = part.collect::<Option<Vec<T>>>() else {
                next.store(total, Ordering::Relaxed);
                return None;
            };
            parts.push((start, part));
        }
    };
    let threads = total.div_ceil(step).clamp(1, readers.len());
    let (own, others) = readers[..threads].split_first_mut()?;
    let parts = std::thread::scope(|scope| {
        let others: Vec<_> = others
            .iter_mut()
            .map_while(|reader| {
                let work = || work(reader);
                std::thread::Builder::new().spawn_scoped(scope, work).ok()
            })
            .collect();
        let mut parts = vec![work(own)];
        parts.extend(others.into_iter().map(|other| other.join().ok().flatten()));
        parts.into_iter().collect::<Option<Vec<_>>>()
    })?;
    let mut parts: Vec<_> = parts.into_iter().flatten().collect();
    parts.sort_unstable_by_key(|part| part.0);
    Some(parts.into_iter().flat_map(|part| part.1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    /// An object in a file of its own is opened once by each reader, since every open costs much
    /// when many programs do it. What is no file is an error and nobody waits for it.
    #[test]
    fn an_object_outside_of_packs_is_opened_once() {
        let top = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut git = Command::new("/usr/bin/git");
            let said = git.args(args).current_dir(top.path()).output().unwrap();
            assert!(said.status.success(), "{args:?}");
            String::from_utf8(said.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        std::fs::write(top.path().join("a"), "some text").unwrap();
        let name = git(&["hash-object", "-w", "a"]);
        let id = super::super::hex(name.as_bytes()).unwrap();
        let objects = Objects::open(top.path().join(".git/objects")).unwrap();
        let store = Store::open(&objects).unwrap();
        let mut reader = Reader::new(&store);
        let first = reader.read(&id).unwrap();
        assert_eq!(first.1, b"some text");
        let file = objects.folder.join(&name[..2]).join(&name[2..]);
        std::fs::remove_file(&file).unwrap();
        assert!(Arc::ptr_eq(&first, &reader.read(&id).unwrap()));
        assert!(Reader::new(&store).read(&id).is_none());
        std::fs::create_dir(&file).unwrap();
        assert!(Reader::new(&store).read(&id).is_none());
        std::fs::remove_dir(&file).unwrap();
        assert!(
            Command::new("/usr/bin/mkfifo")
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        assert!(Reader::new(&store).read(&id).is_none());
        std::fs::remove_file(&file).unwrap();
        symlink("/dev/null", &file).unwrap();
        assert!(Reader::new(&store).read(&id).is_none());
    }
}
