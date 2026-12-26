//! Session-local, physical repository reads. The cache is private to one worker.
use crate::symbols;
use memchr::{memchr, memchr_iter, memmem::Finder, memrchr};
use std::{
    ffi::OsStr,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

const MAX_TEXT: usize = 64 << 20;
const MAX_QUERIES: usize = 128;
const CHANGED: &str = "index input changed while reading, retry the query";
const LIMIT: &str = "index limit exceeded, select a narrower directory or path filter";

#[derive(Default)]
pub struct Index(Mutex<Tree>, Mutex<Tree>);

#[derive(Default)]
struct Tree {
    root: PathBuf,
    dirs: Vec<(PathBuf, Metadata)>,
    files: Vec<Document>,
    automaton: Option<(Vec<String>, aho_corasick::AhoCorasick)>,
    terms: Vec<Finder<'static>>,
    watch: Option<Watch>,
    scratch: Vec<u8>,
}

#[derive(Default)]
struct Document {
    path: PathBuf,
    data: Vec<u8>,
    // One negative posting for each resident literal. A positive always
    // requires a real match, including after the file's contents change.
    misses: u128,
    binary: bool,
    symbols: Option<Box<symbols::Symbols>>,
}

const EXCLUDED: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".build",
    "__pycache__",
    ".venv",
    "graphify-out",
    ".next",
    "dist",
];

pub fn validate_root(root: &str) -> io::Result<()> {
    if root != "."
        && root
            .split('/')
            .any(|p| matches!(p, "" | "." | "..") || p.eq_ignore_ascii_case(".git"))
    {
        return Err(io::Error::other(
            "expected a physical relative index directory",
        ));
    }
    Ok(())
}

pub struct Sources<'a> {
    inputs: Vec<symbols::Source<'a>>,
    stats: serde_json::Value,
}

impl Sources<'_> {
    pub fn query(
        &mut self,
        text: &str,
        changes: &[(String, usize, usize)],
        full: bool,
    ) -> io::Result<serde_json::Value> {
        let mut answer = symbols::query(&self.inputs, text, changes, full)?;
        answer["index"] = self.stats.clone();
        self.stats["parsed"] = 0.into();
        Ok(answer)
    }
}

