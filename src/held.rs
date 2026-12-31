//! What the searches of a batch have read, for the ones behind them.
//!
//! macOS lets programs open files one after another, so a second search of the same folders took
//! as long as the first one. A [Stamp] tells without opening that a file or folder is as it was.
//! Only this process has the bytes, and only until it ends.
use crate::rules::Present;
use crate::stamp::Stamp;
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{CString, OsStr},
    fs::File,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Bytes that stay in memory. What does not fit is opened each time.
const LIMIT: usize = 32 << 20;
/// What an entry costs besides its path and its bytes or names.
const ENTRY: usize = 256;

/// The files and folders in a folder in the order of readdir. A folder has `true`.
#[derive(Clone)]
pub(crate) struct Names {
    pub(crate) all: Vec<(CString, bool)>,
    pub(crate) rules: Present,
}

/// By the whole path without links.
type Map<T> = Mutex<HashMap<Vec<u8>, (Stamp, Arc<T>)>>;

#[derive(Default)]
pub(crate) struct Held {
    files: Map<[u8]>,
    folders: Map<Names>,
    size: AtomicUsize,
    /// Where later searches go, without a slash at the end. Nothing else is kept.
    later: Vec<Vec<u8>>,
}

thread_local! {
    static HELD: RefCell<Option<Arc<Held>>> = const { RefCell::new(None) };
}

/// The next search of this thread uses what the ones before it have kept. It keeps what it reads in
/// these folders, whose paths hold no link.
pub(crate) fn share(later: Vec<PathBuf>) {
    let bytes = |path: PathBuf| {
        let mut path = path.into_os_string().into_vec();
        path.pop_if(|last| *last == b'/');
        path
    };
    let later = later.into_iter().map(bytes).collect();
    HELD.with_borrow_mut(|held| {
        // The search before this one has ended, so nobody else has it.
        let old = held.take().and_then(Arc::into_inner).unwrap_or_default();
        *held = Some(Arc::new(Held { later, ..old }));
    });
}

#[cfg(test)]
pub(crate) fn forget() {
    HELD.set(None);
}

/// Keeps from now on all that a search reads.
#[cfg(test)]
pub(crate) fn fresh() {
    forget();
    share(vec!["/".into()]);
}

pub(crate) fn held() -> Option<Arc<Held>> {
    HELD.with_borrow(Clone::clone)
}

fn known<T: ?Sized>(all: &Map<T>, path: &[u8]) -> Option<Arc<T>> {
    let (stamp, known) = all.lock().unwrap().get(path).cloned()?;
    (Stamp::of(Path::new(OsStr::from_bytes(path)))? == stamp).then_some(known)
}

impl Held {
    /// The stamp of an open file or folder that is not read yet, if a later search goes there.
    pub(crate) fn stamp(&self, path: &[u8], file: &File) -> Option<Stamp> {
        let inside = |folder: &Vec<u8>| {
            let rest = path.strip_prefix(&folder[..]);
            rest.is_some_and(|rest| matches!(rest.first(), None | Some(b'/')))
        };
        self.later.iter().any(inside).then(|| Stamp::open(file))?
    }

    /// What is in this file now, unless it has to be read for that.
    pub(crate) fn file(&self, path: &[u8]) -> Option<Arc<[u8]>> {
        known(&self.files, path)
    }

    pub(crate) fn folder(&self, path: &[u8]) -> Option<Arc<Names>> {
        known(&self.folders, path)
    }

    /// The stamp is that of the open file from before its bytes were read. A search calls this
    /// after it has made sure that the file is not its own output.
    pub(crate) fn keep_file(&self, path: &[u8], stamp: Option<Stamp>, bytes: &[u8]) {
        self.keep(&self.files, path, stamp, bytes.len(), || bytes.into());
    }

    /// The stamp is that of the open folder from before its names were read.
    pub(crate) fn keep_folder(&self, path: &[u8], stamp: Option<Stamp>, names: &Names) {
        let each = |(name, _): &(CString, bool)| name.as_bytes().len() + 48;
        let cost = names.all.iter().map(each).sum();
        self.keep(&self.folders, path, stamp, cost, || names.clone().into());
    }

    fn keep<T: ?Sized>(
        &self,
        all: &Map<T>,
        path: &[u8],
        stamp: Option<Stamp>,
        cost: usize,
        copy: impl FnOnce() -> Arc<T>,
    ) {
        let Some(stamp) = stamp else { return };
        let cost = path.len() + cost + ENTRY;
        if self.size.fetch_add(cost, Ordering::Relaxed) + cost > LIMIT {
            self.size.fetch_sub(cost, Ordering::Relaxed);
            return;
        }
        let entry = (stamp, copy());
        all.lock().unwrap().insert(path.to_vec(), entry);
    }
}

/// Changes the memory, so that an answer shows where it comes from.
#[cfg(test)]
pub(crate) fn mark() {
    let held = held().unwrap();
    for (_, bytes) in held.files.lock().unwrap().values_mut() {
        *bytes = Arc::from(&b"memory\n"[..]);
    }
    for (_, names) in held.folders.lock().unwrap().values_mut() {
        let left = |(name, _): &(CString, bool)| name.as_bytes() != b"left out";
        Arc::make_mut(names).all.retain(left);
    }
}

#[test]
fn a_batch_keeps_no_more_than_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (held, half) = (Held::default(), vec![0; LIMIT / 2]);
    let files = [("a", &half[..]), ("b", &half[..]), ("c", &b"small"[..])];
    let sizes = files.map(|(name, bytes)| {
        let path = root.join(name);
        std::fs::write(&path, "").unwrap();
        let stamp = Stamp::of(&path);
        let path = path.as_os_str().as_bytes();
        held.keep_file(path, stamp, bytes);
        held.file(path).map(|bytes| bytes.len())
    });
    assert_eq!(sizes, [Some(LIMIT / 2), None, Some(5)]);
}
