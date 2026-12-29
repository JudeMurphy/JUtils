//! Explicit multicall entry point. Never parse a shell command or install shims.
const SESSION: bool = false;
const EMBEDDED: bool = false;

// Identify a compatible read dispatcher without launching it or loading any code.
#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__TEXT,__jutils_read2")]
static READ_ABI: u8 = 1;
mod alternatives;
mod collate;
mod diff;
mod files;
#[cfg(target_os = "macos")]
mod filters;
#[cfg(target_os = "macos")]
mod folders;
mod git_config;
#[cfg(target_os = "macos")]
mod history;
#[cfg(target_os = "macos")]
mod lines;
#[cfg(target_os = "macos")]
mod ls;
mod mutations;
#[cfg(target_os = "macos")]
mod named;
mod native_read;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
mod records;
mod regions;
#[cfg(target_os = "macos")]
mod replace;
#[cfg(target_os = "macos")]
mod rules;
#[cfg(target_os = "macos")]
mod run;
#[cfg(target_os = "macos")]
mod sed;
#[cfg(target_os = "macos")]
mod sha256;
mod sorted;
#[cfg(target_os = "macos")]
mod stages;
mod stdio;
mod streams;
#[cfg(target_os = "macos")]
mod tree;
#[cfg(target_os = "macos")]
mod wait;

use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, IsTerminal, Seek, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const HELP: &str = "Usage: jutils [--gnu] TOOL [ARG ...]
       jutils understand [--root DIR] [--full] [--git /path/to/git] QUERY
       jutils impact [--git /path/to/git] [--root DIR] [--full] [QUERY]
       jutils search-many [--root DIR] TEXT ...
       jutils wait [--timeout MS] [--tail N] file PATH | text PATH TEXT | pid PID
       jutils grep [-nFEiw] --block TEXT FILE ...  (each hit with its function, 400 lines at most)
       jutils run [--log NEW_FILE] COMMAND [ARG ...]  (whole output in a log; answers with
       failures, last lines, exit code and time, and returns the exit code of COMMAND)
       jutils failures LOG  (Jest, Playwright, pytest, cargo, Gradle)
       jutils changes  (branch, HEAD, recent commits, status, staged and unstaged diffs)
       jutils git [ARG ...] | jutils apple-git [ARG ...]
       jutils edit [--show] < blocks  (path, <<<<<<< SEARCH or TEXT, old lines or text, =======, new, >>>>>>> REPLACE)
       jutils replace < edits.json  (array of {path, edits: [{old, new}]})
       jutils replace FILE [--all] [--show] [--files OLD_FILE NEW_FILE ...]
       jutils batch TOOL [ARG ...] ::: TOOL [ARG ...] ...
       Batch supports multiple files for head tail grep wc ls cat and sed -n ranges,
       rg, git [-C DIR] status|diff|log|show|rev-parse, and filters after :: such as
       jutils batch git log -9 --oneline :: cut -c1-80 ::: cat LOG :: rg '^FAIL' :: tail -n 8
       jutils pipe grep -aF TEXT FILE :: wc -l
       jutils pipe cat FILE :: grep -aF TEXT [:: wc -l]
       jutils pipe {nl -ba|cat -n} FILE :: sed -n START,ENDp
Tools: grep cut head tail cat sed ls find wc sort uniq tr awk nl
       pwd basename dirname realpath readlink stat rg diff shasum date comm rev cp mkdir rm ps
See README.md for supported fast paths and delegated operations.";

/// Reads of commits, names and files that need no Git. None starts it.
fn own_git(raw: &[OsString], apple: bool) -> Option<ExitCode> {
    #[cfg(target_os = "macos")]
    if !stdio::inherited_closed(1) && stdio::writable(1) && !io::stdout().is_terminal() {
        let args: Vec<_> = raw.iter().map(|arg| arg.to_str()).collect::<Option<_>>()?;
        let answer = if !apple && (args.contains(&"status") || args.ends_with(&["diff", "--stat"]))
        {
            let mut selected = None;
            match (history::status::read(&args, &mut selected), selected) {
                (Some(answer), _) => answer,
                (None, Some(program)) => return Some(exec(OsStr::new(program), raw)),
                (None, None) => history::answer(&args, apple)?,
            }
        } else {
            history::answer(&args, apple)?
        };
        // A closed pipe ends the program as it ends Git.
        // SAFETY: no other thread runs here.
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
        let mut out = io::stdout();
        return Some(match out.write_all(&answer).and_then(|()| out.flush()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("fatal: write failure on standard output: {e}");
                ExitCode::from(128)
            }
        });
    }
    None
}

fn exec(program: &OsStr, args: &[OsString]) -> ExitCode {
    execute(
        Command::new(program)
            .arg0(std::path::Path::new(program).file_name().unwrap_or(program))
            .args(args),
    )
}

fn execute(command: &mut Command) -> ExitCode {
    // Keep Rust's reserved descriptors valid up to exec, then restore the caller's closures.
    for fd in 0..=2 {
        if stdio::inherited_closed(fd) {
            // SAFETY: this only marks a runtime placeholder for closure on exec.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
    }
    let err = command.exec();
    let program = command.get_program();
    eprintln!("jutils: {}: {err}", program.to_string_lossy());
    ExitCode::from(if err.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    })
}

