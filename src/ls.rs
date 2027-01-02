//! `ls` with many names and long lists. None leaves the call to macOS before any output.
use crate::{
    collate::Collator,
    files::{self, Outcome},
};
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::ffi::{CStr, CString};
use std::io::Write;
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const HALF_YEAR: i64 = 182 * 86_400;
const MONTHS: &[u8; 36] = b"JanFebMarAprMayJunJulAugSepOctNovDec";
/// Each of these changes the output in its own way.
const SETTINGS: [&str; 7] = [
    "CLICOLOR",
    "CLICOLOR_FORCE",
    "LSCOLORS",
    "LS_COLORS",
    "BLOCKSIZE",
    "LS_SAMESORT",
    "LS_COLWIDTHS",
];

unsafe extern "C" {
    fn acl_get_link_np(path: *const libc::c_char, kind: libc::c_int) -> *mut libc::c_void;
    fn acl_get_entry(
        acl: *mut libc::c_void,
        which: libc::c_int,
        entry: *mut *mut libc::c_void,
    ) -> libc::c_int;
    fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    fn tzset();
}

/// What sorting needs of a plain file, and below everything that a long list shows.
const COMMON: u32 = libc::ATTR_CMN_RETURNED_ATTRS
    | libc::ATTR_CMN_NAME
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_MODTIME;
const LONG: u32 = COMMON
    | libc::ATTR_CMN_OWNERID
    | libc::ATTR_CMN_GRPID
    | libc::ATTR_CMN_ACCESSMASK
    | libc::ATTR_CMN_FLAGS;
const SIZES: u32 =
    libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE | libc::ATTR_FILE_DATALENGTH;
/// `ATTR_CMN_ERROR`: an entry whose values cannot be read says so in front of its name.
const ERROR: u32 = 0x2000_0000;
/// `ATTR_CMNEXT_EXT_FLAGS` and its `EF_NO_XATTRS`: certainly no extended attributes.
const MORE: u32 = 0x200;
const NO_ATTRIBUTES: u64 = 0x2;
/// Compressed files and files that are not on this disk have their own rules for sizes.
const SPECIAL: u32 = libc::UF_COMPRESSED | 0x4000_0000;

#[derive(Clone, Copy, Default, PartialEq)]
enum Sort {
    #[default]
    Name,
    Time,
    Size,
}

#[derive(Default)]
struct Flags {
    hidden: bool,
    dots: bool,
    long: bool,
    seconds: bool,
    itself: bool,
    reverse: bool,
    sort: Sort,
    /// Names in the order of their bytes.
    c: bool,
    collator: OnceCell<Option<Collator>>,
}

impl Flags {
    /// The options and the number of arguments that they take.
    fn read(args: &[&str]) -> Option<(Self, usize)> {
        let mut flags = Self::default();
        for (i, arg) in args.iter().enumerate() {
            let letters = match arg.strip_prefix('-') {
                Some("-") => return Some((flags, i + 1)),
                Some(letters) if !letters.is_empty() => letters,
                _ => return Some((flags, i)),
            };
            for letter in letters.bytes() {
                match letter {
                    b'a' => flags.dots = true,
                    b'A' => flags.hidden = true,
                    // The last one of these two counts.
                    b'1' => flags.long = false,
                    b'l' => flags.long = true,
                    b'T' => flags.seconds = true,
                    b'd' => flags.itself = true,
                    b'r' => flags.reverse = true,
                    b't' => flags.sort = Sort::Time,
                    b'S' => flags.sort = Sort::Size,
                    _ => return None,
                }
            }
        }
        Some((flags, args.len()))
    }

    /// The sets of values that `List::bulk` gets for a plain file without an access list.
    fn sets(&self) -> [u32; 5] {
        match self.long {
            true => [LONG, 0, 0, SIZES, MORE],
            false => [COMMON, 0, 0, libc::ATTR_FILE_DATALENGTH, 0],
        }
    }

    fn stats(&self) -> bool {
        self.long || self.sort != Sort::Name
    }
}

/// Names one after another, so that a large folder needs few allocations.
#[derive(Default)]
struct List {
    text: Vec<u8>,
    names: Vec<Range<usize>>,
    stats: Vec<libc::stat>,
    /// Known to have neither extended attributes nor an access list.
    bare: Vec<bool>,
}

impl List {
    fn name(&self, i: usize) -> &[u8] {
        &self.text[self.names[i].clone()]
    }

