//! What the file system knows about files and folders, as far as Git's index keeps it.
use std::ffi::CStr;
use std::fs::File;
use std::io::{Error, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    File,
    Folder,
    Link,
    Other,
}

#[derive(Debug, PartialEq)]
pub(super) struct State {
    pub(super) kind: Kind,
    pub(super) mode: u32,
    /// The length of a file or link. For a folder, how many names it holds.
    pub(super) size: u64,
    /// In the order of `Entry::state`.
    pub(super) rest: [u32; 5],
    /// In the order of `Entry::fine`.
    pub(super) fine: [u32; 2],
    /// The file system can find a name in other letters. This says that they are the same.
    pub(super) exact: bool,
}

/// A size that was not asked for, or that the file system does not know.
pub(super) const UNKNOWN: u64 = u64::MAX;

const COMMON: u32 = libc::ATTR_CMN_RETURNED_ATTRS
    | libc::ATTR_CMN_NAME
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_MODTIME
    | libc::ATTR_CMN_CHGTIME
    | libc::ATTR_CMN_OWNERID
    | libc::ATTR_CMN_GRPID
    | libc::ATTR_CMN_ACCESSMASK
    | libc::ATTR_CMN_FILEID;
/// `ATTR_CMN_ERROR`: say so when the values of one name in a list cannot be read.
const ERROR: u32 = 0x2000_0000;

fn wanted(common: u32, folder: u32) -> libc::attrlist {
    libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: common,
        volattr: 0,
        dirattr: folder,
        fileattr: libc::ATTR_FILE_DATALENGTH,
        forkattr: 0,
    }
}

/// The name and the values in one record of the kernel: its length, five masks that say which
/// values follow, and these in the order of their bits. None when one is missing.
fn record(data: &[u8]) -> Option<(&[u8], State)> {
    let word = |at: usize| Some(u32::from_ne_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let long = |at: usize| Some(u64::from_ne_bytes(data.get(at..at + 8)?.try_into().ok()?));
    if word(4)? != COMMON {
        return None;
    }
    let name = 24 + word(24)? as usize;
    let name = data.get(name..(name + word(28)? as usize).checked_sub(1)?)?;
    let (kind, size) = match (word(32)?, word(12)?, word(16)?) {
        (1, _, 0) => return None,
        (1, ..) => (Kind::File, long(88)?),
        (2, 0, _) => (Kind::Folder, UNKNOWN),
        (2, ..) => (Kind::Folder, word(88)?.into()),
        (5, ..) => (Kind::Link, UNKNOWN),
        _ => (Kind::Other, UNKNOWN),
    };
    let rest = [
        long(52)? as u32,
        long(36)? as u32,
        long(80)? as u32,
        word(68)?,
        word(72)?,
    ];
    let fine = [long(60)? as u32, long(44)? as u32];
    Some((
        name,
        State {
            kind,
            mode: word(76)?,
            size,
            rest,
            fine,
            exact: true,
        },
    ))
}

fn missing() -> bool {
    Error::last_os_error().kind() == ErrorKind::NotFound
}

/// The path without following a link at its end. The inner None is a missing one.
pub(super) fn state(path: &CStr) -> Option<Option<State>> {
    let mut wanted = wanted(COMMON, libc::ATTR_DIR_ENTRYCOUNT);
    let mut room = [0u8; 1024];
    // SAFETY: the path ends with NUL, and the size is that of the buffer.
    let done = unsafe {
        libc::getattrlist(
            path.as_ptr(),
            (&raw mut wanted).cast(),
            room.as_mut_ptr().cast(),
            room.len(),
            libc::FSOPT_NOFOLLOW,
        )
    };
    if done != 0 {
        return missing().then_some(None);
    }
    let text = path.to_bytes();
    let last = memchr::memrchr(b'/', text).map_or(0, |cut| cut + 1);
    let Some((name, now)) = record(&room) else {
        return linked(path);
    };
    let exact = name == &text[last..];
    if now.kind == Kind::Link {
        return Some(linked(path)?.map(|now| State { exact, ..now }));
    }
    Some(Some(State { exact, ..now }))
}

/// The usual call, for links, for file systems without such values and for a second look.
pub(super) fn linked(path: &CStr) -> Option<Option<State>> {
    let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the path ends with NUL, and success fills the buffer.
    let info = unsafe {
        if libc::lstat(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return missing().then_some(None);
        }
        info.assume_init()
    };
    let kind = match info.st_mode & libc::S_IFMT {
        libc::S_IFREG => Kind::File,
        libc::S_IFDIR => Kind::Folder,
        libc::S_IFLNK => Kind::Link,
        _ => Kind::Other,
    };
    let times = [info.st_ctime, info.st_mtime].map(|time| time as u32);
    Some(Some(State {
        kind,
        mode: info.st_mode.into(),
        size: if kind == Kind::Folder {
            UNKNOWN
        } else {
            info.st_size as u64
        },
        rest: [
            times[0],
            times[1],
            info.st_ino as u32,
            info.st_uid,
            info.st_gid,
        ],
        fine: [info.st_ctime_nsec, info.st_mtime_nsec].map(|time| time as u32),
        exact: false,
    }))
}

/// Calls `each` for every name in a folder, with one look at the disk for many of them. The sizes of
/// links and folders are left out. The inner None is a missing folder, a link in the path is an error.
pub(super) fn list(
    path: &CStr,
    room: &mut Vec<u64>,
    mut each: impl FnMut(&[u8], State) -> Option<()>,
) -> Option<Option<()>> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
    // SAFETY: the path ends with NUL.
    let folder = unsafe { libc::open(path.as_ptr(), flags) };
    if folder < 0 {
        return missing().then_some(None);
    }
    // SAFETY: nobody else owns the new descriptor.
    let folder = unsafe { File::from_raw_fd(folder) };
    let mut wanted = wanted(COMMON | ERROR, 0);
    room.resize(8192, 0);
    loop {
        // SAFETY: the list and the buffer live through the call, and the size is that of the buffer.
        let count = unsafe {
            libc::getattrlistbulk(
                folder.as_raw_fd(),
                (&raw mut wanted).cast(),
                room.as_mut_ptr().cast(),
                size_of_val(&room[..]),
                0,
            )
        };
        if count <= 0 {
            return (count == 0).then_some(Some(()));
        }
        // SAFETY: the same memory as bytes, all of it written before.
        let mut rest = unsafe {
            std::slice::from_raw_parts(room.as_ptr().cast::<u8>(), size_of_val(&room[..]))
        };
        for _ in 0..count {
            let (name, now) = record(rest)?;
            each(name, now)?;
            let size = u32::from_ne_bytes(rest.get(..4)?.try_into().ok()?);
            rest = rest.get(size as usize..)?;
        }
    }
}