#[cfg(target_os = "macos")]
mod recursive {
    use crate::named::{Output, choose};
    use crate::tree::{Matcher, Request};
    use memchr::{memchr, memchr_iter, memrchr};
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Write};
    use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::{Condvar, Mutex};
    const FILE_LIMIT: usize = 2 << 20;
    // Results held back while a later path can still send the search to BSD grep.
    const STAGED: usize = 16 << 20;

    const WINDOW: usize = 128;

    fn claim(next: usize, head: usize, end: usize) -> std::ops::Range<usize> {
        next..(next + 8).min(head + WINDOW).min(end)
    }

    #[test]
    fn sparse_search_shares_work_without_reading_past_the_window() {
        let mut start = 0;
        let mut claims = 0;
        while start < 4096 {
            let group = claim(start, start, 4096);
            assert!(!group.is_empty());
            start = group.end;
            claims += 1;
        }
        assert_eq!(claims, 512);
        assert_eq!(claim(130, 4, 400), 130..132);
        assert_eq!(claim(132, 4, 400), 132..132);
        assert_eq!(claim(400, 399, 401), 400..401);
    }

    fn readers(count: usize) -> usize {
        count
            .div_ceil(64)
            .clamp(1, if count >= 1024 { 6 } else { 4 })
    }

    #[test]
    fn recursive_readers_keep_the_original_scanner_width() {
        assert_eq!(readers(1), 1);
        assert_eq!(readers(200), 4);
        assert_eq!(readers(3000), 6);
        assert_eq!(readers(30_000), 6);
        assert_eq!(readers(100_000), 6);
    }

    pub(super) fn sigpipe_blocked() -> bool {
        let mut mask = 0;
        // SAFETY: a null input set only queries the calling thread's mask.
        unsafe {
            libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut mask) != 0
                || libc::sigismember(&mask, libc::SIGPIPE) != 0
        }
    }

    struct Search<'a> {
        request: &'a Request<'a>,
        utf8: bool,
        list: bool,
        destination: Option<&'a fs::Metadata>,
        /// Folders reached through a link, such as `/tmp`, and where they are.
        moved: Vec<(&'a str, PathBuf)>,
    }

    #[test]
    fn walk_declines_a_directory_replaced_by_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("child");
        fs::create_dir(&path).unwrap();
        let args = ["-rnF", "needle", "root"];
        let request = Request::new(&args, false).unwrap();
        assert_eq!(walk(&path, &request, &mut Vec::new(), 1), Some(()));
        fs::rename(&path, dir.path().join("other")).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        assert_eq!(walk(&path, &request, &mut Vec::new(), 1), None);
    }

    // BSD grep visits each directory in readdir order, descending immediately.
    fn walk(root: &Path, only: &Request, paths: &mut Vec<PathBuf>, depth: usize) -> Option<()> {
        if depth > 128 {
            return None;
        }
        use std::ffi::{CString, OsStr};
        use std::os::unix::ffi::OsStrExt;

        let dir = CString::new(root.as_os_str().as_bytes()).ok()?;
        let mut folder = crate::folders::Folder::open(&dir, libc::O_NOFOLLOW, Vec::new(), 0)?;
        while let Some((name, kind)) = folder.next()? {
            let name = name.to_bytes();
            if matches!(name, b"." | b"..")
                || kind == libc::DT_LNK
                || crate::files::privacy::component(name)
            {
                continue;
            }
            let mut path = PathBuf::with_capacity(root.as_os_str().len() + 1 + name.len());
            path.push(root);
            path.push(OsStr::from_bytes(name));
            if kind == libc::DT_DIR {
                let meta = fs::symlink_metadata(&path).ok()?;
                if !meta.is_dir() || crate::files::on_devfs(&meta)? {
                    return None;
                }
                if only.wants_folder(path.as_os_str().as_encoded_bytes()) {
                    walk(&path, only, paths, depth + 1)?;
                }
            } else if kind == libc::DT_REG {
                if only.wants_file(path.as_os_str().as_encoded_bytes()) {
                    if paths.len() == 100_000 {
                        return None;
                    }
                    paths.push(path);
                }
            } else {
                return None;
            }
        }
        Some(())
    }

    const SEPARATOR: &[u8] = b"--\n";

    /// BSD grep looks for NUL only in this much of a file.
    const BINARY: usize = 32768;

    /// Opens the file only if no part of the path is a link.
    fn open(path: &Path) -> Option<fs::File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
            .ok()
    }

    impl Search<'_> {
        /// Only the part up to the folder that was asked for may hold links.
        fn open(&self, path: &Path) -> Option<fs::File> {
            for (root, place) in &self.moved {
                match path.strip_prefix(root) {
                    Ok(rest) if rest.as_os_str().is_empty() => return open(place),
                    Ok(rest) => return open(&place.join(rest)),
                    Err(_) => (),
                }
            }
            open(path)
        }

        /// A large file without the text of the pattern needs no decoding.
        fn lacks(&self, f: &mut fs::File, n: usize, buf: &mut Vec<u8>) -> Option<bool> {
            let Some(keep) = self.request.matcher.longest().map(|n| n - 1) else {
                return Some(false);
            };
            buf.resize(buf.len().max(FILE_LIMIT), 0);
            let (mut left, mut carry) = (n, 0);
            while left > 0 {
                let take = left.min(FILE_LIMIT - carry);
                f.read_exact(&mut buf[carry..carry + take]).ok()?;
                left -= take;
                let len = carry + take;
                if !self.request.matcher.absent(&buf[..len]) {
                    return Some(false);
                }
                carry = keep.min(len);
                buf.copy_within(len - carry..len, 0);
            }
            Some(true)
        }

        fn file(&self, path: &Path, buf: &mut Vec<u8>) -> Option<Vec<u8>> {
            let mut f = self.open(path)?;
            let meta = f.metadata().ok()?;
            if self
                .destination
                .is_some_and(|dst| dst.dev() == meta.dev() && dst.ino() == meta.ino())
            {
                return None;
            }
            if !meta.is_file() || meta.len() > 64 << 20 {
                return None;
            }
            let n = meta.len() as usize;
            let mut matcher = &self.request.matcher;
            let bytes = self.request.bytes.as_ref().unwrap_or(matcher);
            let mut utf8 = self.utf8;
            if utf8 && n > FILE_LIMIT {
                let mut head = [0; BINARY];
                f.read_exact_at(&mut head, 0).ok()?;
                if memchr(0, &head).is_some() {
                    (matcher, utf8) = (bytes, false);
                }
            }
            // In a UTF-8 locale validate the entire file before even a list hit.
            // Other patterns than plain text also need the true start of every line.
            let request = self.request;
            let context = request.before + request.after > 0 && !self.list;
            if (utf8 || context || matches!(matcher, Matcher::Text(_, true))) && n > FILE_LIMIT {
                let lacks = self.lacks(&mut f, n, buf)?;
                return (lacks && crate::diff::unchanged(&f, &meta)).then(Vec::new);
            }
            let size = n.min(FILE_LIMIT);
            if buf.len() < size {
                buf.resize(size.next_power_of_two(), 0);
            }
            let data = &mut buf[..size];
            let mut out = Vec::new();
            let path = path.as_os_str().as_encoded_bytes();
            let mut number = 0usize;
            let mut remaining = n;
            let mut carry = 0;
            let mut binary = false;
            let mut partial = false;
            'blocks: while remaining > 0 {
                let take = remaining.min(size - carry);
                f.read_exact(&mut data[carry..carry + take]).ok()?;
                if remaining == n {
                    binary = memchr(0, &data[..size.min(BINARY)]).is_some();
                    if utf8 {
                        // Absent ASCII bytes cannot match, whatever the rest decodes to.
                        if self.request.matcher.absent(data) {
                            break 'blocks;
                        }
                        if binary {
                            matcher = bytes;
                        } else if memchr(0, data).is_some()
                            || !data.is_ascii()
                                && (std::str::from_utf8(data).is_err()
                                    || self.request.matcher.doubtful(data))
                        {
                            return None;
                        }
                    }
                    if binary && self.request.text_only {
                        break 'blocks;
                    }
                }
                remaining -= take;
                let len = carry + take;
                // Keep an incomplete line for the next block. For lines larger
                // than a block, keep the overlap and delegate only on a hit.
                let end = if remaining == 0 {
                    len
                } else {
                    memrchr(b'\n', &data[..len]).map_or(0, |i| i + 1)
                };
                let mut rest = &data[..end];
                if end == 0 {
                    let Matcher::Text(needle, false) = matcher else {
                        return None;
                    };
                    if needle.find(&data[..len]).is_some() {
                        return None;
                    }
                    carry = needle.needle().len() - 1;
                    data.copy_within(len - carry..len, 0);
                    partial = true;
                    continue;
                }
                if context && !binary {
                    let chosen = choose(&|rows| matcher.find(rows), rest, false, usize::MAX);
                    if chosen.is_empty() {
                        break 'blocks;
                    }
                    let mut text = Output {
                        text: Vec::new(),
                        numbered: request.numbered,
                        before: request.before,
                        after: request.after,
                    };
                    text.file(request.names.then_some(path), rest, &chosen);
                    out = text.text;
                    if out.len() > FILE_LIMIT {
                        return None;
                    }
                    break 'blocks;
                }
                while let Some(hit) = matcher.find(rest) {
                    if self.list {
                        out.extend_from_slice(path);
                        out.push(b'\n');
                        break 'blocks;
                    }
                    if binary {
                        out.extend_from_slice(b"Binary file ");
                        out.extend_from_slice(path);
                        out.extend_from_slice(b" matches\n");
                        break 'blocks;
                    }
                    let start = memrchr(b'\n', &rest[..hit]).map_or(0, |i| i + 1);
                    if partial && start == 0 {
                        return None;
                    }
                    partial = false;
                    let end = memchr(b'\n', &rest[hit..]).map_or(rest.len(), |i| hit + i);
                    let needed = path.len() + end - start + 24;
                    if out.len() + needed > FILE_LIMIT {
                        return None;
                    }
                    if out.capacity() > FILE_LIMIT / 2 && out.len() + needed > out.capacity() {
                        out.reserve_exact(FILE_LIMIT - out.len());
                    }
                    if self.request.names {
                        out.extend_from_slice(path);
                        out.push(b':');
                    }
                    if self.request.numbered {
                        number += 1 + memchr_iter(b'\n', &rest[..start]).count();
                        write!(out, "{number}:").ok()?;
                    }
                    out.extend_from_slice(&rest[start..end]);
                    out.push(b'\n');
                    rest = rest.get(end + 1..).unwrap_or_default();
                }
                if remaining > 0 {
                    if self.request.numbered {
                        number += memchr_iter(b'\n', rest).count();
                    }
                    carry = len - end;
                    data.copy_within(end..len, 0);
                    partial = false;
                }
            }
            if !crate::diff::unchanged(&f, &meta) {
                return None;
            }
            Some(out)
        }
    }

    pub(super) fn redirected(
        args: &[&str],
        utf8: bool,
        fd: std::os::fd::BorrowedFd<'_>,
        out: &mut impl Write,
    ) -> crate::files::Outcome {
        use std::os::fd::AsRawFd;
        // On macOS /dev/fd can report a different device than the actual file.
        let dst = fs::File::from(fd.try_clone_to_owned().ok()?)
            .metadata()
            .ok()?;
        let mut limit = std::mem::MaybeUninit::uninit();
        // SAFETY: getrlimit initializes the limit on success.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_FSIZE, limit.as_mut_ptr()) != 0
                || limit.assume_init().rlim_cur != libc::RLIM_INFINITY
            {
                return None;
            }
        }
        // Leave low-space and partial writes to BSD grep's buffered diagnostics.
        let room = |bytes: u64| {
            let mut stats = std::mem::MaybeUninit::uninit();
            // SAFETY: fstatfs initializes stats on success without moving the shared offset.
            let stats = unsafe {
                if libc::fstatfs(fd.as_raw_fd(), stats.as_mut_ptr()) != 0 {
                    return false;
                }
                stats.assume_init()
            };
            stats.f_bavail.saturating_mul(u64::from(stats.f_bsize))
                >= bytes.saturating_add(FILE_LIMIT as u64)
        };
        run(args, out, Some((&dst, &room)), utf8)
    }

    // The search must not read what it writes, also not through another name.
    // Return the bytes that remain to be searched if no path is the output file.
    fn distinct(paths: &[PathBuf], dst: &fs::Metadata) -> Option<u64> {
        paths.iter().try_fold(0u64, |sum, path| {
            let meta = fs::symlink_metadata(path).ok()?;
            ((meta.dev(), meta.ino()) != (dst.dev(), dst.ino())).then(|| sum + meta.len())
        })
    }

    pub(super) fn run(
        args: &[&str],
        out: &mut impl Write,
        destination: Option<(&fs::Metadata, &dyn Fn(u64) -> bool)>,
        utf8: bool,
    ) -> crate::files::Outcome {
        let request = Request::new(args, utf8)?;
        let mut paths = Vec::new();
        // A nonblocking descriptor lock needs no side file and dies with the process.
        let mut admission = None;
        for root in &request.roots {
            let meta = fs::symlink_metadata(root).ok()?;
            if crate::files::on_devfs(&meta)? {
                return None;
            }
            if meta.is_dir() {
                if admission.is_none() {
                    admission = Some(fs::File::open(std::env::current_exe().ok()?).ok()?);
                }
                if request.wants_folder(root.as_bytes()) {
                    walk(Path::new(root), &request, &mut paths, 0)?;
                }
            } else if !meta.is_file() {
                return None;
            } else if request.wants_file(root.as_bytes()) {
                // Recursive grep prints the path even for one explicit file.
                paths.push(PathBuf::from(root));
            }
        }
        // The whole UTF-8 file is validated before the first hit. On the
        // verified null device only the per-file status needs to be retained.
        let discard = utf8 && destination.is_some_and(|(dst, _)| super::is_dev_null(dst));
        let search = Search {
            request: &request,
            utf8,
            list: discard || request.list,
            destination: destination.map(|(dst, _)| dst),
            moved: request
                .roots
                .iter()
                .filter(|root| open(Path::new(root)).is_none())
                .filter_map(|&root| Some((root, fs::canonicalize(root).ok()?)))
                .collect(),
        };
        // -H reads a file that became a symlink like BSD's traversal does. -r would skip it.
        let grep = |path: &PathBuf| {
            let mut cmd = std::process::Command::new("/usr/bin/grep");
            cmd.args(&request.single).arg(path);
            cmd
        };
        // This file can go to native grep on its own, with its answer held back.
        let apart = |path: &PathBuf| {
            fs::symlink_metadata(path).is_ok_and(|m| {
                m.len() <= 64 << 20
                    && destination.is_none_or(|(dst, _)| {
                        discard || (m.dev(), m.ino()) != (dst.dev(), dst.ino())
                    })
            })
        };
        // While another process searches a tree with several readers, one has to do here.
        let alone = admission
            .as_ref()
            .is_none_or(|lock: &fs::File| lock.try_lock().is_ok());
        let jobs = if alone { readers(paths.len()) } else { 1 };
        let mut status = 1;
        // UTF-8 results and files stay private until every path is safe.
        let mut private = utf8 || destination.is_some();
        let mut staged = Vec::new();
        let mut alone_there = 0;
        // Between the lines of two files stands a separator, but not around a binary file.
        let context = request.before + request.after > 0 && !search.list;
        let mut lines = false;
        let mut join = |bytes: &[u8], i: usize, to: &mut dyn Write| {
            let note = [
                b"Binary file ",
                paths[i].as_os_str().as_encoded_bytes(),
                b" matches\n",
            ];
            if context
                && !bytes.is_empty()
                && bytes != note.concat()
                && std::mem::replace(&mut lines, true)
            {
                to.write_all(SEPARATOR)?;
            }
            to.write_all(bytes)
        };
        let mut emit =
            |i: usize, result: Option<Vec<u8>>, out: &mut dyn Write| -> crate::files::Outcome {
                match result {
                    Some(bytes) if bytes.is_empty() => {}
                    Some(_) if discard => status = 0,
                    Some(bytes) => {
                        if status == 1 {
                            status = 0;
                        }
                        if !private {
                            return Some(join(&bytes, i, out).map(|()| status));
                        }
                        join(&bytes, i, &mut staged).ok()?;
                    }
                    None if (private || status == 1) && apart(&paths[i]) => {
                        // Many files of their own cost more than one search there.
                        alone_there += 1;
                        if alone_there > 24 {
                            return None;
                        }
                        // One image or large file must not send the whole tree to native grep.
                        let child = grep(&paths[i]).output().ok()?;
                        if !child.stderr.is_empty() {
                            return None;
                        }
                        match child.status.code() {
                            Some(0) => status = 0,
                            Some(1) => {}
                            _ => return None,
                        }
                        if !private {
                            return Some(join(&child.stdout, i, out).map(|()| status));
                        }
                        join(&child.stdout, i, &mut staged).ok()?;
                    }
                    None if private || status == 1 => return None,
                    None => {
                        if let Err(e) = out.flush() {
                            return Some(Err(e));
                        }
                        // A prefix is already visible. Only delegate this file, never replay the tree.
                        if context {
                            let mut child = grep(&paths[i]);
                            let child = child.stderr(std::process::Stdio::inherit()).output();
                            return Some(child.and_then(|child| match child.status.code() {
                                Some(0) => join(&child.stdout, i, out).map(|()| status),
                                Some(1) => Ok(status),
                                _ => {
                                    status = 2;
                                    out.write_all(&child.stdout).map(|()| status)
                                }
                            }));
                        }
                        let child = grep(&paths[i]).status();
                        match child {
                            Ok(code) if matches!(code.code(), Some(0 | 1)) => {}
                            Ok(code)
                                if std::os::unix::process::ExitStatusExt::signal(&code)
                                    == Some(libc::SIGPIPE) =>
                            {
                                // SAFETY: restore grep's pipe termination in the forwarding process.
                                unsafe {
                                    libc::raise(libc::SIGPIPE);
                                }
                                return Some(Ok(2));
                            }
                            Ok(_) => status = 2,
                            Err(e) => return Some(Err(e)),
                        }
                    }
                }
                if staged.len() > STAGED {
                    // A visible prefix is safe once no later path is the output.
                    // A line can repeat its path and number for every byte.
                    if let Some((dst, room)) = destination
                        && !room(distinct(&paths[i + 1..], dst)?.saturating_mul(32))
                    {
                        return None;
                    }
                    private = false;
                    if let Err(e) = out.write_all(&std::mem::take(&mut staged)) {
                        return Some(Err(e));
                    }
                }
                if i + 1 == paths.len() && !staged.is_empty() {
                    if let Some((_, room)) = destination
                        && !room(staged.len() as u64)
                    {
                        return None;
                    }
                    return Some(out.write_all(&staged).map(|()| status));
                }
                Some(Ok(status))
            };
        if jobs == 1 {
            let mut buf = Vec::new();
            let mut code = 1;
            for (i, path) in paths.iter().enumerate() {
                match emit(i, search.file(path, &mut buf), out)? {
                    Ok(c) => code = c,
                    Err(e) => return Some(Err(e)),
                }
            }
            return Some(Ok(code));
        }

        // Reserve at most one input and one pending output per worker in addition
        // to the shared byte budget. A slow first file cannot block its own slot.

        #[derive(Default)]
        struct Queue {
            next: usize,
            head: usize,
            bytes: usize,
            stopped: bool,
            // A completion covers zero or more misses and one final file.
            slots: Vec<Option<(usize, Option<Vec<u8>>)>>,
        }
        impl Queue {
            fn full(&self) -> bool {
                self.next - self.head >= WINDOW || self.bytes >= FILE_LIMIT
            }
        }
        let queue = Mutex::new(Queue {
            slots: vec![None; WINDOW],
            ..Queue::default()
        });
        let space = Condvar::new();
        let ready = Condvar::new();
        let read = || {
            let mut buf = Vec::new();
            let mut q = queue.lock().unwrap();
            loop {
                q = space
                    .wait_while(q, |q| !q.stopped && q.next < paths.len() && q.full())
                    .unwrap();
                if q.stopped || q.next >= paths.len() {
                    return;
                }
                let group = claim(q.next, q.head, paths.len());
                let mut start = group.start;
                let end = group.end;
                q.next = end;
                drop(q);
                for i in group {
                    let result = search.file(&paths[i], &mut buf);
                    // Publish hits and fallbacks immediately. Consecutive misses
                    // need only one hand-off, even when they finish out of order.
                    if i + 1 < end && result.as_ref().is_some_and(Vec::is_empty) {
                        continue;
                    }
                    let mut queue = queue.lock().unwrap();
                    while !queue.stopped && queue.bytes >= FILE_LIMIT && queue.head != start {
                        queue = space.wait(queue).unwrap();
                    }
                    if queue.stopped {
                        return;
                    }
                    queue.bytes += result.as_ref().map_or(0, Vec::capacity);
                    queue.slots[start % WINDOW] = Some((i, result));
                    if queue.head == start {
                        ready.notify_one();
                    }
                    start = i + 1;
                }
                q = queue.lock().unwrap();
            }
        };
        std::thread::scope(|scope| {
            let mut consume = || {
                for _ in 0..jobs {
                    std::thread::Builder::new().spawn_scoped(scope, read).ok()?;
                }
                let mut code = 1;
                let mut next = 0;
                while next < paths.len() {
                    let (i, result) = {
                        let mut q = queue.lock().unwrap();
                        if q.slots[next % WINDOW].is_none() {
                            drop(q);
                            // Show what is there before waiting for the next file.
                            if let Err(e) = out.flush() {
                                return Some(Err(e));
                            }
                            q = ready
                                .wait_while(queue.lock().unwrap(), |q| {
                                    q.slots[next % WINDOW].is_none()
                                })
                                .unwrap();
                        }
                        let (i, result) = q.slots[next % WINDOW].take().unwrap();
                        let full = q.full();
                        q.bytes -= result.as_ref().map_or(0, Vec::capacity);
                        next = i + 1;
                        q.head = next;
                        if full {
                            space.notify_all();
                        }
                        (i, result)
                    };
                    match emit(i, result, out)? {
                        Ok(c) => code = c,
                        Err(e) => return Some(Err(e)),
                    }
                }
                Some(Ok(code))
            };
            let status = consume();
            queue.lock().unwrap().stopped = true;
            space.notify_all();
            status
        })
    }
}