    fn add(&mut self, name: &[u8], stat: Option<libc::stat>) {
        self.bare.push(false);
        let start = self.text.len();
        self.text.extend_from_slice(name);
        self.names.push(start..self.text.len());
        self.text.push(b'\n');
        self.stats.extend(stat);
    }

    /// One question for many names in place of three for each. Only for APFS, whose values are
    /// known to be the ones of `lstat`. `None` leaves the folder to the usual calls.
    fn bulk(path: &CStr, flags: &Flags) -> Option<Self> {
        let mut list = Self::default();
        let mode = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        // SAFETY: the path is terminated, and nobody else owns the new descriptor.
        let folder = unsafe {
            let folder = libc::open(path.as_ptr(), mode);
            (folder >= 0).then(|| OwnedFd::from_raw_fd(folder))?
        };
        let at = folder.as_raw_fd();
        // SAFETY: success fills the structure, and the name of the file system is terminated.
        let known = unsafe {
            let mut disk: libc::statfs = std::mem::zeroed();
            libc::fstatfs(at, &mut disk) == 0
                && CStr::from_ptr(disk.f_fstypename.as_ptr()) == c"apfs"
                && disk.f_flags & libc::MNT_IGNORE_OWNERSHIP as u32 == 0
        };
        if !known {
            return None;
        }
        if flags.dots {
            for name in [c".", c".."] {
                list.add(name.to_bytes(), Some(look(at, name)?));
            }
        }
        let [common, _, _, file, more] = flags.sets();
        let access = if flags.long {
            libc::ATTR_CMN_EXTENDED_SECURITY
        } else {
            0
        };
        let mut wanted = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: common | access | ERROR,
            volattr: 0,
            dirattr: 0,
            fileattr: file,
            forkattr: more,
        };
        let mut room = [0u64; 4096];
        // The first answer is short and shows whether the way pays.
        let mut size = 4096;
        loop {
            // SAFETY: the list and the buffer live through the call, and the size is that of the buffer.
            let count = unsafe {
                libc::getattrlistbulk(
                    at,
                    (&raw mut wanted).cast(),
                    room.as_mut_ptr().cast(),
                    size,
                    libc::FSOPT_ATTR_CMN_EXTENDED.into(),
                )
            };
            if count <= 0 {
                return (count == 0).then_some(list);
            }
            // SAFETY: the same memory as bytes, all of it written before.
            let mut rest = unsafe {
                std::slice::from_raw_parts(room.as_ptr().cast::<u8>(), size_of_val(&room))
            };
            let mut asked = 0;
            for _ in 0..count {
                let size = u32::from_ne_bytes(rest.get(..4)?.try_into().ok()?);
                let (row, next) = rest.split_at_checked(size as usize)?;
                rest = next;
                asked += libc::c_int::from(list.row(row, at, flags)?);
            }
            // Folders, links and files with an access list need their own question on top of it.
            if size == 4096 && 2 * asked > count {
                return None;
            }
            size = size_of_val(&room);
        }
    }

    /// One answer of `getattrlistbulk`: its size, the sets of values that it has, the values in the
    /// order of their bits, and the name. Says whether the name needed a question of its own.
    fn row(&mut self, row: &[u8], at: libc::c_int, flags: &Flags) -> Option<bool> {
        let word = |i: usize| Some(u32::from_ne_bytes(row.get(i..i + 4)?.try_into().ok()?));
        let long = |i: usize| Some(i64::from_ne_bytes(row.get(i..i + 8)?.try_into().ok()?));
        if word(4)? & (libc::ATTR_CMN_NAME | ERROR) != libc::ATTR_CMN_NAME {
            return None;
        }
        let start = 24 + word(24)? as usize;
        let name = CStr::from_bytes_with_nul(row.get(start..start + word(28)? as usize)?).ok()?;
        if name.to_bytes().starts_with(b".") && !(flags.dots || flags.hidden) {
            return Some(false);
        }
        // A folder, a link or a file with an access list has other sets.
        let sets = flags.sets();
        let whole = (0..5).all(|i| word(4 + 4 * i) == Some(sets[i]));
        // VREG
        if !whole || word(32)? != 1 || flags.long && word(64)? & SPECIAL != 0 {
            self.add(name.to_bytes(), Some(look(at, name)?));
            return Some(true);
        }
        // SAFETY: zeros are a valid value.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        (stat.st_mtime, stat.st_mtime_nsec) = (long(36)?, long(44)?);
        if !flags.long {
            stat.st_size = long(52)?;
            self.add(name.to_bytes(), Some(stat));
            return Some(false);
        }
        (stat.st_uid, stat.st_gid) = (word(52)?, word(56)?);
        stat.st_mode = libc::S_IFREG | (word(60)? & 0o7777) as libc::mode_t;
        stat.st_nlink = word(68)?.try_into().ok()?;
        (stat.st_blocks, stat.st_size) = (long(72)? / 512, long(80)?);
        self.add(name.to_bytes(), Some(stat));
        *self.bare.last_mut()? = long(88)? as u64 & NO_ATTRIBUTES != 0;
        Some(false)
    }

    fn folder(path: &CStr, flags: &Flags) -> Option<Self> {
        // macOS enters the folder. One that may only be read is an error there, even an empty one.
        let above = look(libc::AT_FDCWD, &join(path.to_bytes(), b"..")?)?;
        // /dev/fd shows the files of the process that asks.
        if above.st_dev as u64 == files::devfs()? {
            return None;
        }
        if flags.stats()
            && let Some(list) = Self::bulk(path, flags)
        {
            return Some(list);
        }
        let mut list = Self::default();
        // SAFETY: the path is terminated. The stream belongs to this function until
        // closedir, and an entry is used only until the next readdir.
        unsafe {
            let stream = libc::opendir(path.as_ptr());
            if stream.is_null() {
                return None;
            }
            let errno = libc::__error();
            let valid = loop {
                *errno = 0;
                let entry = libc::readdir(stream);
                if entry.is_null() {
                    break *errno == 0;
                }
                let raw = (&raw const (*entry).d_name).cast::<u8>();
                let name = std::slice::from_raw_parts(raw, (*entry).d_namlen as usize);
                let shown = match name {
                    b"." | b".." => flags.dots,
                    [b'.', ..] => flags.dots || flags.hidden,
                    _ => true,
                };
                if !shown {
                    continue;
                }
                let mut stat = None;
                if flags.stats() {
                    stat = look(libc::dirfd(stream), CStr::from_ptr(raw.cast()));
                    if stat.is_none() {
                        break false;
                    }
                }
                list.add(name, stat);
            };
            (libc::closedir(stream) == 0 && valid).then_some(list)
        }
    }

    fn order(&self, flags: &Flags) -> Option<Vec<usize>> {
        if self.names.len() < 2 {
            return Some((0..self.names.len()).collect());
        }
        let texts: Vec<_> = (0..self.names.len()).map(|i| self.name(i)).collect();
        let mut order: Vec<usize> = match flags.c {
            false => {
                let collator = flags
                    .collator
                    .get_or_init(|| files::collator(false).flatten());
                let collator = collator.as_ref()?;
                // Two names can contradict each other, so judge all of them together.
                if texts.iter().any(|name| name.contains(&b'\n'))
                    || !collator.certain(&texts.concat())
                {
                    return None;
                }
                collator.sorted(&texts)?
            }
            true => {
                let mut order: Vec<_> = (0..texts.len()).collect();
                order.sort_unstable_by_key(|&i| texts[i]);
                order
            }
        };
        // A stable sort keeps the names in order where the times or sizes are equal.
        match flags.sort {
            Sort::Name => {}
            Sort::Time => order.sort_by_key(|&i| {
                let stat = &self.stats[i];
                Reverse((stat.st_mtime, stat.st_mtime_nsec))
            }),
            Sort::Size => order.sort_by_key(|&i| Reverse(self.stats[i].st_size)),
        }
        if flags.reverse {
            order.reverse();
        }
        Some(order)
    }
}