impl Index {
    fn tree(&self, root: &str, source: bool) -> io::Result<std::sync::MutexGuard<'_, Tree>> {
        validate_root(root)?;
        let mutex = if source { &self.1 } else { &self.0 };
        let mut tree = mutex
            .lock()
            .map_err(|_| io::Error::other("index unavailable"))?;
        let path = Path::new(root);
        if tree.root != path || tree.coarse_clock() || !tree.current()? {
            let previous = std::mem::take(&mut *tree);
            drop(previous.watch);
            *tree = Tree::load(path, source)?;
            if source && previous.root == path {
                // Editors often replace a single file via rename. Keep parses for matching
                // paths only until verify() reopens each one and compares every byte.
                let mut prior = previous.files.into_iter().peekable();
                for doc in &mut tree.files {
                    while prior
                        .peek()
                        .is_some_and(|p| p.path.as_os_str() < doc.path.as_os_str())
                    {
                        prior.next();
                    }
                    if prior.peek().is_some_and(|p| p.path == doc.path) {
                        *doc = prior.next().unwrap();
                    }
                }
            }
        }
        Ok(tree)
    }

    // The guard and all borrowed source bytes live only for this read set.
    pub fn with_sources<T>(
        &self,
        root: &str,
        run: impl FnOnce(&mut Sources<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut tree = self.tree(root, true)?;
        tree.verify(None, 1)?;
        let mut remaining = 32usize << 20;
        for s in tree.files.iter().filter_map(|d| d.symbols.as_ref()) {
            remaining = remaining.saturating_sub(s.weight());
        }
        let mut parsed = 0;
        let mut inputs = Vec::with_capacity(tree.files.len());
        let mut binary = 0;
        for doc in &mut tree.files {
            if doc.binary {
                binary += 1;
                continue;
            }
            let path = doc
                .path
                .to_str()
                .ok_or_else(|| io::Error::other("non UTF-8 source path"))?;
            if doc.symbols.is_none() {
                let s = symbols::parse(path, &doc.data)
                    .map_err(|e| io::Error::new(e.kind(), format!("{path}: {e}")))?;
                remaining = remaining.checked_sub(s.weight()).ok_or_else(|| {
                    io::Error::other("symbol cache exceeds 32 MiB, select a narrower directory")
                })?;
                doc.symbols = Some(Box::new(s));
                parsed += 1;
            }
            let symbols = doc.symbols.as_deref().unwrap();

            inputs.push(symbols::Source {
                path,
                data: &doc.data,
                symbols,
            });
        }
        let stats = serde_json::json!({"sources":inputs.len(),"parsed":parsed,"binary_skipped":binary,"root":root,"excluded_dirs":EXCLUDED});
        run(&mut Sources { inputs, stats })
    }

    pub(crate) fn many(
        &self,
        root: &str,
        keys: &[&str],
        out: &mut impl Write,
        workers: usize,
    ) -> io::Result<u8> {
        if keys.is_empty()
            || keys.len() > 512
            || keys
                .iter()
                .any(|k| k.is_empty() || k.contains(['\n', '\0']) || k.len() > 4096)
            || keys.iter().map(|k| k.len()).sum::<usize>() > 65536
        {
            return Err(io::Error::other(
                "expected 1..512 nonempty single-line literals, up to 4096 bytes each and 64 KiB total",
            ));
        }
        let mut tree = self.tree(root, false)?;
        tree.verify(Some(&Finder::new("")), workers)?;
        if tree
            .automaton
            .as_ref()
            .is_none_or(|(patterns, _)| patterns != keys)
        {
            let machine = aho_corasick::AhoCorasick::builder()
                .kind(Some(aho_corasick::AhoCorasickKind::ContiguousNFA))
                .build(keys)
                .map_err(io::Error::other)?;
            tree.automaton = Some((keys.iter().map(|s| s.to_string()).collect(), machine));
        }
        let machine = &tree.automaton.as_ref().unwrap().1;
        let mut matched = false;
        for doc in &tree.files {
            if !doc.binary {
                matched |= doc.matching_lines(|s| machine.find(s).map(|hit| hit.start()), out)?;
            }
        }
        Ok(u8::from(!matched))
    }

    pub fn run(&self, args: &[&str], out: &mut impl Write) -> io::Result<u8> {
        if let ["many", root, terms @ ..] = args {
            return self.many(root, terms, out, 1);
        }
        self.run_many(&[args], &mut [out]).map(|codes| codes[0])
    }

    pub fn run_many(&self, queries: &[&[&str]], outputs: &mut [impl Write]) -> io::Result<Vec<u8>> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected index files DIR [PATH_TEXT] or index lines DIR TEXT [PATH_TEXT]",
            )
        };
        let Some([mode, root, ..]) = queries.first().copied() else {
            return Err(invalid());
        };
        if queries.len() > MAX_QUERIES || queries.len() != outputs.len() {
            return Err(invalid());
        }
        let lines = *mode == "lines";
        let mut keys = Vec::with_capacity(queries.len());
        let mut filter = "";
        for q in queries {
            let [m, dir, args @ ..] = *q else {
                return Err(invalid());
            };
            if m != mode || dir != root {
                return Err(invalid());
            }
            match (*m, args) {
                ("files", []) => keys.push(""),
                ("files", [name]) => keys.push(*name),
                ("lines", [text] | [text, _])
                    if !text.is_empty() && !text.contains(['\n', '\0']) =>
                {
                    let name = args.get(1).copied().unwrap_or("");
                    if !keys.is_empty() && name != filter {
                        return Err(invalid());
                    }
                    filter = name;
                    keys.push(*text);
                }
                _ => return Err(invalid()),
            }
        }
        if keys.iter().any(|s| s.len() > 4096) || filter.len() > 4096 {
            return Err(invalid());
        }
        let mut tree = self.tree(root, false)?;
        let mut codes = vec![u8::from(lines); queries.len()];
        if !lines {
            for (key, out) in keys.into_iter().zip(outputs) {
                let name = Finder::new(key);
                for doc in &tree.files {
                    if name.find(doc.path.as_os_str().as_bytes()).is_some() {
                        out.write_all(doc.name(false)?)?;
                        out.write_all(b"\n")?;
                    }
                }
            }
            return Ok(codes);
        }

        let name = Finder::new(filter);
        tree.verify(Some(&name), 1)?;
        let ids = tree.intern(&keys);
        let Tree { files, terms, .. } = &mut *tree;
        for doc in files {
            if doc.binary || doc.data.is_empty() {
                continue;
            }
            for ((&id, out), code) in ids.iter().zip(&mut *outputs).zip(&mut codes) {
                let bit = 1u128 << id;
                if doc.misses & bit == 0 {
                    if doc.matching_lines(|s| terms[id].find(s), out)? {
                        *code = 0;
                    } else {
                        doc.misses |= bit;
                    }
                }
            }
        }
        Ok(codes)
    }
}

enum ReadError {
    Changed,
    Input(io::Error),
    Resource(io::Error),
}