fn grep_or_native(
    args: &[&str],
    c: bool,
    discard: bool,
    out: &mut impl Write,
) -> Result<io::Result<u8>, Box<Command>> {
    #[cfg(target_os = "macos")]
    if c {
        if let Some(result) = recursive::run(args, out, None, false) {
            return Ok(result);
        }
    } else if tree::recursive(args) {
        if let Some(result) = recursive::run(args, out, None, true) {
            return Ok(result);
        }
    }
    let mut original = None;
    if let Some(result) =
        records::run_retaining_grep("grep", args, out, None, c, Some(&mut original), discard)
    {
        return Ok(result);
    }
    #[cfg(target_os = "macos")]
    if (c || records::verified_utf8_locale())
        && let Some(result) = named::run(std::path::Path::new(""), args, !c, out)
    {
        return Ok(result);
    }
    let mut cmd = Command::new("/usr/bin/grep");
    cmd.arg0("grep");
    if let (Some(mut file), Some((path, options))) = (original, args.split_last()) {
        if let Err(e) = file.rewind() {
            return Ok(Err(e));
        }
        cmd.arg(format!("--label={path}"))
            .args(options)
            .arg("-")
            .stdin(file);
    } else {
        cmd.args(args);
    }
    Err(Box::new(cmd))
}

