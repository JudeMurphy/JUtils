//! Whether a file or folder is as it was, asked without opening it.
//!
//! macOS counts the changes of each file and folder. getattrlist(2): "an unchanged generation
//! count indicates identical data". The count is 0 while a program has the file mapped to write.
//! Then, on a disk without such counts and in every other case of doubt there is no stamp, and
//! the caller opens and reads as if this file did not exist.
use std::{
    ffi::CString,
    fs::File,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const COMMON: u32 = libc::ATTR_CMN_RETURNED_ATTRS
    | libc::ATTR_CMN_DEVID
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_MODTIME
    | libc::ATTR_CMN_CHGTIME
    | libc::ATTR_CMN_GEN_COUNT
    | libc::ATTR_CMN_FILEID;

/// The answer of the kernel as it is: its size, five masks that say which values follow, then the
/// disk, the kind, the times of the last change of the data and of anything, the count of the
/// changes, the number of the file and, not for a folder, its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp([u32; 21]);

/// This process gives one answer and ends. Then nobody would look at a stamp again.
pub(crate) static ONCE: AtomicBool = AtomicBool::new(false);

impl Stamp {
    /// The last part of the path is not followed, and no other part may be a link.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let flags = libc::FSOPT_ATTR_CMN_EXTENDED | libc::FSOPT_NOFOLLOW_ANY;
        // SAFETY: the path ends with NUL. `ask` gives a list and a buffer of this size.
        Self::ask(|list, room, size| unsafe {
            libc::getattrlist(path.as_ptr(), list, room, size, flags)
        })
    }

    /// Of an open file that is not read yet. A change after this call leads to another stamp.
    pub(crate) fn open(file: &File) -> Option<Self> {
        let flags = libc::FSOPT_ATTR_CMN_EXTENDED;
        // SAFETY: the descriptor is open. `ask` gives a list and a buffer of this size.
        Self::ask(|list, room, size| unsafe {
            libc::fgetattrlist(file.as_raw_fd(), list, room, size, flags)
        })
    }

    fn ask(
        call: impl FnOnce(*mut libc::c_void, *mut libc::c_void, usize) -> libc::c_int,
    ) -> Option<Self> {
        if ONCE.load(Ordering::Relaxed) {
            return None;
        }
        let mut wanted = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            commonattr: COMMON,
            fileattr: libc::ATTR_FILE_DATALENGTH,
            ..Default::default()
        };
        let mut all = [0; 21];
        let size = size_of_val(&all);
        if call((&raw mut wanted).cast(), all.as_mut_ptr().cast(), size) != 0 {
            return None;
        }
        Self::sure(all)
    }

    /// None if an unchanged answer could belong to a changed file.
    fn sure(all: [u32; 21]) -> Option<Self> {
        let whole = match all[7] {
            // VREG and VDIR
            1 => all[0] == 84 && all[4] == libc::ATTR_FILE_DATALENGTH,
            2 => all[0] == 76,
            _ => false,
        };
        // An older disk (HFS+) knows whole seconds only. There the caller reads.
        let fine = all[14] != 0;
        (whole && fine && all[1] == COMMON && all[16] != 0).then_some(Self(all))
    }
}

#[test]
fn an_answer_that_leaves_a_doubt_is_no_stamp() {
    let mut file = [1; 21];
    (file[0], file[1], file[4]) = (84, COMMON, libc::ATTR_FILE_DATALENGTH);
    let mut folder = [1; 21];
    (folder[0], folder[1], folder[7]) = (76, COMMON, 2);
    for sure in [file, folder] {
        assert_eq!(Stamp::sure(sure), Some(Stamp(sure)));
        for (place, number, what) in [
            (0, 80, "another size"),
            (1, COMMON & !libc::ATTR_CMN_GEN_COUNT, "without counts"),
            (7, 5, "a link"),
            (14, 0, "whole seconds"),
            (16, 0, "mapped to write"),
        ] {
            let mut all = sure;
            all[place] = number;
            assert_eq!(Stamp::sure(all), None, "{what}");
        }
    }
}

#[test]
fn every_change_shows_in_the_stamp() {
    use std::{
        fs,
        io::{Seek, Write},
        os::unix::fs::{FileExt, PermissionsExt, symlink},
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (path, other) = (root.join("a"), root.join("b"));
    fs::write(&path, "one\n").unwrap();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut last = Stamp::of(&path).unwrap();
    assert_eq!(Stamp::open(&file), Some(last), "by name and by descriptor");
    fs::read(&path).unwrap();
    assert_eq!(Stamp::of(&path), Some(last), "a reader changes nothing");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let mut changed = |what: &str, folder: bool| {
        let now = Stamp::of(if folder { &root } else { &path }).unwrap();
        assert_ne!(now, last, "{what}");
        last = now;
    };
    file.write_at(b"t", 0).unwrap();
    changed("written", false);
    file.write_at(b"t", 0).unwrap();
    file.set_modified(time).unwrap();
    changed("the same letter, the old time", false);
    fs::hard_link(&path, &other).unwrap();
    changed("another name", false);
    fs::OpenOptions::new()
        .write(true)
        .open(&other)
        .unwrap()
        .write_all(b"x")
        .unwrap();
    changed("written through the other name", false);
    fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
    changed("rights", false);
    file.set_len(2).unwrap();
    changed("shorter", false);
    file.rewind().unwrap();
    // SAFETY: the file has a page, and the map is gone before the end of this block.
    unsafe {
        let (size, all) = (16384, libc::PROT_READ | libc::PROT_WRITE);
        let map = libc::mmap(
            std::ptr::null_mut(),
            size,
            all,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        );
        assert_ne!(map, libc::MAP_FAILED);
        assert_eq!(Stamp::of(&path), None, "mapped to write");
        map.cast::<u8>().write_volatile(b'z');
        assert_eq!(Stamp::open(&file), None);
        libc::munmap(map, size);
    }
    changed("written in memory", false);
    fs::write(&other, "x").unwrap();
    fs::rename(&other, &path).unwrap();
    changed("another file", false);
    for what in ["add", "rename", "remove"] {
        match what {
            "add" => fs::write(&other, "").unwrap(),
            "rename" => fs::rename(&other, root.join("c")).unwrap(),
            _ => fs::remove_file(root.join("c")).unwrap(),
        }
        changed(what, true);
    }
    symlink("a", &other).unwrap();
    symlink(".", root.join("here")).unwrap();
    for none in [&other, &root.join("here/a"), &root.join("none")] {
        assert_eq!(Stamp::of(none), None, "{none:?}");
    }
}