fn look(at: libc::c_int, name: &CStr) -> Option<libc::stat> {
    // SAFETY: the name is terminated, and success fills the structure.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        let code = libc::fstatat(at, name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW);
        (code == 0).then_some(stat)
    }
}

/// Names of users and groups by number.
#[derive(Default)]
struct Owners([Vec<(u32, Vec<u8>)>; 2]);

impl Owners {
    fn learn(&mut self, group: bool, id: u32) -> Option<()> {
        let known = &mut self.0[usize::from(group)];
        if known.iter().any(|(other, _)| *other == id) {
            return Some(());
        }
        let mut buffer = vec![0u8; 16 << 10];
        let (space, size) = (buffer.as_mut_ptr().cast(), buffer.len());
        // SAFETY: every pointer is valid for the call and the name lies in the buffer.
        let name = unsafe {
            let (code, name) = if group {
                let mut row: libc::group = std::mem::zeroed();
                let mut found = std::ptr::null_mut();
                let code = libc::getgrgid_r(id, &mut row, space, size, &mut found);
                (code, (!found.is_null()).then_some(row.gr_name))
            } else {
                let mut row: libc::passwd = std::mem::zeroed();
                let mut found = std::ptr::null_mut();
                let code = libc::getpwuid_r(id, &mut row, space, size, &mut found);
                (code, (!found.is_null()).then_some(row.pw_name))
            };
            if code != 0 {
                return None;
            }
            name.map(|name| CStr::from_ptr(name).to_bytes().to_vec())
        };
        known.push((id, name.unwrap_or_else(|| id.to_string().into_bytes())));
        Some(())
    }