#[test]
fn grep_fallback_keeps_the_file_open_across_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("label with spaces");
    let other = dir.path().join("other");
    let args = ["-n", "-F", "hit", path.to_str().unwrap()];
    for data in [b"hit first\0\n".as_slice(), b"hit first\nhit last\0\n"] {
        std::fs::write(&path, data).unwrap();
        let expected = Command::new("/usr/bin/grep").args(args).output().unwrap();
        let mut out = Vec::new();
        let mut fallback = grep_or_native(&args, true, false, &mut out).unwrap_err();
        assert!(out.is_empty());
        // Interpose exactly between the failed scan and the native launch.
        std::fs::write(&other, "hit replacement\n").unwrap();
        if data.starts_with(b"hit first\n") {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::rename(&other, &path).unwrap();
        }
        assert_eq!(fallback.output().unwrap(), expected);
    }
}

#[test]
fn parallel_retry_over_half_budget_keeps_grep_write_error() {
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(libc::EFBIG))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let half = 16 << 20;
    let mut text = vec![b'x'; 2 * half + 1];
    text[..3].copy_from_slice(b"hit");
    text[half] = b'\n';
    std::fs::write(file.path(), text).unwrap();
    let args = ["-nF", "hit", file.path().to_str().unwrap()];
    let error = grep_or_native(&args, true, false, &mut Full)
        .unwrap()
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EFBIG));
}