// Retry only when every failure is a resource error. Keep path order among peers.
fn merge_reads(first: Result<(), ReadError>, next: Result<(), ReadError>) -> Result<(), ReadError> {
    match (&first, &next) {
        (Ok(()), _)
        | (Err(ReadError::Resource(_)), Err(ReadError::Changed | ReadError::Input(_))) => next,
        _ => first,
    }
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        Self::Input(error)
    }
}

impl From<ReadError> for io::Error {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Changed => io::Error::other(CHANGED),
            ReadError::Input(e) | ReadError::Resource(e) => e,
        }
    }
}

fn open(path: &Path, dir: bool) -> Result<File, ReadError> {
    let mut flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY;
    if dir {
        flags |= libc::O_DIRECTORY;
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .map_err(|e| {
            let error = io::Error::new(e.kind(), format!("{}: {e}", path.display()));
            match e.raw_os_error() {
                Some(libc::EMFILE | libc::ENFILE) => ReadError::Resource(error),
                _ => ReadError::Input(error),
            }
        })?;
    // SAFETY: f is open and "." is a terminated string.
    if dir
        && unsafe { libc::faccessat(f.as_raw_fd(), c".".as_ptr(), libc::X_OK, libc::AT_EACCESS) }
            < 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(f)
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

// A burst of readers can saturate the filesystem before the one-minute
// load average moves. Uncontended warm reads measured about 16 µs per file.
fn spare_capacity(count: usize, elapsed: std::time::Duration, load: f64, cores: usize) -> bool {
    elapsed <= std::time::Duration::from_micros(24 * count as u64)
        && (0.0..cores as f64 * 0.75).contains(&load)
}

fn system_load() -> f64 {
    let mut load = 0.0;
    // SAFETY: getloadavg writes at most one double into the supplied slot.
    if unsafe { libc::getloadavg(&mut load, 1) } == 1 {
        load
    } else {
        -1.0
    }
}

impl Tree {
    fn load(root: &Path, source: bool) -> io::Result<Self> {
        let mut tree = Self {
            root: root.to_owned(),
            watch: Watch::new(),
            ..Self::default()
        };
        let mut pending = vec![(root.to_owned(), 0)];
        let mut path_bytes = 0;
        while let Some((path, depth)) = pending.pop() {
            let dir = open(&path, true)?;
            let meta = dir.metadata()?;
            if let Some(watch) = &mut tree.watch {
                watch.add(&dir);
            }
            let base = if path == Path::new(".") {
                Path::new("")
            } else {
                &path
            };
            entries(dir, |name, kind| {
                if source && kind == libc::DT_DIR && EXCLUDED.iter().any(|d| name == OsStr::new(d))
                {
                    return Ok(());
                }
                let child = base.join(name);
                if source && kind != libc::DT_DIR {
                    let path = child
                        .to_str()
                        .ok_or_else(|| io::Error::other("non UTF-8 path in source tree"))?;
                    if !symbols::supported(path) {
                        return Ok(());
                    }
                }
                path_bytes += child.as_os_str().len();
                if path_bytes > 16 << 20 {
                    return Err(io::Error::other(LIMIT));
                }
                if kind == libc::DT_DIR {
                    if depth == 64 || tree.dirs.len() + pending.len() + 1 >= 4096 {
                        return Err(io::Error::other(LIMIT));
                    }
                    pending.push((child, depth + 1));
                } else {
                    if tree.files.len() == 65_536 {
                        return Err(io::Error::other(LIMIT));
                    }
                    tree.files.push(Document {
                        path: child,
                        ..Document::default()
                    });
                }
                Ok(())
            })?;
            tree.dirs.push((path, meta));
        }
        tree.files
            .sort_unstable_by(|a, b| a.path.as_os_str().cmp(b.path.as_os_str()));
        if !tree.current()? {
            return Err(io::Error::other(CHANGED));
        }
        Ok(tree)
    }

    // A coarse timestamp can hide several directory edits within one tick.
    fn coarse_clock(&self) -> bool {
        self.dirs
            .iter()
            .any(|(_, m)| m.mtime_nsec() == 0 && m.ctime_nsec() == 0)
    }

    fn current(&self) -> io::Result<bool> {
        if self.watch.as_ref().is_some_and(Watch::changed) {
            return Ok(false);
        }
        for (path, before) in &self.dirs {
            let Ok(dir) = open(path, true) else {
                return Ok(false);
            };
            if !same(before, &dir.metadata()?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn verify(&mut self, name: Option<&Finder<'_>>, workers: usize) -> io::Result<()> {
        if let Err(err) = self.refresh(name, workers) {
            *self = Self::default();
            return Err(err);
        }
        Ok(())
    }

    fn refresh(&mut self, name: Option<&Finder<'_>>, workers: usize) -> io::Result<()> {
        let remaining = AtomicUsize::new(MAX_TEXT);
        // Keep small queries and descriptor-constrained sessions serial. Workers
        // own disjoint slices. Only emit in path order after all checks pass.
        let mut files = &mut self.files[..];
        let parallel = if workers > 1 && files.len() >= 128 && self.watch.is_some() {
            // Time the first real reads and retain their results and budget.
            let (sample, rest) = files.split_at_mut((files.len() / 4).min(256));
            files = rest;
            let start = std::time::Instant::now();
            Self::refresh_files(sample, name, &mut self.scratch, &remaining)?;
            spare_capacity(
                sample.len(),
                start.elapsed(),
                system_load(),
                std::thread::available_parallelism().map_or(0, usize::from),
            )
        } else {
            false
        };
        #[cfg(test)]
        let injected = tests::READER_ERROR.take();
        #[cfg(test)]
        let parallel = parallel || (workers > 1 && injected.is_some());
        if parallel {
            let budget = remaining.load(Ordering::Relaxed);
            let chunk = files.len().div_ceil(workers);
            let retry = std::thread::scope(|scope| {
                let mut jobs = Vec::new();
                let mut groups = files.chunks_mut(chunk);
                let first = groups.next().unwrap();
                let mut retry = false;
                for files in groups {
                    let budget = &remaining;
                    let reader = std::thread::Builder::new().spawn_scoped(scope, move || {
                        Self::refresh_files(files, name, &mut Vec::new(), budget)
                    });
                    match reader {
                        Ok(job) => jobs.push(job),
                        Err(_) => {
                            retry = true;
                            break;
                        }
                    }
                }
                let mut result = Self::refresh_files(first, name, &mut self.scratch, &remaining);
                #[cfg(test)]
                if let Some(e) = injected {
                    result = Err(ReadError::Resource(e));
                }
                for job in jobs {
                    let next = job.join().unwrap();
                    result = merge_reads(result, next);
                }
                match result {
                    Ok(()) => Ok(retry),
                    Err(ReadError::Resource(_)) => Ok(true),
                    Err(error) => Err(error),
                }
            })?;
            if retry {
                // Drop provisional bytes before restoring the shared allowance.
                for doc in &mut *files {
                    *doc = Document {
                        path: std::mem::take(&mut doc.path),
                        ..Document::default()
                    };
                }
                Self::refresh_files(files, name, &mut self.scratch, &AtomicUsize::new(budget))?;
            }
        } else {
            Self::refresh_files(files, name, &mut self.scratch, &remaining)?;
        }
        #[cfg(test)]
        if tests::ADD_BEFORE_CHECK.take() {
            std::fs::write(self.root.join("b"), b"hit\n")?;
        }
        if !self.current()? {
            return Err(io::Error::other(CHANGED));
        }
        Ok(())
    }

    fn refresh_files(
        files: &mut [Document],
        name: Option<&Finder<'_>>,
        scratch: &mut Vec<u8>,
        remaining: &AtomicUsize,
    ) -> Result<(), ReadError> {
        for doc in files {
            if let Some(name) = name {
                if name.find(doc.path.as_os_str().as_bytes()).is_none() {
                    doc.data = Vec::new();
                    doc.binary = false;
                    doc.misses = 0;
                    continue;
                }
                doc.name(true)?;
            }
            // Never treat a filename, timestamp or quiet event queue as proof
            // of file permissions or contents. Every batch reopens and rereads.
            let mut f = open(&doc.path, false)?;
            let meta = f.metadata()?;
            if !meta.is_file() {
                return Err(ReadError::Changed);
            }
            let size = meta.len() as usize;
            remaining
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    n.checked_sub(size)
                })
                .map_err(|_| ReadError::Resource(io::Error::other(LIMIT)))?;
            let mut changed = size != doc.data.len();
            if changed {
                doc.data = vec![0; size];
                f.read_exact(&mut doc.data)?;
            } else {
                scratch.resize(scratch.len().max(size.min(128 << 10)), 0);
                for chunk in doc.data.chunks_mut(128 << 10) {
                    let buffer = &mut scratch[..chunk.len()];
                    f.read_exact(buffer)?;
                    if chunk != buffer {
                        chunk.copy_from_slice(buffer);
                        changed = true;
                    }
                }
            }
            if f.read(&mut [0])? != 0 || !same(&meta, &f.metadata()?) {
                return Err(ReadError::Changed);
            }
            if changed {
                doc.symbols = None;
                doc.binary = memchr(0, &doc.data).is_some();
                doc.misses = 0;
            }
        }
        Ok(())
    }

    fn intern(&mut self, keys: &[&str]) -> Vec<usize> {
        if self.terms.len() + keys.len() > MAX_QUERIES
            && self.terms.len()
                + keys
                    .iter()
                    .filter(|key| !self.terms.iter().any(|f| f.needle() == key.as_bytes()))
                    .count()
                > MAX_QUERIES
        {
            self.terms.clear();
            for doc in &mut self.files {
                doc.misses = 0;
            }
        }
        keys.iter()
            .map(|key| {
                self.terms
                    .iter()
                    .position(|f| f.needle() == key.as_bytes())
                    .unwrap_or_else(|| {
                        self.terms.push(Finder::new(key).into_owned());
                        self.terms.len() - 1
                    })
            })
            .collect()
    }
}

impl Document {
    fn name(&self, lines: bool) -> io::Result<&[u8]> {
        let path = self.path.as_os_str().as_bytes();
        if memchr::memchr2(b'\n', b'\r', path).is_some() || (lines && path.contains(&b':')) {
            return Err(io::Error::other(
                "index path contains a record delimiter, use a NUL-delimited file list",
            ));
        }
        Ok(path)
    }

    fn matching_lines(
        &self,
        find: impl Fn(&[u8]) -> Option<usize>,
        out: &mut impl Write,
    ) -> io::Result<bool> {
        let mut rest = self.data.as_slice();
        let mut number = 0;
        while let Some(i) = find(rest) {
            let start = memrchr(b'\n', &rest[..i]).map_or(0, |n| n + 1);
            let end = memchr(b'\n', &rest[i..]).map_or(rest.len(), |n| i + n);
            number += 1 + memchr_iter(b'\n', &rest[..start]).count();
            out.write_all(self.path.as_os_str().as_bytes())?;
            write!(out, ":{number}:")?;
            out.write_all(&rest[start..end])?;
            out.write_all(b"\n")?;
            rest = rest.get(end + 1..).unwrap_or_default();
        }
        Ok(number != 0)
    }
}

fn entries(dir: File, mut visit: impl FnMut(&OsStr, u8) -> io::Result<()>) -> io::Result<()> {
    // SAFETY: fdopendir owns the descriptor on success. We inspect each
    // d_name only until readdir advances this unique directory stream.
    unsafe {
        let fd = dir.into_raw_fd();
        let stream = libc::fdopendir(fd);
        if stream.is_null() {
            let err = io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        let errno = libc::__error();
        let result = loop {
            *errno = 0;
            let entry = libc::readdir(stream);
            if entry.is_null() {
                break if *errno == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                };
            }
            let p = (&raw const (*entry).d_name).cast::<u8>();
            let name = std::slice::from_raw_parts(p, (*entry).d_namlen as usize);
            if matches!(name, b"." | b"..") || name.eq_ignore_ascii_case(b".git") {
                continue;
            }
            let kind = (*entry).d_type;
            if kind == libc::DT_UNKNOWN {
                break Err(io::Error::other("directory entry type unavailable"));
            }
            if matches!(kind, libc::DT_REG | libc::DT_DIR)
                && let Err(e) = visit(OsStr::from_bytes(name), kind)
            {
                break Err(e);
            }
        };
        if libc::closedir(stream) != 0 {
            return Err(io::Error::last_os_error());
        }
        result
    }
}

// Vnode events invalidate membership early. Stamp checks still cover every
// directory, including those beyond the descriptor allowance.
struct Watch {
    queue: OwnedFd,
    dirs: Vec<File>,
}
impl Watch {
    fn new() -> Option<Self> {
        // Two indexes can retain 130 descriptors. Leave small descriptor tables
        // to the host's pipes, jobs and logs. Directory stamp checks always run.
        // SAFETY: getrlimit writes one structure, kqueue returns an owned descriptor.
        unsafe {
            let mut limit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 || limit.rlim_cur < 1024 {
                return None;
            }
            let fd = libc::kqueue();
            if fd < 0 {
                return None;
            }
            let queue = OwnedFd::from_raw_fd(fd);
            (libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0).then(|| Self {
                queue,
                dirs: Vec::new(),
            })
        }
    }
    fn add(&mut self, dir: &File) {
        if self.dirs.len() == 64 {
            return;
        }
        let Ok(file) = dir.try_clone() else { return };
        let event = libc::kevent {
            ident: file.as_raw_fd() as usize,
            filter: libc::EVFILT_VNODE,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_WRITE
                | libc::NOTE_RENAME
                | libc::NOTE_DELETE
                | libc::NOTE_REVOKE
                | libc::NOTE_ATTRIB,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: the event is initialized and its descriptor remains owned.
        if unsafe {
            libc::kevent(
                self.queue.as_raw_fd(),
                &event,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        } == 0
        {
            self.dirs.push(file);
        }
    }
    fn changed(&self) -> bool {
        let mut event = std::mem::MaybeUninit::uninit();
        let zero = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: one writable output slot, poll without blocking.
        unsafe {
            libc::kevent(
                self.queue.as_raw_fd(),
                std::ptr::null(),
                0,
                event.as_mut_ptr(),
                1,
                &zero,
            ) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn fixture() -> (tempfile::TempDir, String) {
        fs::create_dir_all("target").unwrap();
        let tmp = tempfile::tempdir_in("target").unwrap();
        let path = Path::new("target").join(tmp.path().file_name().unwrap());
        (tmp, path.into_os_string().into_string().unwrap())
    }

    fn query(index: &Index, args: &[&str]) -> (u8, Vec<u8>) {
        let mut out = Vec::new();
        (index.run(args, &mut out).unwrap(), out)
    }

    #[test]
    fn busy_or_unknown_capacity_keeps_folder_reads_serial() {
        use std::time::Duration;
        let warm = Duration::from_micros(128 * 16);
        assert!(spare_capacity(128, warm, 12.0, 32));
        assert!(!spare_capacity(128, warm, 24.0, 32));
        assert!(!spare_capacity(128, warm * 3, 1.0, 32));
        assert!(!spare_capacity(128, warm, -1.0, 32));
        assert!(!spare_capacity(128, warm, 0.0, 0));
    }

    // Inject failures without exhausting process-wide limits or racing the scheduler.
    thread_local! {
        pub(super) static ADD_BEFORE_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        pub(super) static READER_ERROR: std::cell::Cell<Option<io::Error>> = const { std::cell::Cell::new(None) };
    }

    #[test]
    fn worker_errors_preserve_input_over_resources_in_both_orders() {
        use io::ErrorKind::{PermissionDenied, UnexpectedEof};
        let cases: [fn() -> Result<(), ReadError>; 7] = [
            || Ok(()),
            || {
                Err(ReadError::Resource(io::Error::from_raw_os_error(
                    libc::EMFILE,
                )))
            },
            || {
                Err(ReadError::Resource(io::Error::from_raw_os_error(
                    libc::ENFILE,
                )))
            },
            || Err(ReadError::Resource(io::Error::other(LIMIT))),
            || Err(ReadError::Changed),
            || Err(io::Error::from(UnexpectedEof).into()),
            || Err(io::Error::from(PermissionDenied).into()),
        ];
        let describe = |result: Result<(), ReadError>| {
            result.err().map(|error| {
                let retry = matches!(error, ReadError::Resource(_));
                let error = io::Error::from(error);
                (retry, error.kind(), error.to_string())
            })
        };
        // Success, resource failure, input failure. Keep path order within each group.
        let priority = [0, 1, 1, 1, 2, 2, 2];
        for (i, first) in cases.iter().enumerate() {
            for (j, second) in cases.iter().enumerate() {
                let expected = if priority[i] >= priority[j] {
                    first
                } else {
                    second
                };
                assert_eq!(
                    describe(merge_reads(first(), second())),
                    describe(expected()),
                    "pair {i}, {j}"
                );
            }
        }
    }

    #[test]
    fn single_file_directory_change_is_not_retried_with_three_workers() {
        let (tmp, root) = fixture();
        fs::write(tmp.path().join("a"), b"miss\n").unwrap();
        ADD_BEFORE_CHECK.set(true);
        let mut out = Vec::new();
        let error = Index::default()
            .many(&root, &["hit"], &mut out, 3)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "index input changed while reading, retry the query"
        );
        assert!(out.is_empty());
    }

    fn retry_reader(errno: i32) {
        let (tmp, root) = fixture();
        fs::write(tmp.path().join("a"), b"hit\n").unwrap();
        READER_ERROR.set(Some(io::Error::from_raw_os_error(errno)));
        let mut out = Vec::new();
        assert_eq!(
            Index::default().many(&root, &["hit"], &mut out, 3).unwrap(),
            0
        );
        assert_eq!(out, format!("{root}/a:1:hit\n").as_bytes());
        assert!(READER_ERROR.take().is_none());
    }

    #[test]
    fn parallel_retry_too_few_descriptors() {
        retry_reader(libc::EMFILE);
    }

    #[test]
    fn parallel_retry_reader_spawn_failure() {
        retry_reader(libc::EAGAIN);
    }

    #[test]
    fn parallel_retry_reports_first_serial_error() {
        let (tmp, root) = fixture();
        let path = tmp.path().join("a");
        fs::write(&path, b"hit\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let mut out = Vec::new();
        let index = Index::default();
        let expected = index
            .many(&root, &["hit"], &mut out, 1)
            .map_err(|e| e.to_string());
        let bytes = std::mem::take(&mut out);
        READER_ERROR.set(Some(io::Error::other(LIMIT)));
        assert_eq!(
            index
                .many(&root, &["hit"], &mut out, 3)
                .map_err(|e| e.to_string()),
            expected
        );
        assert_eq!(out, bytes);
    }

    #[test]
    fn parallel_many_orders_results_and_discards_failed_reads() {
        let (tmp, root) = fixture();
        for i in 0..128 {
            fs::write(tmp.path().join(format!("{i:03}")), b"skip\n").unwrap();
        }
        let mut want = String::new();
        for i in ["000", "043", "086", "127"] {
            fs::write(tmp.path().join(i), b"plain\nhit\n").unwrap();
            want.push_str(&format!("{root}/{i}:2:hit\n"));
        }
        fs::write(tmp.path().join("099"), b"hit\0").unwrap();
        let index = Index::default();
        let mut out = Vec::new();
        assert_eq!(index.many(&root, &["hit"], &mut out, 3).unwrap(), 0);
        assert_eq!(out, want.as_bytes());
        out.clear();
        File::create(tmp.path().join("127"))
            .unwrap()
            .set_len(MAX_TEXT as u64 + 1)
            .unwrap();
        assert!(index.many(&root, &["hit"], &mut out, 3).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn tree_updates_without_notifications_and_never_follows_links() {
        let (tmp, root) = fixture();
        let path = tmp.path();
        fs::create_dir(path.join(".git")).unwrap();
        fs::write(path.join(".git/config"), b"private").unwrap();
        fs::create_dir(path.join("src")).unwrap();
        fs::write(path.join("src/a"), b"abc").unwrap();
        fs::write(path.join("src.rs"), b"text").unwrap();
        symlink("src", path.join("alias")).unwrap();
        symlink("src/a", path.join("link")).unwrap();
        let idx = Index::default();
        let files = ["files", &root];
        assert_eq!(
            query(&idx, &files),
            (0, format!("{root}/src.rs\n{root}/src/a\n").into_bytes())
        );
        idx.0.lock().unwrap().watch = None;
        fs::rename(path.join("src/a"), path.join("src/z")).unwrap();
        fs::write(path.join("src/.hidden"), b"abc").unwrap();
        assert_eq!(
            query(&idx, &["files", &root, "src/"]).1,
            format!("{root}/src/.hidden\n{root}/src/z\n").as_bytes()
        );
        fs::remove_dir_all(path.join("src")).unwrap();
        symlink(".git", path.join("src")).unwrap();
        assert_eq!(query(&idx, &files).1, format!("{root}/src.rs\n").as_bytes());
        assert_eq!(query(&idx, &["lines", &root, "private"]), (1, vec![]));
        for bad in [
            format!("{root}/.git"),
            format!("{root}/src"),
            format!("{root}/alias/sub"),
            format!("{root}/.."),
            String::from("/"),
        ] {
            assert!(idx.run(&["files", &bad], &mut Vec::new()).is_err());
        }
    }

    #[test]
    fn changes_with_preserved_times_invalidate_misses_and_grouped_searches() {
        let (tmp, root) = fixture();
        let file = tmp.path().join("α.rs");
        let needle = b"target target";
        let mut data = vec![b'x'; (128 << 10) - 6];
        data[0] = b'\n';
        data.extend_from_slice(b"------ ------\r\nskip\n---");
        fs::write(&file, &data).unwrap();
        fs::write(tmp.path().join("binary.rs"), b"target\n\0").unwrap();
        fs::write(tmp.path().join("other"), b"target\n").unwrap();
        let idx = Index::default();
        let args = ["lines", &root, "target", ".rs"];
        assert_eq!(query(&idx, &args), (1, vec![]));
        let mtime = fs::metadata(&file).unwrap().modified().unwrap();
        let start = (128 << 10) - 6;
        data[start..start + needle.len()].copy_from_slice(needle);
        data.splice(data.len() - 3.., b"end".iter().copied());
        fs::write(&file, &data).unwrap();
        File::open(&file).unwrap().set_modified(mtime).unwrap();
        let mut out = [Vec::new(), Vec::new(), Vec::new()];
        let statuses = idx
            .run_many(
                &[
                    &args,
                    &["lines", &root, "end", ".rs"],
                    &["lines", &root, "absent", ".rs"],
                ],
                &mut out,
            )
            .unwrap();
        assert_eq!(statuses, [0, 0, 1]);
        let mut expected = format!("{root}/α.rs:2:").into_bytes();
        expected.extend_from_slice(&data[1..start + needle.len() + 2]);
        assert_eq!(out[0], expected);
        assert_eq!(out[1], format!("{root}/α.rs:4:end\n").as_bytes());
        assert!(out[2].is_empty());
        fs::write(tmp.path().join("replacement"), b"gone\n").unwrap();
        fs::rename(tmp.path().join("replacement"), &file).unwrap();
        assert_eq!(query(&idx, &args), (1, vec![]));
    }

    #[test]
    fn full_cache_and_filter_switches_match_a_scalar_reference() {
        let (tmp, root) = fixture();
        let file = tmp.path().join("main.rs");
        let idx = Index::default();
        let rows: Vec<_> = (0..64).map(|i| format!("item_{i:02} ref_{i:02}")).collect();
        let names: Vec<_> = (0..MAX_QUERIES).map(|i| format!("item_{i:02}")).collect();
        let args: Vec<_> = names
            .iter()
            .map(|name| ["lines", root.as_str(), name, ".rs"])
            .collect();
        let queries: Vec<_> = args.iter().map(|q| q.as_slice()).collect();
        for start in [0, 32] {
            let mut data = rows[start..].join("\n").into_bytes();
            data.extend_from_slice(b"\xff");
            fs::write(&file, &data).unwrap();
            for _ in 0..2 {
                let mut outputs = vec![Vec::new(); MAX_QUERIES];
                let codes = idx.run_many(&queries, &mut outputs).unwrap();
                for ((name, out), code) in names.iter().zip(outputs).zip(codes) {
                    let mut expected = Vec::new();
                    for (i, row) in data.split(|&c| c == b'\n').enumerate() {
                        if row.windows(name.len()).any(|p| p == name.as_bytes()) {
                            write!(expected, "{root}/main.rs:{}:", i + 1).unwrap();
                            expected.extend_from_slice(row);
                            expected.push(b'\n');
                        }
                    }
                    assert_eq!(code, u8::from(expected.is_empty()));
                    assert_eq!(out, expected);
                }
            }
            assert_eq!(
                query(&idx, &["lines", &root, "item_01", ".md"]),
                (1, vec![])
            );
            fs::write(&file, []).unwrap();
            assert_eq!(
                query(&idx, &["lines", &root, "item_01", ".rs"]),
                (1, vec![])
            );
        }
    }

    #[test]
    fn rechecks_access_and_size_limits_before_writing() {
        let (tmp, root) = fixture();
        let path = tmp.path().join("item");
        fs::write(&path, b"target").unwrap();
        let idx = Index::default();
        let args = ["lines", &root, "target"];
        assert_eq!(query(&idx, &args).0, 0);
        // SAFETY: geteuid takes no pointers and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
            let mut output = Vec::new();
            assert_eq!(
                idx.run(&args, &mut output).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            assert!(output.is_empty());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        File::create(tmp.path().join("large"))
            .unwrap()
            .set_len(MAX_TEXT as u64 + 1)
            .unwrap();
        let mut output = Vec::new();
        assert!(idx.run(&args, &mut output).is_err());
        assert!(output.is_empty());
        assert_eq!(query(&idx, &["lines", &root, "target", "item"]).0, 0);
    }

    #[test]
    fn record_delimiters_are_never_confused_with_path_bytes() {
        let (tmp, root) = fixture();
        let idx = Index::default();
        fs::write(tmp.path().join("bad\nname"), b"match").unwrap();
        fs::write(tmp.path().join("colon:name"), b"match").unwrap();
        assert!(idx.run(&["files", &root], &mut Vec::new()).is_err());
        assert!(
            idx.run(&["lines", &root, "match", "colon"], &mut Vec::new())
                .is_err()
        );
        assert_eq!(
            query(&idx, &["files", &root, "colon"]).1,
            format!("{root}/colon:name\n").as_bytes()
        );
    }

    #[test]
    fn concurrent_directory_swap_cannot_expose_external_bytes() {
        let (tmp, root) = fixture();
        let directory = tmp.path().join("tree");
        let inside = directory.join("src");
        let outside = tmp.path().join("outside");
        let held = tmp.path().join("original");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(inside.join("file"), b"inside").unwrap();
        fs::write(outside.join("file"), b"outside").unwrap();
        let idx = Index::default();
        let scope = format!("{root}/tree");
        let args = ["lines", &scope, "outside"];
        assert_eq!(query(&idx, &args), (1, vec![]));
        std::thread::scope(|s| {
            s.spawn(|| {
                for _ in 0..32 {
                    fs::rename(&inside, &held).unwrap();
                    symlink("../outside", &inside).unwrap();
                    fs::remove_file(&inside).unwrap();
                    fs::rename(&held, &inside).unwrap();
                }
            });
            for _ in 0..64 {
                let mut out = Vec::new();
                if let Ok(status) = idx.run(&args, &mut out) {
                    assert_eq!(status, 1);
                }
                assert!(out.is_empty());
            }
        });
    }
}