#[test]
fn both_calls_agree_with_lstat_and_one_counts_the_names_of_a_folder() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = |name: &str| std::ffi::CString::new(root.join(name).to_str().unwrap()).unwrap();
    for i in 0..300 {
        let file = root.join(format!("{:0width$}", i, width = 1 + i % 250));
        std::fs::write(&file, vec![b'x'; i * 7]).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode([0o600, 0o700][i % 2])).unwrap();
    }
    symlink("nowhere", root.join("link")).unwrap();
    let pipe = path("pipe");
    // SAFETY: the path ends with NUL.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    // The file system can keep a compressed file, whose length must be the one that readers see.
    std::fs::write(root.join("plain"), "text\n".repeat(20_000)).unwrap();
    let packed = std::process::Command::new("/usr/bin/ditto")
        .arg("--hfsCompression")
        .args([root.join("plain"), root.join("packed")])
        .status();
    assert!(packed.unwrap().success());
    std::fs::create_dir(root.join("folder")).unwrap();
    let mut names = 0;
    let same = |now: &State, usual: &State| {
        assert_eq!(
            (now.kind, now.mode & 0o7777, now.rest, now.fine),
            (usual.kind, usual.mode & 0o7777, usual.rest, usual.fine)
        );
        assert!(now.exact);
    };
    let listed = list(&path(""), &mut Vec::new(), |name, now| {
        let name = path(std::str::from_utf8(name).unwrap());
        let (one, usual) = (state(&name)??, linked(&name)??);
        same(&now, &usual);
        same(&one, &usual);
        match now.kind {
            Kind::File => assert_eq!((now.size, one.size), (usual.size, usual.size)),
            Kind::Link => assert_eq!((now.size, one.size), (UNKNOWN, 7)),
            _ => {}
        }
        names += 1;
        Some(())
    });
    assert_eq!((listed, names), (Some(Some(())), 305));
    assert_eq!(state(&path(".")).unwrap().unwrap().size, names);
    assert_eq!(state(&path("folder")).unwrap().unwrap().size, 0);
    // Where the file system takes other letters for the same name, the answer says so.
    if let Some(other) = state(&path("PLAIN")).unwrap() {
        assert!(!other.exact);
    }
    assert_eq!(state(&path("missing")), Some(None));
    assert_eq!(state(&path("plain/below")), None);
    assert_eq!(
        list(&path("missing"), &mut Vec::new(), |_, _| None),
        Some(None)
    );
    symlink("folder", root.join("way")).unwrap();
    assert_eq!(list(&path("way"), &mut Vec::new(), |_, _| None), None);
}