#[test]
fn parallel_grep_numbers_across_the_split_and_defers_binary_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input");
    let mut text = b"other\n".repeat(350_000);
    text.extend_from_slice(b"hit:one\n");
    text.extend_from_slice(&b"blank\n".repeat(350_000));
    text.extend_from_slice(b"hit:\xff");
    std::fs::write(&path, &text).unwrap();
    for (flag, expected) in [
        ("-nF", b"350001:hit:one\n700002:hit:\xff\n".as_slice()),
        ("-cF", b"2\n"),
        ("-vc", b"700000\n"),
    ] {
        let mut out = Vec::new();
        let args = [flag, "hit", path.to_str().unwrap()];
        assert_eq!(
            grep_or_native(&args, true, false, &mut out)
                .unwrap()
                .unwrap(),
            0
        );
        assert_eq!(out, expected);
    }
    text.push(0);
    std::fs::write(&path, text).unwrap();
    let mut out = Vec::new();
    let args = ["-nF", "hit", path.to_str().unwrap()];
    assert!(grep_or_native(&args, true, false, &mut out).is_err());
    assert!(out.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn discarded_grep_stops_at_the_first_match_but_still_checks_what_precedes_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    let path = path.to_str().unwrap();
    let filler = "other line\n".repeat(500_000);
    let run = |args: &[&str], discard| {
        let args = [args, &[path]].concat();
        grep_or_native(&args, true, discard, &mut Vec::new())
            .ok()
            .map(Result::unwrap)
    };
    // The NUL far behind the match sends the complete search to BSD grep.
    std::fs::write(path, format!("hit \n{filler}\0\n")).unwrap();
    for args in [
        &["-nF", "hit"][..],
        &["-F", "hit"],
        &["-cF", "hit"],
        &["-vF", "other"],
        &["-n", "^hit"],
        &["-nE", "^hit[[:space:]]+"],
    ] {
        assert_eq!(run(args, true), Some(0), "{args:?}");
        assert_eq!(run(args, false), None, "{args:?}");
    }
    // The same byte in front of the match, or without one, still decides.
    std::fs::write(path, format!("\0\n{filler}hit\n")).unwrap();
    assert_eq!(run(&["-nF", "hit"], true), None);
    std::fs::write(path, format!("{filler}hit\n")).unwrap();
    assert_eq!(run(&["-nF", "hit"], true), Some(0));
    assert_eq!(run(&["-nF", "absent"], true), Some(1));
}

// Under contention macOS can report EBADF or the devfs device for /dev/fd/1.
fn stdout_metadata() -> io::Result<std::fs::Metadata> {
    use std::os::fd::AsFd;
    std::fs::File::from(io::stdout().as_fd().try_clone_to_owned()?).metadata()
}

#[cfg(target_os = "macos")]
#[test]
fn concurrent_output_checks_do_not_force_rg_to_delegate() {
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;

    let out = std::fs::File::from(io::stdout().as_fd().try_clone_to_owned().unwrap());
    let want = out.metadata().unwrap();
    let ready = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                ready.wait();
                for _ in 0..256 {
                    let got = stdout_metadata().unwrap();
                    assert_eq!((got.dev(), got.ino()), (want.dev(), want.ino()));
                }
            });
        }
    });
}

fn is_dev_null(dst: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    dst.file_type().is_char_device()
        && std::fs::metadata("/dev/null").is_ok_and(|null| null.rdev() == dst.rdev())
}