    fn name(&self, group: bool, id: u32) -> &[u8] {
        let known = &self.0[usize::from(group)];
        known
            .iter()
            .find(|(other, _)| *other == id)
            .map_or(b"", |(_, name)| name)
    }
}

fn mode(stat: &libc::stat) -> Option<[u8; 10]> {
    let mode = stat.st_mode;
    let mut text = *b"-rwxrwxrwx";
    text[0] = match mode & libc::S_IFMT {
        libc::S_IFREG => b'-',
        libc::S_IFDIR => b'd',
        libc::S_IFLNK => b'l',
        libc::S_IFIFO => b'p',
        libc::S_IFSOCK => b's',
        // Devices have two numbers in place of a size.
        _ => return None,
    };
    for (i, letter) in text[1..].iter_mut().enumerate() {
        if mode & (0o400 >> i) == 0 {
            *letter = b'-';
        }
    }
    for (at, bit, letter) in [
        (3, libc::S_ISUID, b's'),
        (6, libc::S_ISGID, b's'),
        (9, libc::S_ISVTX, b't'),
    ] {
        if mode & bit != 0 {
            text[at] = if text[at] == b'x' {
                letter
            } else {
                letter.to_ascii_uppercase()
            };
        }
    }
    Some(text)
}

/// `@` for extended attributes, `+` for an access list.
fn mark(path: &CStr) -> u8 {
    // SAFETY: the path is terminated, no attribute is copied and the list is freed.
    unsafe {
        let none = std::ptr::null_mut();
        // macOS takes a file that may not be read as one without attributes.
        if libc::listxattr(path.as_ptr(), none, 0, libc::XATTR_NOFOLLOW) > 0 {
            return b'@';
        }
        // ACL_TYPE_EXTENDED and ACL_FIRST_ENTRY.
        let list = acl_get_link_np(path.as_ptr(), 0x100);
        if list.is_null() {
            return b' ';
        }
        let mut entry = std::ptr::null_mut();
        let some = acl_get_entry(list, 0, &mut entry) == 0;
        acl_free(list);
        if some { b'+' } else { b' ' }
    }
}

fn join(folder: &[u8], name: &[u8]) -> Option<CString> {
    let mut path = Vec::with_capacity(folder.len() + name.len() + 2);
    if !name.starts_with(b"/") {
        path.extend_from_slice(folder);
        if !folder.is_empty() && !folder.ends_with(b"/") {
            path.push(b'/');
        }
    }
    path.extend_from_slice(name);
    CString::new(path).ok()
}

struct Writer<'a> {
    flags: &'a Flags,
    owners: Owners,
    now: i64,
    out: Vec<u8>,
}

