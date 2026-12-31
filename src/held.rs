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
    os::unix::ffi::OsStrExt,
    path::Path,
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
}

thread_local! {
    static HELD: RefCell<Option<Arc<Held>>> = const { RefCell::new(None) };
}

/// From now on the searches that this thread starts keep what they read.
pub(crate) fn share() {
    HELD.set(Some(Arc::default()));
}

pub(crate) fn held() -> Option<Arc<Held>> {
    HELD.with_borrow(Clone::clone)
}

fn known<T: ?Sized>(all: &Map<T>, path: &[u8]) -> Option<Arc<T>> {
    let (stamp, known) = all.lock().unwrap().get(path).cloned()?;
    (Stamp::of(Path::new(OsStr::from_bytes(path)))? == stamp).then_some(known)
}

impl Held {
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