fn main() -> ExitCode {
    let mut argv = env::args_os().skip(1);
    let first = argv.next();
    let gnu = first.as_deref() == Some(OsStr::new("--gnu"));
    let name = if gnu { argv.next() } else { first };
    let tool = name.as_deref().and_then(OsStr::to_str).unwrap_or("");
    let args: Vec<_> = argv.collect();
    if tool == "grep"
        && !gnu
        && let Some(code) = jcore::block::command(&args)
    {
        return code;
    }
    let prefix = match tool {
        #[cfg(target_os = "macos")]
        "wait" if !gnu => return wait::command(&args),
        #[cfg(target_os = "macos")]
        "run" if !gnu => return run::command(&args),
        #[cfg(target_os = "macos")]
        "failures" | "changes" | "edit" | "replace"
            if !gnu && args.len() == 1 && args[0] == "--help" =>
        {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        #[cfg(target_os = "macos")]
        "failures" if !gnu && args.len() == 1 => {
            return match args[0]
                .to_str()
                .ok_or_else(|| io::Error::other("invalid log path"))
                .and_then(jcore::failures::command)
                .and_then(|s| io::stdout().write_all(s.as_bytes()))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("jutils failures: {e}");
                    ExitCode::from(2)
                }
            };
        }
        #[cfg(target_os = "macos")]
        "changes" if !gnu && args.is_empty() => {
            return match jcore::changes::summary(".")
                .and_then(|s| io::stdout().write_all(s.as_bytes()))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("jutils changes: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        #[cfg(target_os = "macos")]
        "edit" | "replace" if !gnu => {
            let run = if tool == "edit" {
                replace::edit
            } else {
                replace::run
            };
            return match run(&args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("jutils {tool}: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        "--version" => {
            println!("jutils {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        "ls" | "cat" | "pwd" | "realpath" | "cp" | "mkdir" | "rm" => "/bin/",
        "grep" | "cut" | "head" | "tail" | "sed" | "find" | "wc" | "sort" | "uniq" | "tr"
        | "awk" | "nl" | "basename" | "dirname" | "readlink" | "stat" => "/usr/bin/",
        "ps" if !gnu => "/bin/",
        "diff" => "/usr/bin/",
        "shasum" | "comm" | "rev" if !gnu => "/usr/bin/",
        "date" if !gnu => "/bin/",
        "rg" if !gnu => "",
        "git" if !gnu => {
            return own_git(&args, false).unwrap_or_else(|| exec("git".as_ref(), &args));
        }
        "apple-git" if !gnu => {
            // Recognize only known global options, forwarding the original argv unchanged.
            let mut rest = args.as_slice();
            loop {
                match rest {
                    [opt, _, tail @ ..] if opt == "-C" => rest = tail,
                    [opt, tail @ ..] if opt == "--no-pager" => rest = tail,
                    _ => break,
                }
            }
            let git = match rest.first().and_then(|s| s.to_str()) {
                Some(
                    "status" | "diff" | "log" | "show" | "grep" | "cat-file" | "rev-parse"
                    | "ls-files" | "ls-tree" | "blame",
                ) => git_config::apple_git(),
                _ => "/usr/bin/git",
            };
            return own_git(&args, true).unwrap_or_else(|| exec(git.as_ref(), &args));
        }
        "understand" | "impact" | "search-many" if !gnu => {
            return jcore::context::command(tool, &args);
        }
        "pipe" | "batch" if !gnu => "",
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    if gnu {
        return exec(format!("g{tool}").as_ref(), &args);
    }

    let native = || {
        #[cfg(target_os = "macos")]
        if tool == "rg"
            && let Some(threads) = stages::rg_threads()
        {
            let args: Vec<_> = std::iter::once(threads.into())
                .chain(args.iter().cloned())
                .collect();
            return exec("rg".as_ref(), &args);
        }
        exec(format!("{prefix}{tool}").as_ref(), &args)
    };
    let destination = match tool {
        "grep" | "rg" => stdout_metadata().ok(),
        _ => None,
    };
    if tool == "rg" {
        use std::os::unix::fs::FileTypeExt;
        let Some(dst) = &destination else {
            return native();
        };
        if !dst.is_file() && !dst.file_type().is_fifo() && !is_dev_null(dst) {
            return native();
        }
        // Keep Rust's ignored SIGPIPE. Like rg, a closed reader after a match is success.
    } else {
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    let c = match env::var_os("LC_ALL").filter(|v| !v.is_empty()) {
        Some(locale) => locale == "C" || locale == "POSIX",
        None => ["LC_CTYPE", "LC_COLLATE", "LC_NUMERIC", "LANG"]
            .iter()
            .all(|key| env::var_os(key).is_none_or(|v| v.is_empty() || v == "C" || v == "POSIX")),
    };
    let parsed: Option<Vec<_>> = args.iter().map(|s| s.to_str()).collect();
    let standard = files::standard_mode();
    // Keep file mutations out of read-only batches, including all fallback routes.
    if matches!(tool, "cp" | "mkdir" | "rm") {
        if (c || records::english_utf8())
            && standard
            && let Some(a) = parsed.as_deref()
            && let Some(status) = mutations::run(tool, a)
        {
            return ExitCode::from(status);
        }
        return native();
    }
    let writable = !stdio::inherited_closed(1) && stdio::writable(1);
    if !matches!(tool, "batch" | "pipe") && (!writable || stdio::inherited_closed(0)) {
        return native();
    }
    let fast = writable && standard && !io::stdout().is_terminal();
    let mut out = BufWriter::with_capacity(128 * 1024, io::stdout().lock());
    #[cfg(target_os = "macos")]
    if let ("grep", Some(a)) = (tool, parsed.as_deref())
        && tree::recursive(a)
    {
        use std::os::fd::AsFd;
        // Restoring SIGPIPE's disposition does not unblock an inherited mask.
        if !fast || recursive::sigpipe_blocked() || (!c && !records::verified_utf8_locale()) {
            return native();
        }
        let Some(dst) = &destination else {
            return native();
        };
        if dst.is_file() || (!c && is_dev_null(dst)) {
            return match recursive::redirected(a, !c, io::stdout().as_fd(), &mut out) {
                Some(result) => finish(tool, result, &mut out),
                None => native(),
            };
        }
    }
    // The first match settles the exit status when nobody can see the lines.
    let discard = fast && destination.as_ref().is_some_and(is_dev_null);
    let result = match (tool, parsed.as_deref()) {
        ("rg", Some(a)) if discard => {
            records::run_retaining_grep(tool, a, &mut out, None, c, None, true)
        }
        ("grep", Some(a)) if fast => match grep_or_native(a, c, discard, &mut out) {
            Ok(result) => Some(result),
            Err(mut cmd) => return execute(&mut cmd),
        },
        #[cfg(target_os = "macos")]
        ("sed" | "cut" | "awk" | "sort" | "uniq" | "wc" | "comm", Some(a)) if fast && !c => {
            let done =
                files::run(tool, a, c, &mut out).or_else(|| records::batch_text(tool, a, &mut out));
            if tool == "sed" {
                sed::or_ranges(done, a, c, &mut out)
            } else {
                done
            }
        }
        #[cfg(target_os = "macos")]
        ("sed", Some(a)) if fast => {
            sed::or_ranges(files::run(tool, a, c, &mut out), a, true, &mut out)
        }
        ("batch", Some(a)) if fast => return batch(a, c, &mut out),
        ("pipe", Some(a)) if writable => records::pipeline(a, c, &mut out),
        #[cfg(target_os = "macos")]
        ("rg", Some(a)) if fast => files::run(tool, a, c, &mut out)
            .or_else(|| folders::run(a, folders::quiet(0), None, &mut out)),
        (_, Some(a)) if fast => files::run(tool, a, c, &mut out),
        _ => None,
    };
    match result {
        Some(r) => finish(tool, r, &mut out),
        None if tool == "batch" => {
            eprintln!(
                "jutils: batch requires UTF-8 arguments, non-terminal output and COMMAND_MODE unset or unix2003"
            );
            ExitCode::from(2)
        }
        None if tool == "pipe" => {
            eprintln!("jutils: unsupported pipeline (see jutils --help)");
            ExitCode::from(2)
        }
        None => native(),
    }
}

fn finish(tool: &str, result: io::Result<u8>, out: &mut impl Write) -> ExitCode {
    match result.and_then(|status| out.flush().map(|_| status)) {
        Ok(n) => ExitCode::from(n),
        Err(e) if tool == "rg" && e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{tool}: {e}");
            ExitCode::from(if matches!(tool, "grep" | "rg") { 2 } else { 1 })
        }
    }
}

#[cfg(target_os = "macos")]
fn descriptor_grep(opts: &[&str]) -> bool {
    if env::var_os("GREP_OPTIONS").is_some() {
        return false;
    }
    let anchored = |s: &str| {
        let s = s.strip_prefix('^').unwrap_or(s);
        let s = s.strip_suffix('$').unwrap_or(s);
        !s.is_empty() && records::literal(s)
    };
    match opts {
        ["-c", "^" | "$"] | ["-c" | "-cv" | "-vc", "^$" | "." | "^."] => true,
        ["-E" | "-nE" | "-En", expr] if !expr.starts_with('-') => {
            expr.len() <= 8192 && expr.split('|').count() <= 128 && expr.split('|').all(anchored)
        }
        ["-F", "-e", ..] => {
            let (pairs, rest) = opts[1..].as_chunks::<2>();
            rest.is_empty()
                && pairs.len() <= 128
                && pairs
                    .iter()
                    .all(|[flag, s]| *flag == "-e" && !s.is_empty() && !s.contains('\n'))
                && pairs.iter().map(|pair| pair[1].len()).sum::<usize>() <= 8192
        }
        [flags @ .., needle] if !needle.starts_with('-') => {
            records::grep_flag(flags).is_some_and(|flag| {
                flag.contains('F')
                    || records::literal(needle)
                    || (!flag.contains(['i', 'v']) && anchored(needle))
            })
        }
        _ => false,
    }
}

// Only inherited descriptors can delegate a batch stage. Never forward arbitrary
// scripts or options (e.g. sed w, sort -o or a second filename for uniq).
#[cfg(target_os = "macos")]
fn descriptor_stage(tool: &str, args: &[&str]) -> files::Outcome {
    use std::os::unix::fs::FileTypeExt;
    use std::os::unix::process::ExitStatusExt;
    let (&path, opts) = args.split_last()?;
    let mut paths = std::slice::from_ref(&path);
    match (tool, opts) {
        ("cat", [] | ["-n"])
        | ("wc", [] | ["-c" | "-lc" | "-cl" | "-w"])
        | ("sort", [] | ["-r" | "-u"])
        | ("uniq", [] | ["-c"])
        | ("nl", [] | ["-ba"] | ["-b", "a"])
        | ("rev" | "head" | "tail", [])
        | ("sed", ["-n", "$p" | "$="]) => (),
        ("wc", ["-l", ..]) => paths = &args[1..],
        ("grep", _) if descriptor_grep(opts) => {}
        ("awk", ["END {print NR}" | "END { print NR }" | "END{print NR}"])
            if !path.contains('=') => {}
        ("sed", ["-n", scripts @ ..]) if !scripts.is_empty() => {
            let mut budget = 128usize;
            let mut rest = scripts;
            while !rest.is_empty() {
                if scripts.len() > 1 {
                    rest = rest.strip_prefix(&["-e"])?;
                }
                let (script, tail) = rest.split_first()?;
                for range in script.split(';') {
                    budget = budget.checked_sub(1)?;
                    files::sed_range(range)?;
                }
                rest = tail;
            }
        }
        ("sed", [script]) => {
            records::substitution(script)?;
        }
        ("head" | "tail", [short]) => {
            files::number(short.strip_prefix('-')?)?;
        }
        ("head" | "tail", ["-c" | "-n", count]) => {
            files::number(count)?;
        }
        ("cut", flags) => {
            records::cut_input(flags, io::empty(), &mut io::sink())?.ok()?;
        }
        _ => return None,
    }
    let mut descriptor = false;
    for name in paths {
        if name.starts_with(['-', '+']) {
            return None;
        }
        let meta = std::fs::metadata(name).ok()?;
        let devfs = files::on_devfs(&meta)?;
        if !(meta.is_file() || devfs && meta.file_type().is_fifo()) {
            return None;
        }
        descriptor |= devfs;
    }
    if !descriptor {
        return None;
    }
    let dir = if tool == "cat" { "/bin" } else { "/usr/bin" };
    let program = format!("{dir}/{tool}");
    Some(Command::new(program).args(args).status().map(|status| {
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8
    }))
}

/// The fast search of a tree. None leaves the stage to macOS grep.
#[cfg(target_os = "macos")]
fn recursive_stage(tool: &str, args: &[&str], c: bool, out: &mut impl Write) -> files::Outcome {
    use std::os::fd::AsFd;
    if tool != "grep"
        || !tree::recursive(args)
        || !files::standard_mode()
        || recursive::sigpipe_blocked()
        || (!c && !records::verified_utf8_locale())
    {
        return None;
    }
    let dst = stdout_metadata().ok()?;
    if dst.is_file() || (!c && is_dev_null(&dst)) {
        // The check for free space counts only what this search writes.
        if let Err(e) = out.flush() {
            return Some(Err(e));
        }
        return recursive::redirected(args, !c, io::stdout().as_fd(), out);
    }
    recursive::run(args, out, None, !c)
}

// Each stage opens its inputs afresh. Never pass a batch operand to a shell.
fn batch(args: &[&str], c: bool, out: &mut impl Write) -> ExitCode {
    let mut first = None;
    for (i, stage) in args.split(|s| *s == ":::").enumerate() {
        let Some((tool, argv)) = stage.split_first() else {
            eprintln!("jutils: empty batch stage {}", i + 1);
            return ExitCode::from(2);
        };
        #[cfg(target_os = "macos")]
        let filtered = *tool != "pipe" && stages::has_filter(stage);
        #[cfg(not(target_os = "macos"))]
        let filtered = false;
        let result = if *tool == "pipe" {
            records::pipeline(argv, c, out)
        } else if filtered {
            None
        } else {
            files::run(tool, argv, c, out)
        };
        #[cfg(target_os = "macos")]
        let result = if filtered {
            stages::run(stage, c, out)
        } else {
            result
                .or_else(|| records::batch_text(tool, argv, out))
                .or_else(|| descriptor_stage(tool, argv))
                .or_else(|| recursive_stage(tool, argv, c, out))
                .or_else(|| {
                    (*tool == "grep" && (c || records::verified_utf8_locale()))
                        .then(|| named::run(std::path::Path::new(""), argv, !c, out))
                        .flatten()
                })
                .or_else(|| match *tool {
                    "rg" => folders::run(argv, true, None, out),
                    "sed" => sed::or_ranges(None, argv, c, out),
                    _ => None,
                })
                .or_else(|| native_read::run(tool, argv, out))
                .or_else(|| match *tool {
                    "git" | "rg" => stages::run(stage, c, out),
                    _ => None,
                })
        };
        let Some(status) = result else {
            eprintln!(
                "jutils: batch stage {} ({tool}) unavailable, run this command separately",
                i + 1
            );
            first.get_or_insert(ExitCode::from(2));
            continue;
        };
        let code = finish(tool, status, out);
        if code != ExitCode::SUCCESS {
            // The output itself is broken, more stages cannot help.
            if out.flush().is_err() {
                return code;
            }
            // A single stage keeps the exact stderr of its tool.
            if args.contains(&":::") {
                eprintln!("jutils: batch stage {} ({tool}) returned non-zero", i + 1);
            }
            first.get_or_insert(code);
        }
    }
    first.unwrap_or(ExitCode::SUCCESS)
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_grep_orders_slices_and_matches_bsd_binary_rules() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    use std::{fs, os::unix::fs::symlink};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let sub = root.join("sub");
    fs::create_dir(&sub).unwrap();
    // Cross the reader threshold and put matches on both sides of directory boundaries.
    for i in 0..65 {
        fs::write(sub.join(format!("{i}.ts")), b"miss\nhit\xff\nhit").unwrap();
    }
    fs::write(root.join("binary"), b"hit\0").unwrap();
    let mut late = vec![b'x'; 32768];
    late.extend_from_slice(b"\0hit\r\n");
    fs::write(root.join("late.ts"), late).unwrap();
    symlink("sub", root.join("alias")).unwrap();
    let file = root.join("late.ts");
    for (target, mut args) in [
        (&file, vec!["-rnF", "hit"]),
        (&root, vec!["-rnF", "hit"]),
        (&root, vec!["-rn", "--include=*.ts", "hit"]),
        (&root, vec!["-rlF", "hit"]),
        (&root, vec!["-r", "absent"]),
    ] {
        args.push(target.to_str().unwrap());
        let expected = Command::new("/usr/bin/grep")
            .args(&args)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let mut out = Vec::new();
        let status = grep_or_native(&args, true, false, &mut out)
            .unwrap()
            .unwrap();
        assert_eq!(Some(i32::from(status)), expected.status.code());
        assert!(expected.stderr.is_empty());
        assert_eq!(out, expected.stdout);
    }
}

#[cfg(all(test, target_os = "macos"))]
static RECURSIVE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(target_os = "macos")]
#[test]
fn recursive_prefix_skips_midline_hits_without_losing_line_numbers() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("a");
    std::fs::write(&file, "πhit\nhit1\nno hit\n^hit\nhit2").unwrap();
    for utf8 in [false, true] {
        let mut out = Vec::new();
        let args = ["-rn", "^hit", root.to_str().unwrap()];
        let result = recursive::run(&args, &mut out, None, utf8)
            .unwrap()
            .unwrap();
        assert_eq!(result, 0);
        let path = file.display();
        assert_eq!(out, format!("{path}:2:hit1\n{path}:5:hit2\n").as_bytes());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_contention_leaves_one_reader_without_waiting() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    for i in 0..200 {
        std::fs::write(dir.path().join(i.to_string()), "hit\n").unwrap();
    }
    let args = ["-rnF", "hit", dir.path().to_str().unwrap()];
    let search = || {
        let mut out = Vec::new();
        let code = grep_or_native(&args, true, false, &mut out)
            .unwrap()
            .unwrap();
        (code, out)
    };
    let lock = std::fs::File::open(env::current_exe().unwrap()).unwrap();
    lock.lock().unwrap();
    let busy = search();
    // Closing is not enough while another test forks with a copy of the descriptor.
    lock.unlock().unwrap();
    assert_eq!(busy.1.len(), search().1.len());
    assert_eq!(busy, search());
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_patterns_and_filters_run_here_like_bsd_grep() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // Over the size up to which a file is checked as a whole.
    let large = "line \u{e9} with enough words for few lines in a big file\n".repeat(42_000);
    let hit = format!("{large}foo at the end\n");
    for (name, data) in [
        (
            "src/main.ts",
            b"import \"./main.css\"\nfoo(1)\n\nend".as_slice(),
        ),
        ("src/a.test.ts", b"Foo bar\nfoo_bar\n  foo\n"),
        ("src/node_modules/x.ts", b"foo(2)\nmain.css\n"),
        ("lib/b.py", b"def foo():\n\tx = 9$\nmainXcss\n"),
        ("lib/image", b"\0foo end\n"),
        ("lib/latin", b"caf\xe9 foo\nfoo caf\xe9\n\xe9\n"),
        (
            "lib/word",
            "caf\u{e9}\n\u{e9}foo\nfo\u{e9}o\n\u{20ac}\nfoo \u{212a}\n".as_bytes(),
        ),
        ("lib/large", large.as_bytes()),
        ("lib/hit", hit.as_bytes()),
        ("one.md", b"foo\nbar|foo\n"),
        // A NUL behind the first 32 KiB does not make a file binary.
        (
            "lib/late",
            &[&b"a b\n".repeat(9000)[..], b"foo\0foo\n"].concat(),
        ),
    ] {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    // Compiled files, such as those of Python, must not start a program each.
    let dir2 = tempfile::tempdir().unwrap();
    let caches = dir2.path().canonicalize().unwrap();
    let (cache, linked) = (caches.join("real/pyc"), caches.join("link/pyc"));
    std::fs::create_dir_all(&cache).unwrap();
    std::os::unix::fs::symlink("real", caches.join("link")).unwrap();
    for i in 0..60_usize {
        let part = |n: usize| [&b"foo"[..], b" ", b"\xe9", b"\n", b"_", b"\xc3\xa9", b"FOO"][n % 7];
        let mut data = vec![0, b'\n'];
        data.extend((0..6).flat_map(|n| part(i * 31 / (n + 1) + n)));
        if i == 7 {
            data.extend(large.as_bytes());
            data.extend(b"\xe9foo\xe9\n");
        }
        std::fs::write(cache.join(format!("{i}.pyc")), data).unwrap();
    }
    let root = root.to_str().unwrap();
    let (src, lib, one) = (
        format!("{root}/src"),
        format!("{root}/lib"),
        format!("{root}/one.md"),
    );
    for (line, utf8) in [
        "-rnE main\\.css|base\\.css SRC LIB",
        "-rnE main.css --include=*.ts --include=*.py ROOT",
        "-rnE foo\\( SRC --exclude-dir=node_modules",
        "-rn foo\\|9\\$ ROOT",
        "-rnE \\bfoo\\b ROOT",
        "-rlE ^(import|def)[[:space:]] ROOT",
        "-rhE end$|^$ ROOT",
        "-rniF foo SRC LIB ONE",
        "-rnx foo ROOT",
        "-rInE foo ROOT",
        "-n foo -r --exclude=*.test.ts SRC ONE",
        "-rl foo --exclude=a.* --include=*.ts SRC",
        "-rnF -e foo( -e bar| ROOT",
        "-RnE zzz+ ROOT",
        "-rnE foo ONE --include=*.md",
        "-rn foo ROOT",
        "-rn import SRC LIB",
        "-rnE f.o|caf.$ ROOT",
        "-rnE ^.$ SRC ONE",
        "-rnE ^[^o]+$ SRC",
        "-rn foo[[:alpha:]] ROOT",
        "-rni foo ROOT",
        "-rn foo CACHE",
        "-rnE \\bfoo\\b CACHE",
        "-rnE ^.foo[^a]*$ CACHE",
        "-rlni FOO.$ CACHE",
        "-rnI foo CACHE",
        "-rn foo LINKED",
        "-rnF foo LINKED/3.pyc LINKED CACHE",
        "-rnE fo+|bar LINKED/",
        "-rn -A2 foo ROOT",
        "-rnE -B1 -A1 end|import ROOT",
        "-rC2 foo\\|bar SRC LIB ONE",
        "-rhn -C 1 foo ROOT",
        "-rA0 foo ROOT",
        "-rlA3 foo ROOT",
        "-rn -A1 foo CACHE",
        "-rnI -C1 -B0 foo ROOT CACHE",
        "-rniE -A3 -A1 foo ROOT",
        "-rn -A1 zzz ROOT",
        "-rn -B2 foo ONE LIB/large LIB/hit SRC",
    ]
    .iter()
    .flat_map(|line| [(line, false), (line, true)])
    {
        let words = line
            .replace("SRC", &src)
            .replace("LIB", &lib)
            .replace("ONE", &one)
            .replace("CACHE", cache.to_str().unwrap())
            .replace("LINKED", linked.to_str().unwrap())
            .replace("ROOT", root);
        let args: Vec<_> = words.split(' ').collect();
        let want = Command::new("/usr/bin/grep")
            .args(&args)
            .env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" })
            .output()
            .unwrap();
        let mut out = Vec::new();
        let code = recursive::run(&args, &mut out, None, utf8)
            .unwrap_or_else(|| panic!("{line} {utf8} went to native grep"))
            .unwrap();
        assert_eq!(
            (Some(i32::from(code)), String::from_utf8_lossy(&out)),
            (want.status.code(), String::from_utf8_lossy(&want.stdout)),
            "{line} {utf8}"
        );
        assert!(want.stderr.is_empty(), "{line}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_output_precedes_the_end_of_the_read_window() {
    struct Observe {
        last: std::path::PathBuf,
        bytes: Vec<u8>,
    }
    impl Write for Observe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.bytes.is_empty() {
                std::fs::write(&self.last, b"hit late\n")?;
            }
            self.bytes.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for i in 0..130 {
        std::fs::File::create(root.join(i.to_string())).unwrap();
    }
    let mut entries = std::fs::read_dir(&root).unwrap();
    let first = entries.next().unwrap().unwrap().path();
    let last = entries.last().unwrap().unwrap().path();
    std::fs::write(&first, b"hit first\n").unwrap();
    let mut out = Observe {
        last,
        bytes: Vec::new(),
    };
    let args = ["-rnF", "hit", root.to_str().unwrap()];
    assert_eq!(
        grep_or_native(&args, true, false, &mut out)
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(
        out.bytes,
        format!(
            "{}:1:hit first\n{}:1:hit late\n",
            first.display(),
            out.last.display()
        )
        .as_bytes()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_redirect_checks_the_open_file_before_emitting_a_prefix() {
    use std::{fs, os::fd::AsFd};
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    let first = tree.join("first");
    fs::write(&first, b"hit\n").unwrap();
    let dst = root.join("out");
    let file = fs::File::create(&dst).unwrap();
    let args = ["-rnF", "hit", tree.to_str().unwrap()];
    let mut bytes = Vec::new();
    let run = |out: &mut Vec<u8>| recursive::redirected(&args, false, file.as_fd(), out);
    assert_eq!(run(&mut bytes).unwrap().unwrap(), 0);
    assert_eq!(bytes, format!("{}:1:hit\n", first.display()).as_bytes());
    bytes.clear();
    let null = fs::File::options().write(true).open("/dev/null").unwrap();
    let status = recursive::redirected(&args, true, null.as_fd(), &mut bytes);
    assert_eq!(status.unwrap().unwrap(), 0);
    assert!(bytes.is_empty());
    fs::hard_link(&dst, tree.join("alias")).unwrap();
    assert!(run(&mut bytes).is_none());
    assert!(bytes.is_empty());
    fs::remove_file(tree.join("alias")).unwrap();
    fs::rename(&dst, tree.join("destination")).unwrap();
    assert!(run(&mut bytes).is_none());
    assert!(bytes.is_empty());
}
#[cfg(target_os = "macos")]
#[test]
fn recursive_search_keeps_large_results_and_binary_neighbors_fast() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // One file with far more than BUFSIZ of hits, and more paths than the read window.
    for i in 0..200 {
        std::fs::write(root.join(format!("f{i}")), "hit é\n").unwrap();
    }
    std::fs::write(root.join("a"), "hit é\n".repeat(400)).unwrap();
    std::fs::write(root.join("absent"), b"\0\xff").unwrap();
    std::fs::write(root.join("binary"), b"hit\0\n").unwrap();
    std::fs::write(root.join("large"), "x\n".repeat(2 << 20)).unwrap();
    let args = ["-rnF", "hit", root.to_str().unwrap()];
    let want = std::process::Command::new("/usr/bin/grep")
        .args(args)
        .env("LC_ALL", "en_US.UTF-8")
        .output()
        .unwrap();
    for c in [true, false] {
        let mut out = Vec::new();
        assert_eq!(
            grep_or_native(&args, c, false, &mut out).unwrap().unwrap(),
            0
        );
        assert!(out == want.stdout, "C locale: {c}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_fixed_text_validates_before_reporting_a_hit() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("text");
    let file = path.to_str().unwrap();
    let mut out = Vec::new();
    std::fs::write(&path, "文\nhit café").unwrap();
    let args = ["-rnF", "hit", file];
    assert_eq!(
        grep_or_native(&args, false, false, &mut out)
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(out, format!("{file}:2:hit café\n").as_bytes());
    for tail in [b'\0', 0xff] {
        std::fs::write(&path, [b'h', b'i', b't', b'\n', tail]).unwrap();
        out.clear();
        let want = std::process::Command::new("/usr/bin/grep")
            .args(args)
            .output()
            .unwrap();
        let code = grep_or_native(&args, false, false, &mut out)
            .unwrap()
            .unwrap();
        assert_eq!(
            (Some(i32::from(code)), &out),
            (want.status.code(), &want.stdout)
        );
    }
}