impl Writer<'_> {
    /// `folder` is empty for the names of the command itself.
    fn list(&mut self, folder: &[u8], list: &List, order: &[usize]) -> Option<()> {
        if !self.flags.long {
            for &i in order {
                self.out.extend_from_slice(list.name(i));
                self.out.push(b'\n');
            }
            return Some(());
        }
        let mut widths = [0; 4];
        let mut blocks = 0;
        for stat in &list.stats {
            self.owners.learn(false, stat.st_uid)?;
            self.owners.learn(true, stat.st_gid)?;
            let sizes = [
                digits(u64::from(stat.st_nlink)),
                self.owners.name(false, stat.st_uid).len(),
                self.owners.name(true, stat.st_gid).len(),
                digits(u64::try_from(stat.st_size).ok()?),
            ];
            for (width, size) in widths.iter_mut().zip(sizes) {
                *width = size.max(*width);
            }
            blocks += stat.st_blocks;
        }
        let [links, user, group, size] = widths;
        if !folder.is_empty() {
            writeln!(self.out, "total {blocks}").ok()?;
        }
        for &i in order {
            let stat = &list.stats[i];
            let name = list.name(i);
            let path = join(folder, name)?;
            self.out.extend_from_slice(&mode(stat)?);
            self.out.push(if list.bare[i] { b' ' } else { mark(&path) });
            write!(self.out, " {:links$} ", stat.st_nlink).ok()?;
            for (group, id, width) in [(false, stat.st_uid, user), (true, stat.st_gid, group)] {
                let owner = self.owners.name(group, id);
                self.out.extend_from_slice(owner);
                self.out
                    .resize(self.out.len() + width - owner.len() + 2, b' ');
            }
            write!(self.out, "{:size$} ", stat.st_size).ok()?;
            self.time(stat.st_mtime)?;
            self.out.extend_from_slice(name);
            if stat.st_mode & libc::S_IFMT == libc::S_IFLNK {
                let mut target = [0u8; libc::PATH_MAX as usize];
                // SAFETY: the path is terminated and the length is that of the buffer.
                let n = unsafe {
                    libc::readlink(path.as_ptr(), target.as_mut_ptr().cast(), target.len())
                };
                self.out.extend_from_slice(b" -> ");
                self.out
                    .extend_from_slice(&target[..usize::try_from(n).ok()?]);
            }
            self.out.push(b'\n');
        }
        Some(())
    }

    fn time(&mut self, time: i64) -> Option<()> {
        // SAFETY: both pointers are valid and tzset ran before.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&time, &mut tm).is_null() {
                return None;
            }
            tm
        };
        let month = usize::try_from(tm.tm_mon).ok()? * 3;
        let year = i64::from(tm.tm_year) + 1900;
        self.out.extend_from_slice(MONTHS.get(month..month + 3)?);
        write!(self.out, " {:2} ", tm.tm_mday).ok()?;
        let (hour, minute) = (tm.tm_hour, tm.tm_min);
        if self.flags.seconds {
            write!(self.out, "{hour:02}:{minute:02}:{:02} {year} ", tm.tm_sec).ok()
        } else if time + HALF_YEAR > self.now && time <= self.now {
            write!(self.out, "{hour:02}:{minute:02} ").ok()
        } else {
            write!(self.out, " {year} ").ok()
        }
    }
}

fn digits(n: u64) -> usize {
    n.checked_ilog10().unwrap_or(0) as usize + 1
}

/// Whether dates and messages are the ones of plain English.
fn english(key: &str) -> bool {
    ["LC_ALL", key, "LANG"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty())
        .is_none_or(|v| v == "C" || v == "POSIX" || v == "en_US.UTF-8" || v == "C.UTF-8")
}

