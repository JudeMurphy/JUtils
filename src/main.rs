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
#[cfg(target_os = "macos")]
mod crowd;
mod diff;
mod files;
#[cfg(target_os = "macos")]
mod filters;
#[cfg(target_os = "macos")]
mod folders;
mod git_config;
#[cfg(target_os = "macos")]
mod held;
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
#[cfg(target_os = "macos")]
mod stamp;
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
        let mut selected = None;
        let answer = if apple {
            None
        } else if history::grep::form(&args).is_some() {
            history::grep::read(&args)
        } else if history::difference::form(&args).is_some() {
            history::difference::read(&args, &mut selected)
        } else {
            history::status::read(&args, &mut selected).map(|answer| (0, answer))
        };
        let (code, answer) = match (answer, selected) {
            (Some(answer), _) => answer,
            (None, Some(program)) => return Some(exec(OsStr::new(program), raw)),
            (None, None) => (0, history::answer(&args, apple)?),
        };
        // A closed pipe ends the program as it ends Git, which lifts a block of the signal too.
        // SAFETY: no other thread runs here.
        unsafe {
            let pipe = 1 << (libc::SIGPIPE - 1);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &pipe, std::ptr::null_mut());
            libc::signal(libc::SIGPIPE, libc::SIG_DFL)
        };
        let mut out = io::stdout();
        return Some(match out.write_all(&answer).and_then(|()| out.flush()) {
            Ok(()) => ExitCode::from(code),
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
    if stdio::sigpipe_ignored() {
        let ignore = || {
            // SAFETY: this process has no handler for the signal.
            unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
            Ok(())
        };
        // SAFETY: signal may be called there. Rust sets the default before it.
        unsafe { command.pre_exec(ignore) };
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
    use crate::crowd::{Files, List, Part, SMALL, Turns, stream};
    use crate::named::{Output, choose};
    use crate::tree::{Matcher, Request};
    use memchr::{memchr, memchr_iter, memrchr};
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Seek, Write};
    use std::ops::ControlFlow;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    const FILE_LIMIT: usize = 2 << 20;
    /// A file up to this size is read as a whole when its lines ask for that.
    const WHOLE: usize = 64 << 20;
    // Results held back while a later path can still send the search to BSD grep.
    const STAGED: usize = 16 << 20;

    /// A path to search. For one with `false` only macOS grep knows the answer.
    type Entry = (PathBuf, bool);

    struct Search<'a> {
        request: &'a Request<'a>,
        utf8: bool,
        list: bool,
        destination: Option<&'a fs::Metadata>,
        /// Folders reached through a link, such as `/tmp`, and where they are. In a batch that
        /// keeps files all of them.
        moved: Vec<(&'a str, PathBuf)>,
        turns: &'a Turns,
        held: Option<std::sync::Arc<crate::held::Held>>,
    }

    /// A hard pattern in one file kept all others out for half a second.
    #[test]
    fn others_open_files_while_a_large_one_is_searched() {
        use crate::crowd::tests::{free, places};
        let (dir, places) = places();
        let path = fs::canonicalize(dir.path()).unwrap().join("large");
        let row = "\u{e9}\u{e9} some words 12345 and more words\n";
        fs::write(&path, row.repeat(150_000)).unwrap();
        let args = ["-rnE", r"\w+ [0-9]+x", "large"];
        let turns = Turns::at(places);
        turns.enter();
        while free(places) {
            assert!(turns.take().is_none());
        }
        let search = Search {
            request: &Request::new(&args, true).unwrap(),
            utf8: true,
            list: false,
            destination: None,
            moved: Vec::new(),
            turns: &turns,
            held: None,
        };
        std::thread::scope(|scope| {
            let work = scope.spawn(|| search.file(&path, &mut Vec::new(), FILE_LIMIT));
            let mut seen = false;
            while !work.is_finished() {
                seen |= free(places);
            }
            assert_eq!(work.join().unwrap(), Some(Vec::new()));
            assert!(seen);
        });
    }

    #[test]
    fn walk_declines_a_directory_replaced_by_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("child");
        fs::create_dir(&path).unwrap();
        let args = ["-rnF", "needle", "root"];
        let request = Request::new(&args, false).unwrap();
        let folder = (path, 1);
        assert!(list(&folder, &request, true).is_some());
        fs::rename(&folder.0, dir.path().join("other")).unwrap();
        std::os::unix::fs::symlink("other", &folder.0).unwrap();
        assert!(list(&folder, &request, true).is_none());
    }

    /// The search must not find its own output, whatever way leads there.
    #[test]
    fn an_output_file_is_known_with_every_folder_above_it() {
        use std::os::fd::AsFd;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("in/deep")).unwrap();
        fs::create_dir(root.join("other")).unwrap();
        let path = root.join("in/deep/out");
        let file = fs::File::create(&path).unwrap();
        let above = || above(file.as_fd(), &file.metadata().unwrap());
        let known = above().unwrap();
        let has = |path: &Path| {
            fs::metadata(path).is_ok_and(|meta| known.contains(&(meta.dev(), meta.ino())))
        };
        let folders = path.ancestors().filter(|path| !has(path)).count();
        assert_eq!((folders, has(&root.join("other"))), (0, false));
        let data = Path::new("/System/Volumes/Data");
        if let Ok(path) = data.join(path.strip_prefix("/").unwrap()).metadata()
            && path.ino() == file.metadata().unwrap().ino()
        {
            assert!(has(data) && has(Path::new("/System/Volumes")));
        }
        fs::hard_link(&path, root.join("other/name")).unwrap();
        assert!(above().is_none(), "a second name");
    }

    #[test]
    fn every_kind_of_file_is_answered_here_like_macos_grep() {
        // Files up to this size are read at once, longer ones here in several blocks.
        const LIMIT: usize = SMALL;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let x = |count| "x".repeat(count);
        let (long, half) = (x(2 * LIMIT + 9), x(LIMIT * 3 / 4));
        let all: [(&str, Vec<u8>); 16] = [
            ("nothing", long.clone().into()),
            ("zeros", [&[0; 2 * LIMIT][..], b"\nneedle\n"].concat()),
            (
                "in zeros",
                [&[0; 2 * LIMIT][..], b"needle", &[0; 9]].concat(),
            ),
            ("binary", "\0\u{e9}needle\n".into()),
            ("start", format!("needle{long}\nneedle").into()),
            ("middle", format!("a\n{half}needle{half}\nneedle\n").into()),
            ("two blocks", format!("{}needle{long}", x(LIMIT - 5)).into()),
            ("end", format!("{long}needle").into()),
            ("after", format!("a\n{long}\nneedle 1\n\nneedle").into()),
            ("many", "needle\n".repeat(LIMIT / 5).into()),
            (
                "characters",
                "caf\u{e9} needle\n\u{2019}needle\u{2019}\nneedl\u{e9}\n\u{212a}needle\n".into(),
            ),
            (
                "long characters",
                format!("{} needle\nneedle \u{e9}\n", "\u{e9}".repeat(LIMIT)).into(),
            ),
            (
                "broken later",
                [long.as_bytes(), b"\n\xff\nneedle\n"].concat(),
            ),
            (
                "broken before",
                [b"\xff", long.as_bytes(), b"needle\n"].concat(),
            ),
            (
                "broken",
                b"needle\n\xff needle \xc3\nneedl\xe9\n\xc3needle\n".to_vec(),
            ),
            (
                "late NUL",
                ["y\n".repeat(LIMIT).as_bytes(), b"\0needle\nneedle\n"].concat(),
            ),
        ];
        let paths = all.map(|(name, text)| {
            fs::write(root.join(name), text).unwrap();
            root.join(name)
        });
        let paths = paths.each_ref().map(|path| path.to_str().unwrap());
        let check = &|form: &str, utf8: bool| {
            let options: Vec<_> = form.split(' ').collect();
            // Between the lines of two files stands a separator that belongs to neither.
            let together = if form.contains("C1") { 1 } else { paths.len() };
            for paths in paths.chunks(together) {
                let args = [&options[..], paths].concat();
                let request = Request::new(&args, utf8).unwrap();
                let search = Search {
                    request: &request,
                    utf8,
                    list: request.list,
                    destination: None,
                    moved: Vec::new(),
                    turns: &Turns::new(),
                    held: None,
                };
                let mut got = Vec::new();
                for path in paths {
                    let path = Path::new(path);
                    let found = search.file(path, &mut Vec::new(), LIMIT);
                    got.extend(found.unwrap_or_else(|| panic!("{form} {utf8} {path:?}")));
                    if form == "-rn needle" || form == "-rl needle" && !utf8 {
                        // Only a match in a line longer than a block, or more to print than a
                        // block, needs all of a file at once.
                        let mut long = false;
                        search.blocks(path, &mut Vec::new(), LIMIT, &mut long);
                        let name = path.file_name().unwrap().to_str().unwrap();
                        let needs =
                            "start,middle,two blocks,end,many,long characters,broken before";
                        let needs = !request.list && needs.split(',').any(|n| n == name);
                        assert_eq!(long, needs, "{form} {utf8} {name}");
                    }
                }
                let want = std::process::Command::new("/usr/bin/grep")
                    .args(&args)
                    .env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" })
                    .output()
                    .unwrap();
                let rows = |text: &[u8]| -> Vec<_> {
                    let rows = text.split(|&b| b == b'\n');
                    rows.map(|row| (row.len(), row[..row.len().min(200)].to_vec()))
                        .map(|(len, row)| (len, String::from_utf8_lossy(&row).into_owned()))
                        .collect()
                };
                let (got, want) = (rows(&got), rows(&want.stdout));
                let other = got.iter().zip(&want).find(|(got, want)| got != want);
                assert!(got == want, "{form} {utf8} {other:?}");
            }
        };
        std::thread::scope(|scope| {
            for form in [
                "-rn needle",
                "-rl needle",
                "-rn ^needle",
                "-rl ^needle",
                "-rhnI needle",
                "-rn -i NEEDLE",
                "-rnE \\bneedle\\b",
                "-rnE xneedle|needle$",
                "-rnE [m-n]e+d",
                "-rnx -e needle -e nadel",
                "-rnC1 needle",
            ] {
                scope.spawn(move || check(form, false));
                scope.spawn(move || check(form, true));
            }
        });
    }

    /// A search that printed something started one program for each file it could not judge.
    #[test]
    fn many_files_go_to_macos_grep_in_groups() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [0; 300].map(|_| tempfile::NamedTempFile::new_in(&dir).unwrap());
        let request = Request::new(&["-rn", "needle", "."], false).unwrap();
        let mut answer = Answer::new(&request);
        answer.status = 0;
        for (i, path) in paths.iter().enumerate() {
            let entry = (path.path().to_owned(), true);
            // A file with an answer waits for the ones before it.
            let found = (i % 2 == 1 && !answer.files.is_empty()).then(|| b"known".to_vec());
            let mut out = Vec::new();
            let code = answer.add(entry, found, &mut out);
            assert_eq!((code.unwrap().unwrap(), answer.rest.len() + out.len()), (0, 0));
        }
        answer.ask(true, &mut Vec::new()).unwrap();
        assert!(answer.files.is_empty() && answer.calls < 75, "{}", answer.calls);
    }

    /// `head -20` waited for eight blocks, so the search opened many files too many.
    #[test]
    fn the_first_blocks_are_written_when_they_are_full() {
        let request = Request::new(&["-rn", "needle", "."], false).unwrap();
        let mut answer = Answer::new(&request);
        answer.block = 1 << 10;
        let mut out = Vec::new();
        let sizes = [1000, 100, 1000, 3000, WAITING, 5000, WAITING];
        let blocks = sizes.map(|bytes| {
            answer.print(&vec![b'x'; bytes], &mut out).unwrap();
            out.len() >> 10
        });
        assert_eq!((blocks, answer.rest.len()), ([0, 1, 2, 4, 132, 132, 265], 884));

        // When `head` has left, the next line ends the search, but none that comes too early.
        for (written, waiting) in [(0, 3), (1 << 10, 0)] {
            (answer.written, answer.left) = (written, || true);
            answer.rest = b"ab".to_vec();
            answer.print(b"c", &mut out).unwrap();
            assert_eq!(answer.rest.len(), waiting);
        }
        let (reader, writer) = std::io::pipe().unwrap();
        assert!(!reader_left(writer.as_raw_fd()));
        drop(reader);
        assert!(reader_left(writer.as_raw_fd()));
    }

    /// One folder in readdir order. BSD grep goes into each folder in it at once. With `apart`
    /// a socket or a pipe is a path for macOS grep.
    fn list(
        (root, depth): &(PathBuf, usize),
        only: &Request,
        apart: bool,
    ) -> Option<List<(PathBuf, usize), Entry>> {
        if *depth > 128 && !apart {
            return None;
        }
        use std::ffi::{CString, OsStr};
        use std::os::unix::ffi::OsStrExt;

        let dir = CString::new(root.as_os_str().as_bytes()).ok()?;
        let mut folder = crate::folders::Folder::open(&dir, libc::O_NOFOLLOW, Vec::new(), 0)?;
        let meta = folder.metadata()?;
        if crate::files::on_devfs(&meta)? && !apart {
            return None;
        }
        // Its names can be read, but nobody can look at what they stand for. So macOS grep has a
        // message for each of them, also for a link.
        let blind = apart
            && meta.mode() & 0o111 != 0o111
            && fs::symlink_metadata(root.join("."))
                .is_err_and(|e| e.raw_os_error() == Some(libc::EACCES));
        let mut list = List::default();
        while let Some((name, kind)) = folder.next()? {
            let name = name.to_bytes();
            let kind = if blind { libc::DT_UNKNOWN } else { kind };
            if matches!(name, b"." | b"..")
                || kind == libc::DT_LNK
                || crate::files::privacy::component(name)
            {
                continue;
            }
            let mut path = PathBuf::with_capacity(root.as_os_str().len() + 1 + name.len());
            path.push(root);
            path.push(OsStr::from_bytes(name));
            let bytes = path.as_os_str().as_encoded_bytes();
            let kind = if kind == libc::DT_UNKNOWN && apart {
                fs::symlink_metadata(&path).map_or(kind, |meta| (meta.mode() >> 12) as u8)
            } else {
                kind
            };
            match kind {
                libc::DT_LNK => {}
                libc::DT_DIR if only.wants_folder(bytes) => {
                    list.folders.push((list.files.len(), (path, depth + 1)));
                }
                libc::DT_REG if only.wants_file(bytes) => list.files.push((path, true)),
                libc::DT_DIR | libc::DT_REG => {}
                _ if apart => {
                    if only.wants_file(bytes) {
                        list.files.push((path, false));
                    }
                }
                _ => return None,
            }
        }
        Some(list)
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
        fn place(&self, path: &Path) -> PathBuf {
            for (root, place) in &self.moved {
                match path.strip_prefix(root) {
                    Ok(rest) if rest.as_os_str().is_empty() => return place.clone(),
                    Ok(rest) => return place.join(rest),
                    Err(_) => (),
                }
            }
            path.to_path_buf()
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

        fn file(&self, path: &Path, buf: &mut Vec<u8>, limit: usize) -> Option<Vec<u8>> {
            let mut long = false;
            let found = self.blocks(path, buf, limit, &mut long);
            if long {
                self.blocks(path, &mut Vec::new(), WHOLE, &mut long)
            } else {
                found
            }
        }

        /// Blocks of `limit` bytes are enough unless a match is in a longer line, lines around it
        /// can be in another block or there is more to print. Then this is `None` and `long`.
        fn blocks(
            &self,
            path: &Path,
            buf: &mut Vec<u8>,
            limit: usize,
            long: &mut bool,
        ) -> Option<Vec<u8>> {
            if buf.len() < SMALL {
                buf.resize(SMALL, 0);
            }
            let place = self.place(path);
            let held = self.held.as_deref();
            // Only the start of a longer one can be there.
            let known = held.and_then(|held| held.file(place.as_os_str().as_encoded_bytes()));
            let known = known.filter(|rows| rows.len() < SMALL);
            let (mut file, mut stamp) = (None, None);
            let small = if let Some(rows) = known {
                self.turns.unused();
                buf[..rows.len()].copy_from_slice(&rows);
                Some(rows.len())
            } else {
                let f = file.insert(open(&place)?);
                stamp = held.and_then(|_| crate::stamp::Stamp::open(f));
                // One read shows a file as it was at one moment. A longer one is checked at the end.
                f.read(&mut buf[..SMALL]).ok().filter(|&n| n < SMALL)
            };
            let mut meta = None;
            if let Some(f) = &file
                && (small.is_none() || self.destination.is_some())
            {
                let now = f.metadata().ok()?;
                if self
                    .destination
                    .is_some_and(|dst| dst.dev() == now.dev() && dst.ino() == now.ino())
                    || !now.is_file()
                {
                    return None;
                }
                meta = Some(now);
            }
            if let (Some(held), Some(n)) = (held, small) {
                let place = place.as_os_str().as_encoded_bytes();
                #[cfg(test)]
                crate::folders::meanwhile(Some(held), place);
                held.keep_file(place, stamp, &buf[..n]);
            }
            let n = small.or(meta.as_ref().map(|meta| meta.len() as usize))?;
            self.turns.note(n.min(FILE_LIMIT));
            let _away = (n > FILE_LIMIT).then(|| self.turns.away());
            if small.is_none() {
                file.as_mut()?.rewind().ok()?;
            }
            let unchanged = |file: &Option<fs::File>| {
                let both = file.as_ref().zip(meta.as_ref());
                small.is_some() || both.is_some_and(|(f, meta)| crate::diff::unchanged(f, meta))
            };
            let request = self.request;
            let mut matcher = &request.matcher;
            let context = request.before + request.after > 0 && !self.list;
            if context && n > limit {
                let lacks = self.lacks(file.as_mut()?, n, buf)?;
                *long = !lacks;
                return (lacks && unchanged(&file)).then(Vec::new);
            }
            let size = n.min(limit);
            if buf.len() < size {
                *buf = vec![0; size.next_power_of_two()];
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
                if small.is_none() {
                    (file.as_mut()?.read_exact(&mut data[carry..carry + take])).ok()?;
                }
                if remaining == n {
                    binary = memchr(0, &data[..size.min(BINARY)]).is_some();
                    if binary {
                        if request.text_only {
                            break 'blocks;
                        }
                        // macOS grep reads it byte by byte, whatever the locale.
                        matcher = request.bytes.as_ref().unwrap_or(matcher);
                    }
                }
                remaining -= take;
                let len = carry + take;
                // Most blocks of a larger file do not have the text at all.
                let absent = remaining > 0 && matcher.absent(&data[..len]);
                // To name a file its text is enough, wherever the line begins and ends.
                let text = matches!(matcher, Matcher::Text(_, false));
                let name = text && (binary || self.list && !self.utf8);
                // Keep an incomplete line for the next block. Of a line larger than a block
                // only the overlap stays, as long as it has no text of the pattern.
                let end = if remaining == 0 || name && !absent {
                    len
                } else {
                    memrchr(b'\n', &data[..len]).map_or(0, |i| i + 1)
                };
                if end == 0 {
                    let Some(longest) = matcher.longest().filter(|_| absent) else {
                        *long = true;
                        return None;
                    };
                    carry = longest - 1;
                    data.copy_within(len - carry..len, 0);
                    partial = true;
                    continue;
                }
                let mut rest = &data[..end];
                if std::mem::take(&mut partial) && !name {
                    let line = memchr(b'\n', rest).map_or(rest.len(), |i| i + 1);
                    if !matcher.absent(&rest[..line]) {
                        *long = true;
                        return None;
                    }
                    number += 1;
                    rest = &rest[line..];
                }
                let find = |rows: &[u8]| {
                    if absent {
                        None
                    } else if binary {
                        matcher.find(rows)
                    } else {
                        request.find(rows)
                    }
                };
                if context && !binary {
                    let chosen = choose(&find, rest, false, usize::MAX);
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
                    if out.len() > limit {
                        *long = true;
                        return None;
                    }
                    break 'blocks;
                }
                while let Some(hit) = find(rest) {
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
                    let end = memchr(b'\n', &rest[hit..]).map_or(rest.len(), |i| hit + i);
                    let needed = path.len() + end - start + 24;
                    if out.len() + needed > limit {
                        *long = true;
                        return None;
                    }
                    if out.capacity() > limit / 2 && out.len() + needed > out.capacity() {
                        out.reserve_exact(limit - out.len());
                    }
                    if request.names {
                        out.extend_from_slice(path);
                        out.push(b':');
                    }
                    if request.numbered {
                        number += 1 + memchr_iter(b'\n', &rest[..start]).count();
                        write!(out, "{number}:").ok()?;
                    }
                    out.extend_from_slice(&rest[start..end]);
                    out.push(b'\n');
                    rest = rest.get(end + 1..).unwrap_or_default();
                }
                if remaining > 0 {
                    if request.numbered {
                        number += memchr_iter(b'\n', rest).count();
                    }
                    carry = len - end;
                    data.copy_within(end..len, 0);
                }
            }
            (unchanged(&file) && !request.failed()).then_some(out)
        }
    }

    pub(super) fn redirected(
        args: &[&str],
        utf8: bool,
        fd: std::os::fd::BorrowedFd<'_>,
        out: &mut impl Write,
    ) -> crate::files::Outcome {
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
        run(args, out, Some((&dst, &room, above(fd, &dst))), utf8)
    }

    /// The output file and the folders above it. None when it can have another name.
    fn above(fd: std::os::fd::BorrowedFd<'_>, dst: &fs::Metadata) -> Option<Vec<(u64, u64)>> {
        use std::ffi::{CStr, OsStr};
        use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
        let mut found = Vec::new();
        if super::is_dev_null(dst) {
            return Some(found);
        }
        // `/Users` is `/System/Volumes/Data/Users` as well.
        for way in [libc::F_GETPATH, libc::F_GETPATH_NOFIRMLINK] {
            let mut path = [0u8; libc::PATH_MAX as usize];
            // SAFETY: the kernel writes at most PATH_MAX bytes.
            if unsafe { libc::fcntl(fd.as_raw_fd(), way, path.as_mut_ptr()) } < 0 {
                return None;
            }
            let path = CStr::from_bytes_until_nul(&path).ok()?.to_bytes();
            for place in Path::new(OsStr::from_bytes(path)).ancestors() {
                let meta = fs::symlink_metadata(place).ok()?;
                let own = (meta.dev(), meta.ino(), meta.nlink()) == (dst.dev(), dst.ino(), 1);
                if !own && !meta.is_dir() {
                    return None;
                }
                found.push((meta.dev(), meta.ino()));
            }
        }
        Some(found)
    }

    type Destination<'a> = (
        &'a fs::Metadata,
        &'a dyn Fn(u64) -> bool,
        Option<Vec<(u64, u64)>>,
    );

    // The search must not read what it writes, also not through another name.
    // Return the bytes that remain to be searched if no path is the output file.
    fn distinct(paths: &[Entry], dst: &fs::Metadata) -> Option<u64> {
        paths.iter().try_fold(0u64, |sum, (path, _)| {
            let meta = fs::symlink_metadata(path).ok()?;
            ((meta.dev(), meta.ino()) != (dst.dev(), dst.ino())).then(|| sum + meta.len())
        })
    }

    /// The answer of a search, path by path. What is not known here macOS grep answers in its
    /// place.
    struct Answer<'a> {
        request: &'a Request<'a>,
        status: u8,
        /// Files for the next call of macOS grep.
        files: Vec<PathBuf>,
        calls: usize,
        /// The last call.
        asked: Instant,
        /// Lines around a match have a separator before them, unless nothing of the kind is out.
        context: bool,
        lines: bool,
        /// Lines that macOS grep would not have written yet, the size of its blocks, and how much
        /// is written.
        rest: Vec<u8>,
        block: usize,
        written: usize,
        /// Whether nobody reads the output any more.
        left: fn() -> bool,
    }

    /// So many lines wait at most.
    const WAITING: usize = 128 << 10;

    /// macOS grep writes blocks as large as its output asks for, 16 KiB for a pipe, and the rest
    /// at its end. So a short answer has its usual code also when `head` has left. A screen gets
    /// each line at once.
    fn block() -> usize {
        super::stdout_metadata().map_or(1, |meta| match meta.file_type().is_char_device() {
            true => 1,
            false => (meta.blksize() as usize).clamp(1 << 10, WAITING),
        })
    }

    fn reader_left(output: std::os::fd::RawFd) -> bool {
        let mut output = libc::pollfd {
            fd: output,
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: poll gets one valid entry and does not wait.
        unsafe { libc::poll(&mut output, 1, 0) > 0 && output.revents & libc::POLLHUP != 0 }
    }

    impl<'a> Answer<'a> {
        fn new(request: &'a Request<'a>) -> Self {
            Self {
                request,
                status: 1,
                files: Vec::new(),
                calls: 0,
                asked: Instant::now(),
                context: request.before + request.after > 0 && !request.list,
                lines: false,
                rest: Vec::new(),
                block: block(),
                written: 0,
                left: || reader_left(1),
            }
        }

        /// Takes lines and writes whole blocks, at first one by one and later many together.
        fn print(&mut self, bytes: &[u8], out: &mut dyn Write) -> std::io::Result<()> {
            let all = self.rest.len() + bytes.len();
            let early = self.written < WAITING;
            // `head` often has enough with one block. Then the next line ends the search, with
            // the code that macOS grep gets for its next block.
            let left = early && self.written > 0 && !bytes.is_empty() && (self.left)();
            if all < if early { self.block } else { WAITING } && !left {
                self.rest.extend_from_slice(bytes);
                return Ok(());
            }
            let late = if left { 0 } else { all % self.block };
            let (now, later) = bytes.split_at(bytes.len().saturating_sub(late));
            out.write_all(&self.rest)?;
            out.write_all(now)?;
            self.written += all - late;
            self.rest.clear();
            self.rest.extend_from_slice(later);
            Ok(())
        }

        /// Shows what macOS grep has written by now.
        fn show(&mut self, out: &mut dyn Write) -> std::io::Result<()> {
            let whole = self.rest.len() / self.block * self.block;
            if whole > 0 {
                out.write_all(&self.rest[..whole])?;
                self.written += whole;
                self.rest.drain(..whole);
            }
            out.flush()
        }

        /// None leaves the whole search to macOS grep, only while nothing is printed.
        fn add(
            &mut self,
            (path, file): Entry,
            found: Option<Vec<u8>>,
            out: &mut dyn Write,
        ) -> crate::files::Outcome {
            let mut done = Ok(());
            match found {
                Some(bytes) if bytes.is_empty() => {}
                Some(bytes) if self.files.is_empty() => {
                    self.status &= 2;
                    done = self.join(&bytes, std::slice::from_ref(&path), out);
                }
                // Nothing can come between the files of one call.
                Some(_) => self.files.push(path),
                None => {
                    let kind = fs::symlink_metadata(&path).map(|meta| meta.file_type());
                    let is = |test: fn(&fs::FileType) -> bool| kind.as_ref().is_ok_and(test);
                    // macOS grep comes to a folder with a longer path in steps, so it knows it.
                    let long = |e: &std::io::Error| e.raw_os_error() == Some(libc::ENAMETOOLONG);
                    let unseen = kind.as_ref().is_err_and(|e| !long(e));
                    let (plain, folder) = (is(fs::FileType::is_file), is(fs::FileType::is_dir));
                    // A pipe gives its text only once, and can take for ever.
                    let slow = !(plain || folder || is(FileTypeExt::is_socket) || kind.is_err());
                    let opens = || fs::File::open(&path).is_ok();
                    let bytes = path.as_os_str().as_encoded_bytes();
                    if plain && opens() {
                        // For a large file macOS grep would run on after the end of this process.
                        let large = |meta: fs::Metadata| meta.len() > WHOLE as u64;
                        if self.status == 1 && fs::symlink_metadata(&path).is_ok_and(large) {
                            return None;
                        }
                        self.files.push(path);
                    } else if !file && is(fs::FileType::is_symlink)
                        || unseen && !self.request.wants_file(bytes)
                    {
                        // macOS grep follows no link. What it cannot look at counts as a file.
                    } else if self.status == 1 && (slow || folder && opens()) {
                        return None;
                    } else {
                        done = (self.ask(true, out).and_then(|()| self.show(out)))
                            .and_then(|()| self.other(&path, slow, out));
                    }
                }
            }
            let done = done.and_then(|()| self.ask(false, out));
            self.outcome(done)
        }

        /// After an error macOS grep does the whole search in place of this process, for example
        /// when no other one can start, but only while nothing is printed.
        fn outcome(&self, done: std::io::Result<()>) -> crate::files::Outcome {
            (done.is_ok() || self.status != 1).then(|| done.map(|()| self.status))
        }

        /// Lets macOS grep search the files that wait for it. Many calls for one file each cost
        /// more than the search, so after a while they wait for more unless `all` have to go.
        fn ask(&mut self, all: bool, out: &mut dyn Write) -> std::io::Result<()> {
            let enough = self.calls < 24 || self.files.len() >= 128;
            let late = || self.asked.elapsed() > Duration::from_millis(100);
            if self.files.is_empty() || !(all || enough || late()) {
                return Ok(());
            }
            self.show(out)?;
            self.calls += 1;
            let mut grep = std::process::Command::new("/usr/bin/grep");
            // -H reads a file that became a symlink like BSD's traversal does. -r would skip it.
            let files = std::mem::take(&mut self.files);
            let done = self.call(grep.args(&self.request.single).args(&files), &files, None, out);
            self.asked = Instant::now();
            done
        }

        /// A path that nobody can open, or whose text comes slowly.
        fn other(
            &mut self,
            path: &PathBuf,
            slow: bool,
            out: &mut dyn Write,
        ) -> std::io::Result<()> {
            match fs::File::open(path) {
                Ok(from) if slow => {
                    let mut grep = std::process::Command::new("/usr/bin/grep");
                    grep.arg("--label").arg(path).args(&self.request.single);
                    self.call(grep.arg("-"), std::slice::from_ref(path), Some(from), out)
                }
                Ok(_) => self.refused(path, None, out),
                Err(e) => self.refused(path, e.raw_os_error(), out),
            }
        }

        /// macOS grep gives the message for an error that is not known here.
        fn refused(
            &mut self,
            path: &PathBuf,
            error: Option<i32>,
            out: &mut dyn Write,
        ) -> std::io::Result<()> {
            let text = match error {
                Some(libc::ENOENT) => "No such file or directory",
                Some(libc::EACCES) => "Permission denied",
                Some(libc::EPERM) => "Operation not permitted",
                Some(libc::ENAMETOOLONG) => "File name too long",
                Some(libc::EOPNOTSUPP) => "Operation not supported on socket",
                _ => {
                    let mut grep = std::process::Command::new("/usr/bin/grep");
                    let paths = std::slice::from_ref(path);
                    return self.call(grep.args(&self.request.below).arg(path), paths, None, out);
                }
            };
            self.status = 2;
            if !self.request.silent {
                let path = path.as_os_str().as_encoded_bytes();
                let row = [b"grep: ", path, b": ", text.as_bytes(), b"\n"].concat();
                // macOS grep goes on as well when nobody takes it.
                let _ = std::io::stderr().write_all(&row);
            }
            Ok(())
        }

        /// macOS grep gets the `text` of a pipe from here, so it cannot wait for more after this
        /// process has ended.
        fn call(
            &mut self,
            grep: &mut std::process::Command,
            paths: &[PathBuf],
            text: Option<fs::File>,
            out: &mut dyn Write,
        ) -> std::io::Result<()> {
            use std::process::Stdio;
            if text.is_some() {
                grep.stdin(Stdio::piped());
            }
            // On a screen the lines of a slow text come one by one.
            if self.context || self.block > 1 {
                grep.stdout(Stdio::piped());
            }
            let mut child = grep.spawn()?;
            if let (Some(mut from), Some(mut to)) = (text, child.stdin.take()) {
                // With -l it ends before the text does.
                // SAFETY: the descriptor is open.
                unsafe { libc::fcntl(to.as_raw_fd(), libc::F_SETNOSIGPIPE, 1) };
                std::thread::Builder::new().spawn(move || std::io::copy(&mut from, &mut to))?;
            }
            if self.context {
                let done = child.wait_with_output()?;
                self.ended(done.status)?;
                return self.join(&done.stdout, paths, out);
            }
            let mut done = Ok(());
            if let Some(mut from) = child.stdout.take() {
                let mut piece = [0; 16 << 10];
                while done.is_ok() {
                    done = match from.read(&mut piece) {
                        Ok(0) => break,
                        Ok(n) => {
                            self.status &= 2;
                            let done = self.print(&piece[..n], out);
                            done.and_then(|()| self.show(out))
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(()),
                        Err(e) => Err(e),
                    };
                }
            }
            if done.is_err() {
                // Nobody reads any more, and a large file could take long.
                let _ = child.kill();
            }
            let status = child.wait()?;
            done.and_then(|()| self.ended(status))
        }

        /// Between the lines of two files stands a separator, but not around a binary file.
        fn join(
            &mut self,
            bytes: &[u8],
            paths: &[PathBuf],
            out: &mut dyn Write,
        ) -> std::io::Result<()> {
            if !self.context {
                return self.print(bytes, out);
            }
            // The bytes after a note about one of the files. A name can hold a line end, and
            // below a folder it is longer than the path here.
            let note = |bytes: &'_ [u8]| {
                const END: &[u8] = b" matches\n";
                let rest = bytes.strip_prefix(b"Binary file ")?;
                let mut rests = paths.iter().filter_map(|path| {
                    let rest = rest.strip_prefix(path.as_os_str().as_encoded_bytes())?;
                    let end = match paths.len() {
                        1 => memchr::memmem::find(rest, END)?,
                        _ => rest.starts_with(END).then_some(0)?,
                    };
                    Some(rest.len() - end - END.len())
                });
                rests.next()
            };
            let mut lines = bytes;
            while let Some(left) = note(lines) {
                lines = &lines[lines.len() - left..];
            }
            self.print(&bytes[..bytes.len() - lines.len()], out)?;
            if !lines.is_empty() && std::mem::replace(&mut self.lines, true) {
                self.print(SEPARATOR, out)?;
            }
            self.print(lines, out)
        }

        fn ended(&mut self, status: std::process::ExitStatus) -> std::io::Result<()> {
            match status.code() {
                Some(0) => self.status &= 2,
                Some(1) => {}
                None if status.signal() == Some(libc::SIGPIPE) => {
                    // SAFETY: restore grep's pipe termination in the forwarding process.
                    unsafe { libc::raise(libc::SIGPIPE) };
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                _ => self.status = 2,
            }
            Ok(())
        }
    }

    /// Lines and messages go to the same place, as with 2>&1, but not to a screen.
    fn merged() -> bool {
        use std::os::fd::AsFd;
        let errors = std::io::stderr().as_fd().try_clone_to_owned();
        let errors = errors.and_then(|fd| fs::File::from(fd).metadata());
        let place = |meta: fs::Metadata| (meta.dev(), meta.ino(), meta.file_type().is_char_device());
        match (super::stdout_metadata().map(place), errors.map(place)) {
            (Ok(out), Ok(errors)) => out == errors && !out.2,
            _ => false,
        }
    }

    pub(super) fn run(
        args: &[&str],
        out: &mut impl Write,
        destination: Option<Destination>,
        utf8: bool,
    ) -> crate::files::Outcome {
        let request = Request::new(args, utf8)?;
        // Four threads and another program need some descriptors.
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: the kernel writes one limit.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 || limit.rlim_cur < 64
        {
            return None;
        }
        let turns = Turns::new();
        let roots = request.roots.iter().map(|root| (*root, fs::symlink_metadata(root)));
        let roots: Vec<_> = roots.collect();
        // Between the lines of two files stands a separator, but not around a binary file.
        let context = request.before + request.after > 0 && !request.list;
        // Lines come out while there are still folders to list. What macOS grep has to answer
        // goes there alone. The search must know every path before it writes to a file that can
        // be one of them, or that can fill the disk. And without names it could not tell a note
        // about a binary file from a line.
        let early = (!context || request.names)
            && destination.as_ref().is_none_or(|(dst, room, above)| {
                let mut roots = roots.iter().filter_map(|(_, meta)| meta.as_ref().ok());
                let outside = |above: &Vec<_>| roots.all(|m| !above.contains(&(m.dev(), m.ino())));
                above.as_ref().is_some_and(outside) && (!dst.is_file() || room(1 << 30))
            });
        let destination = destination.map(|(dst, room, _)| (dst, room));
        let (mut rest, mut missing) = (Vec::new(), Vec::new());
        for (root, meta) in roots.into_iter().rev() {
            let path = PathBuf::from(root);
            if let Ok(meta) = &meta
                && crate::files::on_devfs(meta)?
            {
                return None;
            }
            match meta {
                Ok(meta) if meta.is_dir() => {
                    if request.wants_folder(root.as_bytes()) {
                        rest.push(Part::Folder((path, 0)));
                    }
                }
                Ok(meta) if meta.is_file() => {
                    // Recursive grep prints the path even for one explicit file.
                    if request.wants_file(root.as_bytes()) {
                        rest.push(Part::Files(vec![(path, true)]));
                    }
                }
                // macOS grep follows no link that is given here.
                Ok(meta) if early && meta.is_symlink() => {}
                Err(e) if early && merged() && request.wants_file(root.as_bytes()) => {
                    missing.push((path, e));
                }
                Err(_) if early => rest.push(Part::Files(vec![(path, false)])),
                // Nobody opens a pipe before macOS grep does, because its text comes only once.
                _ => return None,
            }
        }
        let mut files = Files::new();
        while !early && let Some(part) = rest.pop() {
            match part {
                Part::Files(all) => all.into_iter().for_each(|file| files.push(file)),
                Part::Folder(folder) => {
                    files.walk(folder, &turns, 100_000, |folder| list(&folder, &request, false))?
                }
                Part::Busy(_) => {}
            }
        }
        let paths = &files.all;
        // The whole UTF-8 file is validated before the first hit. On the
        // verified null device only the per-file status needs to be retained.
        let discard = utf8 && destination.is_some_and(|(dst, _)| super::is_dev_null(dst));
        let held = crate::held::held();
        let search = Search {
            request: &request,
            utf8,
            list: discard || request.list,
            destination: destination.map(|(dst, _)| dst),
            moved: request
                .roots
                .iter()
                .filter(|root| held.is_some() || open(Path::new(root)).is_none())
                .filter_map(|&root| Some((root, fs::canonicalize(root).ok()?)))
                .collect(),
            turns: &turns,
            held,
        };
        if early {
            let mut nowhere = std::io::sink();
            let out: &mut dyn Write = if discard { &mut nowhere } else { out };
            let mut answer = Answer::new(&request);
            // macOS grep keeps its lines for a while, so its messages come first.
            for (path, e) in missing.iter().rev() {
                let done = answer.refused(path, e.raw_os_error(), out);
                if let Err(e) = answer.outcome(done)? {
                    return Some(Err(e));
                }
            }
            let flow = stream(
                rest,
                &turns,
                |folder| {
                    list(&folder, &request, true).unwrap_or_else(|| List {
                        files: vec![(folder.0, false)],
                        folders: Vec::new(),
                    })
                },
                |(path, file), buf| match file {
                    true => search.file(path, buf, FILE_LIMIT),
                    false => None,
                },
                |found| found.as_ref().map_or(1, Vec::capacity),
                |found| {
                    let step = match found {
                        Some((entry, found)) => answer.add(entry, found, out),
                        // Show what is there before waiting for the next file.
                        None => {
                            let done = answer.ask(false, out).and_then(|()| answer.show(out));
                            answer.outcome(done)
                        }
                    };
                    match step {
                        Some(Ok(_)) => ControlFlow::Continue(()),
                        end => ControlFlow::Break(end),
                    }
                },
            );
            let end = match flow {
                ControlFlow::Continue(()) => {
                    let done = answer.ask(true, out);
                    answer.outcome(done)
                }
                ControlFlow::Break(end) => end,
            };
            // What was found stays, also behind an error.
            let rest = out.write_all(&answer.rest);
            return end.map(|end| end.and_then(|code| rest.map(|()| code)));
        }
        // -H reads a file that became a symlink like BSD's traversal does. -r would skip it.
        let grep = |(path, _): &Entry| {
            let mut cmd = std::process::Command::new("/usr/bin/grep");
            cmd.args(&request.single).arg(path);
            cmd
        };
        // This file can go to native grep on its own, with its answer held back.
        let apart = |(path, _): &Entry| {
            fs::symlink_metadata(path).is_ok_and(|m| {
                m.len() <= 64 << 20
                    && destination.is_none_or(|(dst, _)| {
                        discard || (m.dev(), m.ino()) != (dst.dev(), dst.ino())
                    })
            })
        };
        let mut status = 1;
        // What goes to a file stays private until every path is safe.
        let mut private = destination.is_some();
        let mut staged = Vec::new();
        let mut alone_there = 0;
        let mut lines = false;
        let mut join = |bytes: &[u8], i: usize, to: &mut dyn Write| {
            let note = [
                b"Binary file ",
                paths[i].0.as_os_str().as_encoded_bytes(),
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
                                return Some(Err(std::io::ErrorKind::BrokenPipe.into()));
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
        let mut code = 1;
        let flow = files.read(
            &turns,
            |(path, _), buf| search.file(path, buf, FILE_LIMIT),
            |found| found.as_ref().map_or(1, Vec::capacity),
            |i, found| {
                let step = match found {
                    Some(found) => emit(i, found, out),
                    // Show what is there before waiting for the next file.
                    None => Some(out.flush().map(|()| code)),
                };
                match step {
                    Some(Ok(status)) => {
                        code = status;
                        ControlFlow::Continue(())
                    }
                    end => ControlFlow::Break(end),
                }
            },
        );
        match flow {
            ControlFlow::Continue(()) => Some(Ok(code)),
            ControlFlow::Break(end) => end,
        }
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
            let _ = writeln!(io::stdout(), "{HELP}");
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
            let _ = writeln!(io::stdout(), "jutils {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" => {
            let _ = writeln!(io::stdout(), "{HELP}");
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
            && let Some(threads) = folders::rg_threads()
        {
            let args: Vec<_> = std::iter::once(threads.into())
                .chain(args.iter().cloned())
                .collect();
            return exec("rg".as_ref(), &args);
        }
        exec(format!("{prefix}{tool}").as_ref(), &args)
    };
    let parsed: Option<Vec<_>> = args.iter().map(|s| s.to_str()).collect();
    // Each tool has its own words and codes for a closed pipe. ripgrep has none, and macOS grep
    // would show what private files hold, which a search of folders leaves out.
    let off = tool != "rg" && stdio::sigpipe_off();
    let stays = || tool == "grep" && parsed.as_deref().is_some_and(tree::recursive);
    if off && !prefix.is_empty() && !stays() {
        return native();
    }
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
        // Keep Rust's ignored SIGPIPE. Like rg, a closed reader ends the search without a message.
    } else if !off {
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
        if !fast || (!c && !records::verified_utf8_locale()) {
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
            .map(|done| {
                let status = done?;
                let text = out.buffer().to_vec();
                let cut = folders::last_piece(&text);
                if cut > 0 {
                    let empty = BufWriter::with_capacity(folders::PRINTED + 1, io::stdout().lock());
                    let (mut stdout, _) = std::mem::replace(&mut out, empty).into_parts();
                    stdout.write_all(&text[..cut])?;
                    out.write_all(&text[cut..])?;
                }
                Ok(status)
            })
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
    let gone = |e: &io::Error| tool == "rg" && e.kind() == io::ErrorKind::BrokenPipe;
    let done = result.and_then(|status| match out.flush() {
        Err(e) if gone(&e) => Ok(status),
        done => done.map(|()| status),
    });
    match done {
        Ok(n) => ExitCode::from(n),
        // ripgrep only counts the files before the one whose lines nobody read.
        Err(e) if gone(&e) => ExitCode::FAILURE,
        Err(e) => {
            if e.kind() == io::ErrorKind::BrokenPipe {
                eprintln!("{tool}: stdout: Broken pipe");
            } else {
                eprintln!("{tool}: {e}");
            }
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

// Each stage answers from its inputs as they are then. Never pass a batch operand to a shell.
fn batch(args: &[&str], c: bool, out: &mut impl Write) -> ExitCode {
    #[cfg(target_os = "macos")]
    if folders::meet(args.split(|s| *s == ":::")) {
        held::share();
    }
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

/// Without that each search of a batch opens all files of the folder once more.
#[cfg(target_os = "macos")]
#[test]
fn a_batch_keeps_the_files_of_a_folder_that_it_searches_twice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let files = ["a", "b", "c"].map(|name| root.join(name));
    for file in &files {
        std::fs::write(file, "one\n").unwrap();
    }
    let path = root.to_str().unwrap();
    let kept = |args: &[&str]| {
        assert_eq!(batch(args, true, &mut Vec::new()), ExitCode::SUCCESS);
        let held = held::held();
        let known = |file: &&std::path::PathBuf| {
            let held = held.as_ref()?;
            held.file(file.as_os_str().as_encoded_bytes())
        };
        files.iter().filter(|file| known(file).is_some()).count()
    };
    let twice = ["rg", "one", path, ":::", "rg", "-c", "one", path];
    assert_eq!((kept(&twice[..3]), kept(&twice)), (0, 3));
}

/// Each recursive grep of a batch opened all files of its folders once more.
#[cfg(target_os = "macos")]
#[test]
fn a_batch_greps_again_only_what_has_changed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in ["a", "b", "changes"] {
        std::fs::write(root.join(name), "disk 1\n").unwrap();
    }
    // rg reads only the start of this one.
    let long = ["\0\n", &"x\n".repeat(40_000), "disk 1\n"].concat();
    std::fs::write(root.join("long"), long).unwrap();
    let path = root.to_str().unwrap();
    let args = ["-e", "disk", "-e", "memory", path];
    let rows = |tool: &str| {
        let mut out = Vec::new();
        let code = match tool {
            "rg" => folders::run(&args, true, None, &mut out),
            _ => recursive::run(&[&["-r"][..], &args].concat(), &mut out, None, false),
        };
        assert_eq!(code.unwrap().unwrap(), 0);
        let text = String::from_utf8(out)
            .unwrap()
            .replace(&format!("{path}/"), "");
        let mut rows: Vec<_> = text.lines().map(str::to_owned).collect();
        rows.sort();
        rows.join(", ")
    };
    held::share();
    assert_eq!(rows("rg"), "a:disk 1, b:disk 1, changes:disk 1");
    let want = "Binary file long matches, a:disk 1, b:disk 1, changes:disk 9";
    assert_eq!(rows("grep"), want);
    std::fs::remove_file(root.join("long")).unwrap();
    held::mark();
    std::fs::write(root.join("b"), "disk 2\n").unwrap();
    let want = "a:memory, b:disk 2, changes:disk 9";
    assert_eq!([rows("grep"), rows("rg")], [want, want]);
    held::share();
    assert_eq!(rows("grep"), "a:disk 1, b:disk 2, changes:disk 9");
    std::fs::write(root.join("changes"), "disk 1\n").unwrap();
    assert_eq!(rows("grep"), "a:disk 1, b:disk 2, changes:disk 1");
    assert_eq!(rows("grep"), "a:disk 1, b:disk 2, changes:disk 9");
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
    // Over the size up to which a file comes with one read.
    let large = "line \u{e9} with enough words for few lines in a big file\n".repeat(1200);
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
    for i in 0..crowd::WINDOW + 2 {
        std::fs::File::create(root.join(i.to_string())).unwrap();
    }
    let mut entries = std::fs::read_dir(&root).unwrap();
    let first = entries.next().unwrap().unwrap().path();
    let last = entries.last().unwrap().unwrap().path();
    // Like macOS grep it keeps less than one block.
    std::fs::write(&first, "hit first\n".repeat(500)).unwrap();
    let rows = (1..=500).map(|i| format!("{}:{i}:hit first\n", first.display()));
    let want = rows.collect::<String>() + &format!("{}:1:hit late\n", last.display());
    for c in [true, false] {
        std::fs::write(&last, b"").unwrap();
        let mut out = Observe {
            last: last.clone(),
            bytes: Vec::new(),
        };
        let args = ["-rnF", "hit", root.to_str().unwrap()];
        assert_eq!(
            grep_or_native(&args, c, false, &mut out).unwrap().unwrap(),
            0
        );
        assert!(out.bytes == want.as_bytes(), "C locale: {c}");
    }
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
    for text in [
        &b"hit\n\0"[..],
        b"hit\n\xff",
        b"hit \xff\n",
        b"\xc3hit\nhit\n",
        &[&b"y\n".repeat(20_000)[..], b"\0hit\nhit"].concat(),
    ] {
        std::fs::write(&path, text).unwrap();
        out.clear();
        let want = std::process::Command::new("/usr/bin/grep")
            .args(args)
            .env("LC_ALL", "en_US.UTF-8")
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
