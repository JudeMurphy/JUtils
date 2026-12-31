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
}

impl List {
    fn name(&self, i: usize) -> &[u8] {
        &self.text[self.names[i].clone()]
    }

    fn add(&mut self, name: &[u8], stat: Option<libc::stat>) {
        let start = self.text.len();
        self.text.extend_from_slice(name);
        self.names.push(start..self.text.len());
        self.text.push(b'\n');
        self.stats.extend(stat);
    }

    fn folder(path: &CStr, flags: &Flags) -> Option<Self> {
        // macOS enters the folder. One that may only be read is an error there, even an empty one.
        look(libc::AT_FDCWD, &join(path.to_bytes(), b"..")?)?;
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
            self.out.push(mark(&path));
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
        fs::remove_dir_all(root).unwrap();
    }
}