/// Lists names below `cwd`, or below the current folder when that is empty.
pub(crate) fn run(cwd: &Path, args: &[&str], c: bool, out: &mut impl Write) -> Outcome {
    let (mut flags, first) = Flags::read(args)?;
    flags.c = c;
    // The superuser sees hidden names without an option. A host shell has a time zone of its own.
    // SAFETY: geteuid has no conditions.
    if unsafe { libc::geteuid() } == 0
        || SETTINGS.iter().any(|key| std::env::var_os(key).is_some())
        || flags.long && (crate::EMBEDDED || !english("LC_TIME"))
    {
        return None;
    }
    if flags.long {
        // The first question for a name takes longer than all the rest. The system
        // keeps the answer, so the most likely one can be on its way already.
        let _ = std::thread::Builder::new().spawn(|| {
            // SAFETY: these two have no conditions.
            let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
            let mut owners = Owners::default();
            owners.learn(false, user)?;
            owners.learn(true, group)
        });
        // SAFETY: only this thread reads or changes the time zone.
        unsafe { tzset() };
    }
    let names = match &args[first..] {
        [] => &["."],
        names => names,
    };
    let (mut files, mut folders, mut missing) = (List::default(), List::default(), List::default());
    for name in names {
        let path = join(cwd.as_os_str().as_bytes(), name.as_bytes())?;
        if name.is_empty() {
            return None;
        }
        // SAFETY: the path is terminated and errno belongs to this thread.
        let (code, stat) = unsafe {
            let mut stat: libc::stat = std::mem::zeroed();
            let follow = !flags.long && !flags.itself;
            let mut code = if follow {
                libc::stat(path.as_ptr(), &mut stat)
            } else {
                -1
            };
            if code != 0 {
                code = libc::lstat(path.as_ptr(), &mut stat);
            }
            (if code == 0 { 0 } else { *libc::__error() }, stat)
        };
        let folder = stat.st_mode & libc::S_IFMT == libc::S_IFDIR && !flags.itself;
        match code {
            0 if folder => folders.add(name.as_bytes(), Some(stat)),
            0 => files.add(name.as_bytes(), Some(stat)),
            libc::ENOENT => missing.add(name.as_bytes(), None),
            _ => return None,
        }
    }
    let kinds = [&files, &folders, &missing].map(|list| list.names.len());
    // macOS sorts a missing name by other rules, which can disturb all others.
    if kinds[2] > 0
        && (crate::EMBEDDED
            || flags.sort != Sort::Name
            || flags.reverse
            || !english("LC_MESSAGES")
            || std::env::var_os("NLSPATH").is_some()
            || kinds[0] > 0 && kinds[1] > 0 && kinds.iter().any(|&n| n > 1))
    {
        return None;
    }
    let mut writer = Writer {
        flags: &flags,
        owners: Owners::default(),
        // SAFETY: a null pointer asks only for the result.
        now: unsafe { libc::time(std::ptr::null_mut()) },
        out: Vec::with_capacity(8192),
    };
    if kinds[0] > 0 {
        writer.list(b"", &files, &files.order(&flags)?)?;
    }
    for i in folders.order(&flags)? {
        let name = folders.name(i);
        if names.len() > 1 {
            if !writer.out.is_empty() {
                writer.out.push(b'\n');
            }
            writer.out.extend_from_slice(name);
            writer.out.extend_from_slice(b":\n");
        }
        let list = List::folder(&join(cwd.as_os_str().as_bytes(), name)?, &flags)?;
        writer.list(name, &list, &list.order(&flags)?)?;
    }
    let mut errors = Vec::new();
    for i in missing.order(&flags)? {
        errors.extend_from_slice(b"ls: ");
        errors.extend_from_slice(missing.name(i));
        errors.extend_from_slice(b": No such file or directory\n");
    }
    if !errors.is_empty() {
        // As in macOS a closed error output changes nothing.
        let _ = std::io::stderr().write_all(&errors);
    }
    Some(out.write_all(&writer.out).map(|()| u8::from(kinds[2] > 0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File, Permissions};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;
    use std::time::{Duration, SystemTime};

    /// The own answer and the one of macOS, in the C locale.
    fn both(args: &[&str]) -> (Option<(u8, Vec<u8>)>, (u8, Vec<u8>)) {
        let mut out = Vec::new();
        let own = run(Path::new(""), args, true, &mut out).map(|code| (code.unwrap(), out));
        let mac = Command::new("/bin/ls")
            .args(args)
            .env_clear()
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        (own, (mac.status.code().unwrap() as u8, mac.stdout))
    }

    #[test]
    fn one_question_for_a_folder_has_the_values_of_lstat() {
        let own = std::env::temp_dir().join(format!("jutils-ls-all-{}", std::process::id()));
        // Other tests change the temporary folder, and `..` is in the list.
        let root = &own.join("all");
        fs::create_dir_all(root).unwrap();
        let at = |name: &str| root.join(name).to_str().unwrap().to_owned();
        // Long names, so that the system needs several answers.
        for i in 0..600 {
            fs::write(at(&format!("{i:0200}")), vec![b'x'; i * 9]).unwrap();
        }
        fs::write(at("plain"), "text\n".repeat(20_000)).unwrap();
        fs::hard_link(at("plain"), at("second name")).unwrap();
        File::create(at("holes")).unwrap().set_len(1 << 24).unwrap();
        for name in ["packed", "packed in parts"] {
            fs::write(at(name), "").unwrap();
        }
        fs::write(at("packed in parts/..namedfork/rsrc"), vec![b'r'; 70_000]).unwrap();
        fs::write(at("two parts"), "data").unwrap();
        fs::write(at("two parts/..namedfork/rsrc"), vec![b'r'; 70_000]).unwrap();
        fs::write(at("\u{e9} set"), "").unwrap();
        fs::set_permissions(at("\u{e9} set"), Permissions::from_mode(0o6711)).unwrap();
        fs::create_dir(at("folder")).unwrap();
        symlink("nowhere", at("link")).unwrap();
        for command in [
            &["/usr/bin/mkfifo", &at("pipe")][..],
            &["/usr/bin/xattr", "-w", "k", "v", &at("holes")],
            &["/bin/chmod", "+a", "staff allow read", &at("second name")],
            // What macOS keeps for compressed files of 5 and of 100,000 bytes.
            &[
                "/usr/bin/xattr",
                "-wx",
                "com.apple.decmpfs",
                "66706d63030000000500000000000000ff68656c6c6f",
                &at("packed"),
            ],
            &[
                "/usr/bin/xattr",
                "-wx",
                "com.apple.decmpfs",
                "66706d6304000000a086010000000000",
                &at("packed in parts"),
            ],
        ] {
            let done = Command::new(command[0]).args(&command[1..]).status();
            assert!(done.unwrap().success(), "{command:?}");
        }
        for (name, size) in [("packed", 5), ("packed in parts", 100_000)] {
            let packed = CString::new(at(name)).unwrap();
            // SAFETY: the path is terminated.
            assert_eq!(
                unsafe { libc::chflags(packed.as_ptr(), libc::UF_COMPRESSED) },
                0
            );
            let stat = look(libc::AT_FDCWD, &packed).unwrap();
            assert_eq!((stat.st_flags, stat.st_size), (libc::UF_COMPRESSED, size));
        }
        let path = CString::new(root.as_os_str().as_bytes()).unwrap();
        for option in ["-la", "-at"] {
            let flags = Flags::read(&[option]).unwrap().0;
            let list = List::bulk(&path, &flags).unwrap();
            assert_eq!(list.names.len(), 600 + 12);
            let values = |s: &libc::stat| {
                let rest = (s.st_mode, s.st_nlink, s.st_uid, s.st_gid, s.st_blocks);
                let sorting = (s.st_size, s.st_mtime, s.st_mtime_nsec);
                (sorting, flags.long.then_some(rest))
            };
            for i in 0..list.names.len() {
                let file = join(path.to_bytes(), list.name(i)).unwrap();
                let usual = look(libc::AT_FDCWD, &file).unwrap();
                assert_eq!(values(&list.stats[i]), values(&usual), "{file:?}");
                // macOS can add com.apple.provenance to every new file.
                if list.name(i).len() == 200 {
                    assert_eq!(list.bare[i], flags.long && mark(&file) == b' ', "{file:?}");
                } else {
                    assert!(!list.bare[i] || mark(&file) == b' ', "{file:?}");
                }
            }
        }
        let long = ["-la", &at("")];
        let (answer, mac) = both(&long);
        assert_eq!(answer, (!crate::EMBEDDED).then_some(mac));
        fs::remove_dir_all(own).unwrap();
    }

    /// `ls -la /usr/bin` took a third more time with one question for all and one for each name.
    #[test]
    fn a_folder_of_links_or_folders_is_read_name_by_name() {
        let root = &std::env::temp_dir().join(format!("jutils-ls-links-{}", std::process::id()));
        let path = |name: &str| CString::new(root.join(name).as_os_str().as_bytes()).unwrap();
        for name in ["files", "links", "folders"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        for i in 0..40 {
            File::create(root.join(format!("files/{i}"))).unwrap();
            symlink("nowhere", root.join(format!("links/{i}"))).unwrap();
            fs::create_dir(root.join(format!("folders/{i}"))).unwrap();
        }
        for option in ["-l", "-t"] {
            let flags = Flags::read(&[option]).unwrap().0;
            let bulk = |name: &str| List::bulk(&path(name), &flags).map(|list| list.names.len());
            assert_eq!(bulk("files"), Some(40));
            assert_eq!((bulk("links"), bulk("folders")), (None, None));
            for name in ["files", "links", "folders"] {
                assert_eq!(List::folder(&path(name), &flags).unwrap().names.len(), 40);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_that_may_be_read_but_not_entered_is_left_to_macos() {
        let root = &std::env::temp_dir().join(format!("jutils-ls-closed-{}", std::process::id()));
        fs::create_dir(root).unwrap();
        let path = root.to_str().unwrap();
        for file in [false, true] {
            if file {
                fs::write(root.join("file"), "").unwrap();
            }
            fs::set_permissions(root, Permissions::from_mode(0o400)).unwrap();
            for args in [&[path][..], &["-1", path], &["-l", path], &["-lt", path]] {
                let (own, mac) = both(args);
                assert_eq!((own, mac.0), (None, 1), "{args:?}");
            }
            fs::set_permissions(root, Permissions::from_mode(0o700)).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn answers_like_macos_without_starting_it() {
        // The part of JBash has no crate for this.
        let root = &std::env::temp_dir().join(format!("jutils-ls-{}", std::process::id()));
        fs::create_dir(root).unwrap();
        let at = |name: &str| root.join(name).to_str().unwrap().to_owned();
        for folder in ["empty", "full/sub", "full/.dot"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let day = 86_400;
        let now = SystemTime::now();
        // Before and after the half year that changes the form of a date, and in the future.
        for (name, size, mode, age) in [
            ("full/a", 0, 0o644, 0),
            ("full/b", 9, 0o4755, 182 * day - 3600),
            ("full/c", 10, 0o2644, 182 * day + 3600),
            ("full/B b", 12_345, 0o1666, 900 * day),
            ("full/.hid", 9, 0o000, 5),
            ("full/\u{e9}", 10, 0o711, -30 * day),
            ("one", 3, 0o600, 60),
            ("two", 3, 0o600, 60),
        ] {
            let file = File::create(root.join(name)).unwrap();
            file.set_len(size).unwrap();
            let age_of = Duration::from_secs(i64::unsigned_abs(age));
            let time = if age < 0 { now + age_of } else { now - age_of };
            file.set_modified(time).unwrap();
            file.set_permissions(Permissions::from_mode(mode)).unwrap();
        }
        for (target, name) in [("full", "link"), ("one", "full/link"), ("none", "broken")] {
            symlink(target, root.join(name)).unwrap();
        }
        for (program, change) in [
            ("/usr/bin/xattr", &["-w", "k", "v"][..]),
            ("/bin/chmod", &["+a", "staff allow read"]),
        ] {
            let file = if program == "/bin/chmod" {
                "one"
            } else {
                "full/a"
            };
            let mut command = Command::new(program);
            assert!(
                command
                    .args(change)
                    .arg(at(file))
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let [full, empty, one, two, link, broken, none] =
            ["full", "empty", "one", "two", "link", "broken", "none"].map(at);
        let names: [&[&str]; 9] = [
            &[&full],
            &[&empty],
            &[&one],
            &[&full, &empty],
            &[&two, &full, &one, &empty],
            &[&link, &broken, &one],
            &[&link],
            &[&one, &none],
            &[&none],
        ];
        let options = [
            "", "-1", "-a", "-A", "-d", "-t", "-r", "-S", "-l", "-la", "-lA", "-ld", "-lt", "-lat",
            "-ltr", "-lS", "-lT", "-laT", "-l1", "-1l", "-dt", "-lSr", "-St", "-tS",
        ];
        let mut answered = 0;
        for option in options {
            for names in names {
                let first = (!option.is_empty()).then_some(option);
                let args: Vec<_> = first.into_iter().chain(names.iter().copied()).collect();
                let (own, mac) = both(&args);
                let sorted = option.contains(['t', 'S', 'r']);
                let missing = names.contains(&&*none);
                let long = option.contains('l') && option != "-l1";
                // The place of a missing name among times and sizes is left to macOS,
                // and in a host shell every missing name and long list.
                if missing && sorted || crate::EMBEDDED && (missing || long) {
                    assert_eq!(own, None, "{args:?}");
                } else {
                    assert_eq!(own, Some(mac), "{args:?}");
                    answered += 1;
                }
            }
        }
        assert!(answered > if crate::EMBEDDED { 80 } else { 180 });
        for args in [
            &["-R", &*full][..],
            &["-lh", &full],
            &[""],
            &["-ln", &full],
            &["/dev"],
        ] {
            let refused = both(args).0.is_none();
            assert_eq!(refused, args != ["/dev"], "{args:?}");
        }
        // Devices have two numbers in place of a size.
        assert_eq!(both(&["-l", "/dev/null"]).0, None);
        // This process has other files open than `ls`. One closed meanwhile spoils a single try.
        symlink("/dev/fd", root.join("fds")).unwrap();
        for _ in 0..20 {
            assert!(run(Path::new(""), &[&at("fds/")], true, &mut Vec::new()).is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }
}
