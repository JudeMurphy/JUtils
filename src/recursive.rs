//! The answers of a recursive macOS grep, file by file in its order.
use crate::crowd::{Files, List, Part, SMALL, Turns, stream};
use crate::lines::Lines;
use crate::named::{Output, choose};
use crate::tree::{Matcher, Request};
use memchr::{memchr, memchr_iter, memrchr};
use std::borrow::Cow;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, Write};
use std::ops::ControlFlow;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};
const FILE_LIMIT: usize = 2 << 20;
/// With `-o` the first matches of a file come out at once when it is longer than this and macOS
/// has to find them.
const EARLY: usize = 128 << 10;
/// A file up to this size is read as a whole when its lines ask for that.
const WHOLE: usize = 64 << 20;
// Results held back while a later path can still send the search to BSD grep.
const STAGED: usize = 16 << 20;
/// A shell gives up after so many bytes. It shows nothing before the end of a search, and macOS
/// grep starts again then.
const SHELL: usize = if cfg!(test) { 3 << 20 } else { 1 << 30 };

/// A path to search. For one with `false` only macOS grep knows the answer.
type Entry = (PathBuf, bool);

struct Search<'a> {
    request: &'a Request<'a>,
    utf8: bool,
    list: bool,
    /// Device and number of the file that takes the answer.
    destination: Option<(u64, u64)>,
    /// Folders reached through a link, such as `/tmp`, and where they are. In a batch that
    /// keeps files all of them.
    moved: Vec<(&'a str, PathBuf)>,
    turns: &'a Turns,
    /// A shell has a current folder of its own, and it may read only so much more.
    shell: Option<(PathBuf, AtomicIsize)>,
    held: Option<std::sync::Arc<crate::held::Held>>,
    /// Somebody can wait for the first lines. A shell knows whether that is so.
    early: bool,
}

/// A hard pattern in one file kept all others out for half a second. With `-o` the files of a small
/// folder did, and ten searches there took 300 ms and not 100.
#[test]
fn others_open_files_while_a_large_one_is_searched() {
    others_open_files(150_000, &["-rnE", r"\w+ [0-9]+x", "large"], 0);
    others_open_files(5_000, &["-rhoE", "[a-z]+", "large"], 25_000);
}

#[cfg(test)]
fn others_open_files(rows: usize, args: &[&str], found: usize) {
    use crate::crowd::tests::{free, places};
    let (dir, places) = places();
    let path = fs::canonicalize(dir.path()).unwrap().join("large");
    let row = "\u{e9}\u{e9} some words 12345 and more words\n";
    fs::write(&path, row.repeat(rows)).unwrap();
    let turns = Turns::at(places);
    turns.enter();
    while free(places) {
        assert!(turns.take().is_none());
    }
    let search = Search {
        request: &Request::new(args, true).unwrap(),
        utf8: true,
        list: false,
        destination: None,
        moved: Vec::new(),
        turns: &turns,
        shell: None,
        held: None,
        early: false,
    };
    std::thread::scope(|scope| {
        let work = scope.spawn(|| search.file(&path, &mut Vec::new(), FILE_LIMIT));
        let mut seen = false;
        while !work.is_finished() {
            seen |= free(places);
        }
        let lines = memchr_iter(b'\n', &work.join().unwrap().unwrap()).count();
        assert_eq!((lines, seen), (found, true));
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
    assert!(list(&folder.0, &folder, &request, true).is_some());
    fs::rename(&folder.0, dir.path().join("other")).unwrap();
    std::os::unix::fs::symlink("other", &folder.0).unwrap();
    assert!(list(&folder.0, &folder, &request, true).is_none());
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
                // Into a file the parts of long lines need not come out early.
                destination: request.matcher.parted().map(|_| (0, 0)),
                moved: Vec::new(),
                turns: &Turns::new(),
                shell: None,
                held: None,
                early: true,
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
                    let needs = "start,middle,two blocks,end,many,long characters,broken before";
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
            "-rno needle",
            "-rlo needle",
            "-rhoi .\\{0,3\\}NEEDLE.\\{2\\}",
            "-rnoE [m-n]e+d.{0,9}",
        ] {
            scope.spawn(move || check(form, false));
            scope.spawn(move || check(form, true));
        }
    });
}

/// The first matches of a large file came out when all of it was read. With text around a word
/// macOS grep takes minutes for it, and other patterns take longer here.
#[test]
fn a_large_file_with_parts_of_lines_comes_out_as_it_is_read() {
    for (pattern, most, first) in [
        ("[0-9]+", 128 << 10, "1\n"),
        (".{0,2}value.{0,2}", FILE_LIMIT, "<value 1\n"),
    ] {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let rows = "some value 12345\n".repeat(most / 17 + 1);
        file.write_all(rows.as_bytes()).unwrap();
        let path = file.path().canonicalize().unwrap();
        let args = ["-rhoE", pattern, path.to_str().unwrap()];
        let request = Request::new(&args, true).unwrap();
        let search = Search {
            request: &request,
            utf8: true,
            list: false,
            destination: None,
            moved: Vec::new(),
            turns: &Turns::new(),
            shell: None,
            held: None,
            early: true,
        };
        let found = search.file(&path, &mut Vec::new(), FILE_LIMIT);
        assert!(found.is_none(), "{pattern}");
        let (mut answer, mut out) = (Answer::new(&request), Vec::new());
        let code = answer.add((path.clone(), true), found, &mut out);
        out.append(&mut answer.rest);
        // A shell never comes this far.
        let calls = usize::from(crate::EMBEDDED && most == FILE_LIMIT);
        assert_eq!(
            (code.unwrap().unwrap(), answer.calls),
            (0, calls),
            "{pattern}"
        );
        let grep = std::process::Command::new("/usr/bin/grep")
            .args(args)
            .output();
        assert!(out == grep.unwrap().stdout, "{pattern}");
        if calls == 0 {
            // A file in front of it still waits for macOS grep.
            let mut small = tempfile::NamedTempFile::new().unwrap();
            small.write_all(b"<value 1>\n").unwrap();
            let (mut answer, mut out) = (Answer::new(&request), Vec::new());
            (answer.calls, answer.asked) = (24, Instant::now());
            answer.files.push(small.path().to_owned());
            answer
                .add((path.clone(), true), None, &mut out)
                .unwrap()
                .unwrap();
            out.append(&mut answer.rest);
            assert!(out.starts_with(first.as_bytes()) && out.len() > most / 17);
        }
    }
}

/// A shell looked for the matches in 16 MiB of a few large files, and a program did the same once
/// more.
#[test]
fn a_shell_leaves_large_files_with_parts_of_lines_to_a_program() {
    let dir = tempfile::tempdir().unwrap();
    let more: &(dyn Fn(&[u8]) -> bool + Sync) = &|_| false;
    // With `head` behind it the first lines have to come soon.
    for (size, enough, known) in [
        (120 << 10, Some(more), true),
        (140 << 10, Some(more), false),
        (500 << 10, None, true),
        (600 << 10, None, false),
    ] {
        fs::write(dir.path().join("a"), "some value 12345\n".repeat(size / 17)).unwrap();
        let found = inside(dir.path(), &["-rhoE", "[0-9]+", "."], true, None, 1, enough);
        assert_eq!(found.is_some(), known, "{size}");
    }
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
        assert_eq!(
            (code.unwrap().unwrap(), answer.rest.len() + out.len()),
            (0, 0)
        );
    }
    answer.ask(true, &mut Vec::new()).unwrap();
    assert!(
        answer.files.is_empty() && answer.calls < 75,
        "{}",
        answer.calls
    );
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
    assert_eq!(
        (blocks, answer.rest.len()),
        ([0, 1, 2, 4, 132, 132, 265], 884)
    );

    // A full block goes out with the next byte.
    (answer.written, answer.rest) = (0, Vec::new());
    out.clear();
    answer.print(&[b'x'; 1 << 10], &mut out).unwrap();
    answer.show(&mut out).unwrap();
    assert_eq!(out.len(), 0);
    answer.print(b"x", &mut out).unwrap();
    assert_eq!((out.len(), answer.rest.len()), (1 << 10, 1));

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

/// The folder `root`, which is at this `place`, in readdir order. BSD grep goes into each folder
/// in it at once. With `apart` a socket or a pipe is a path for macOS grep.
fn list(
    place: &Path,
    (root, depth): &(PathBuf, usize),
    only: &Request,
    apart: bool,
) -> Option<List<(PathBuf, usize), Entry>> {
    if *depth > 128 && !apart {
        return None;
    }
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;

    let dir = CString::new(place.as_os_str().as_bytes()).ok()?;
    let mut folder = crate::folders::Folder::open(&dir, libc::O_NOFOLLOW, Vec::new(), 0)?;
    let meta = folder.metadata()?;
    if crate::files::on_devfs(&meta)? && !apart {
        return None;
    }
    // Its names can be read, but nobody can look at what they stand for. So macOS grep has a
    // message for each of them, also for a link.
    let blind = meta.mode() & 0o111 != 0o111
        && fs::symlink_metadata(place.join("."))
            .is_err_and(|e| e.raw_os_error() == Some(libc::EACCES));
    if blind && !apart {
        return None;
    }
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
fn open(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
}

/// What macOS grep says about a path, for the errors that are known here.
fn message(path: &Path, error: Option<i32>) -> Option<Vec<u8>> {
    let text = match error? {
        libc::ENOENT => "No such file or directory",
        libc::EACCES => "Permission denied",
        libc::EPERM => "Operation not permitted",
        libc::ENAMETOOLONG => "File name too long",
        libc::EOPNOTSUPP => "Operation not supported on socket",
        _ => return None,
    };
    let path = path.as_os_str().as_encoded_bytes();
    Some([b"grep: ", path, b": ", text.as_bytes(), b"\n"].concat())
}

impl Search<'_> {
    /// Only the part up to the folder that was asked for may hold links.
    fn place<'p>(&self, path: &'p Path) -> Cow<'p, Path> {
        for (root, place) in &self.moved {
            match path.strip_prefix(root) {
                Ok(rest) if rest.as_os_str().is_empty() => return place.clone().into(),
                Ok(rest) => return place.join(rest).into(),
                Err(_) => (),
            }
        }
        match &self.shell {
            Some((cwd, _)) => cwd.join(path).into(),
            None => path.into(),
        }
    }

    /// Counts what a folder or a file of this size costs. None when a shell has read too much.
    fn spend(&self, bytes: usize) -> Option<()> {
        let cost = (bytes + crate::folders::FILE_COST) as isize;
        let shell = self.shell.as_ref();
        let more = |(_, left): &(_, AtomicIsize)| left.fetch_sub(cost, Ordering::Relaxed) >= cost;
        shell.is_none_or(more).then_some(())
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
            let f = file.insert(open(&place).ok()?);
            stamp = held.and_then(|held| held.stamp(place.as_os_str().as_encoded_bytes(), f));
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
                .is_some_and(|dst| dst == (now.dev(), now.ino()))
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
        self.spend(n)?;
        let mut away = (n > FILE_LIMIT).then(|| self.turns.away());
        if small.is_none() {
            file.as_mut()?.rewind().ok()?;
        }
        let unchanged = |file: &Option<fs::File>| {
            let both = file.as_ref().zip(meta.as_ref());
            small.is_some() || both.is_some_and(|(f, meta)| crate::diff::unchanged(f, meta))
        };
        let request = self.request;
        let mut matcher = &request.matcher;
        let parted = matcher.parted();
        // The first parts of lines in a larger file have to come out before its end is read, unless
        // they go to a file.
        let most = match (matcher.quick(), self.early) {
            (true, _) => FILE_LIMIT,
            (_, true) => EARLY,
            _ => 4 * EARLY,
        };
        if n > most && parted.is_some() && !self.list && self.destination.is_none() {
            let start = buf.len().min(BINARY);
            let start = file.as_ref()?.read_at(&mut buf[..start], 0).ok()?;
            memchr(0, &buf[..start])?;
        }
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
                if request.numbered {
                    number += 1 + memchr_iter(b'\n', &rest[..start]).count();
                }
                let mut print = |text: &[u8]| {
                    let needed = path.len() + text.len() + 24;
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
                        write!(out, "{number}:").ok()?;
                    }
                    out.extend_from_slice(text);
                    out.push(b'\n');
                    Some(())
                };
                if away.is_none() && parted.is_some_and(|lines| !lines.quick()) {
                    // macOS takes longer for the matches than it took to open the file.
                    away = Some(self.turns.away());
                    if parted.is_some_and(Lines::hard) {
                        self.turns.over();
                    }
                }
                match parted {
                    None => print(&rest[start..end])?,
                    Some(lines) => lines.parts(&rest[start..end]).try_for_each(print)?,
                }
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

pub(crate) fn redirected(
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

pub(crate) fn is_dev_null(dst: &fs::Metadata) -> bool {
    dst.file_type().is_char_device()
        && fs::metadata("/dev/null").is_ok_and(|null| null.rdev() == dst.rdev())
}

/// The output file and the folders above it. None when it can have another name.
fn above(fd: std::os::fd::BorrowedFd<'_>, dst: &fs::Metadata) -> Option<Vec<(u64, u64)>> {
    use std::ffi::{CStr, OsStr};
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let mut found = Vec::new();
    if is_dev_null(dst) {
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
    /// The given paths that are missing and not named yet, the next one last.
    missing: Vec<(PathBuf, Option<i32>)>,
}

/// So many lines wait at most.
const WAITING: usize = 128 << 10;

/// macOS grep writes blocks as large as its output asks for, 16 KiB for a pipe, and the rest
/// at its end. So a short answer has its usual code also when `head` has left. A screen gets
/// each line at once.
pub(crate) fn block() -> usize {
    use std::os::fd::AsFd;
    let out = std::io::stdout().as_fd().try_clone_to_owned();
    let meta = out.and_then(|fd| fs::File::from(fd).metadata());
    meta.map_or(1, |meta| match meta.file_type().is_char_device() {
        true => 1,
        false => (meta.blksize() as usize).clamp(1 << 10, WAITING),
    })
}

/// How much of an answer macOS grep has written: a full block only when the next byte comes.
/// Without blocks, so with a size of 1, that is all of it.
pub(crate) fn blocks(length: usize, block: usize) -> usize {
    match block {
        1 => length,
        _ => length.saturating_sub(1) / block * block,
    }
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
            missing: Vec::new(),
        }
    }

    /// Takes lines and writes whole blocks, at first one by one and later many together.
    fn print(&mut self, bytes: &[u8], out: &mut dyn Write) -> std::io::Result<()> {
        let all = self.rest.len() + bytes.len();
        let early = self.written < WAITING;
        // `head` often has enough with one block. Then the next line ends the search, with
        // the code that macOS grep gets for its next block.
        let left = early && self.written > 0 && !bytes.is_empty() && (self.left)();
        while left && let Some((path, error)) = self.missing.pop() {
            // Nobody would hear of it after this.
            self.refused(&path, error, out)?;
        }
        let size = match left {
            true => all,
            false if early || all > WAITING => blocks(all, self.block),
            false => 0,
        };
        if size == 0 {
            self.rest.extend_from_slice(bytes);
            return Ok(());
        }
        let (now, later) = bytes.split_at(size.saturating_sub(self.rest.len()));
        out.write_all(&self.rest)?;
        out.write_all(now)?;
        self.written += size;
        self.rest.clear();
        self.rest.extend_from_slice(later);
        Ok(())
    }

    /// Shows what macOS grep has written by now.
    fn show(&mut self, out: &mut dyn Write) -> std::io::Result<()> {
        let whole = blocks(self.rest.len(), self.block);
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
        // From here on it is named at its place.
        let _ = self
            .missing
            .pop_if(|(next, _)| found.is_none() && *next == path);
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
                    let size = fs::symlink_metadata(&path).map_or(0, |meta| meta.len());
                    let parts = size > EARLY as u64 && self.request.matcher.parted().is_some();
                    if parts {
                        done = self.ask(true, out);
                    }
                    match (parts && done.is_ok())
                        .then(|| self.parts(&path, out))
                        .flatten()
                    {
                        Some(end) => {
                            done = end.map(|code| match code {
                                0 => self.status &= 2,
                                1 => {}
                                _ => self.status = 2,
                            });
                        }
                        // For a large file macOS grep would run on after the end of this process.
                        None if self.status == 1 && size > WHOLE as u64 => return None,
                        None => self.files.push(path),
                    }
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
        let done = self.call(
            grep.args(&self.request.single).args(&files),
            &files,
            None,
            out,
        );
        self.asked = Instant::now();
        done
    }

    /// The matches in a large file, which come out one after the other.
    fn parts(&mut self, path: &Path, out: &mut dyn Write) -> crate::files::Outcome {
        let request = self.request;
        let args = [&request.single[..], &[path.to_str()?]].concat();
        crate::named::run(Path::new(""), &args, request.utf8, &mut Blocks(self, out))
    }

    /// A path that nobody can open, or whose text comes slowly.
    fn other(&mut self, path: &PathBuf, slow: bool, out: &mut dyn Write) -> std::io::Result<()> {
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
        let Some(row) = message(path, error) else {
            let mut grep = std::process::Command::new("/usr/bin/grep");
            let paths = std::slice::from_ref(path);
            return self.call(grep.args(&self.request.below).arg(path), paths, None, out);
        };
        self.status = 2;
        if !self.request.silent {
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

/// The way for a whole list of paths writes in the same blocks.
struct Blocks<'a, 'r>(&'a mut Answer<'r>, &'a mut dyn Write);

impl Write for Blocks<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.print(bytes, self.1).map(|()| bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.show(self.1)
    }
}

pub(crate) fn run(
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
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 || limit.rlim_cur < 64 {
        return None;
    }
    let turns = Turns::new();
    let roots = request
        .roots
        .iter()
        .map(|root| (*root, fs::symlink_metadata(root)));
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
            Err(e) if early => {
                if request.wants_file(root.as_bytes()) {
                    missing.push((path.clone(), e.raw_os_error()));
                }
                rest.push(Part::Files(vec![(path, false)]));
            }
            // Nobody opens a pipe before macOS grep does, because its text comes only once.
            _ => return None,
        }
    }
    let mut files = Files::new();
    while !early && let Some(part) = rest.pop() {
        match part {
            Part::Files(all) => all.into_iter().for_each(|file| files.push(file)),
            Part::Folder(folder) => files.walk(folder, &turns, 100_000, |folder| {
                list(&folder.0, &folder, &request, false)
            })?,
            Part::Busy(_) => {}
        }
    }
    let paths = &files.all;
    // The whole UTF-8 file is validated before the first hit. On the
    // verified null device only the per-file status needs to be retained.
    let discard = utf8 && destination.is_some_and(|(dst, _)| is_dev_null(dst));
    let held = crate::held::held();
    let search = Search {
        request: &request,
        utf8,
        list: discard || request.list,
        destination: destination.map(|(dst, _)| (dst.dev(), dst.ino())),
        moved: request
            .roots
            .iter()
            .filter(|root| held.is_some() || open(Path::new(root)).is_err())
            .filter_map(|&root| Some((root, fs::canonicalize(root).ok()?)))
            .collect(),
        turns: &turns,
        shell: None,
        held,
        early: true,
    };
    if early {
        let mut nowhere = std::io::sink();
        let out: &mut dyn Write = if discard { &mut nowhere } else { out };
        let mut answer = Answer::new(&request);
        answer.missing = missing;
        let flow = stream(
            rest,
            &turns,
            |folder| {
                list(&folder.0, &folder, &request, true).unwrap_or_else(|| List {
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
                && destination
                    .is_none_or(|(dst, _)| discard || (m.dev(), m.ino()) != (dst.dev(), dst.ino()))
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
    let mut answer = Answer::new(&request);
    if destination.is_some() {
        // Nobody sees when a file gets its lines.
        answer.block = 1;
    }
    let mut out = Blocks(&mut answer, out);
    let flow = files.read(
        &turns,
        |(path, _), buf| search.file(path, buf, FILE_LIMIT),
        |found| found.as_ref().map_or(1, Vec::capacity),
        |i, found| {
            let step = match found {
                Some(found) => emit(i, found, &mut out),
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
    let end = match flow {
        ControlFlow::Continue(()) => Some(Ok(code)),
        ControlFlow::Break(end) => end,
    };
    let rest = out.1.write_all(&out.0.rest);
    end.map(|end| end.and_then(|code| rest.map(|()| code)))
}

/// A shell shows this in place of macOS grep, so it has to be the same.
#[test]
fn a_shell_gets_the_lines_of_macos_grep_until_it_has_enough() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    for folder in ["t/a/b", "t/c", "t/d e"] {
        fs::create_dir_all(home.join(folder)).unwrap();
        for i in 0..90 {
            let text = match i % 9 {
                0 => "one\n\0two\n",
                1 => "two",
                2 => "",
                3 => "one\r\ntwo\n\none",
                _ => "one\ntwo\nthree\nfour\nfive\nONE\n",
            };
            fs::write(home.join(folder).join(format!("f{i}")), text).unwrap();
        }
    }
    std::os::unix::fs::symlink("t", home.join("link")).unwrap();
    for folder in [".ssh", "many"] {
        fs::create_dir(home.join(folder)).unwrap();
    }
    for file in [".ssh/f", "t/.env", "closed"] {
        fs::write(home.join(file), "secret\n").unwrap();
    }
    let closed = std::os::unix::fs::PermissionsExt::from_mode(0o0);
    fs::set_permissions(home.join("closed"), closed).unwrap();
    // More than a shell reads.
    for i in 0..SHELL / crate::folders::FILE_COST {
        fs::File::create(home.join(format!("many/{i}"))).unwrap();
    }
    for (line, long) in [
        ("-rn one t", true),
        ("-rl two t", true),
        ("-rnC1 three t", true),
        ("-rhi one t/c t/a", true),
        ("-rnE ^(two|five)$ t/", true),
        ("-rl two t/../t/c link/c .//t/a", true),
        ("-rn four t/c/f4", false),
        ("-rn none t", false),
        // Each of these started the whole search again, in a program.
        ("-rn four none t/c/f4 closed t/c/f5 none/none", false),
        ("-rns four t/c/f4 closed none", false),
        ("-rn four none closed", false),
        ("-rn four t/c/f4 none closed --include=f*", false),
        ("-rl two t none", true),
        ("-rnoE .{0,2}(e|r)$ t", true),
    ] {
        let args: Vec<_> = line.split(' ').collect();
        let mut grep = std::process::Command::new("/usr/bin/grep");
        let want = (grep.args(&args).current_dir(&home).env("LC_ALL", "C"))
            .output()
            .unwrap();
        let all = inside(&home, &args, false, None, 1, None).unwrap();
        assert_eq!(
            (Some(all.code.into()), all.early),
            (want.status.code(), false),
            "{line}"
        );
        assert!(all.bytes == want.stdout, "{line}");
        let said: Vec<_> = all
            .errors
            .iter()
            .flat_map(|(_, row)| row)
            .copied()
            .collect();
        assert_eq!(
            String::from_utf8_lossy(&said),
            String::from_utf8_lossy(&want.stderr),
            "{line}"
        );
        assert!(
            all.errors.iter().all(|(at, _)| *at <= all.bytes.len()),
            "{line}"
        );
        let rows = std::sync::atomic::AtomicUsize::new(0);
        let ten = |piece: &[u8]| {
            let new = memchr_iter(b'\n', piece).count();
            rows.fetch_add(new, Ordering::Relaxed) + new >= 10
        };
        let some = inside(&home, &args, false, None, 1, Some(&ten)).unwrap();
        assert!(
            all.bytes.starts_with(&some.bytes) && some.early == long,
            "{line}"
        );
        assert!(!long || some.bytes.len() < all.bytes.len() / 4, "{line}");
        // A path that is missing is named also when the search ends before it.
        assert_eq!(some.errors.len(), all.errors.len(), "{line}");
        // Whoever reads the messages too gets no line before a block is full.
        rows.store(0, Ordering::Relaxed);
        let some = inside(&home, &args, false, None, 1 << 10, Some(&ten)).unwrap();
        let full = some.bytes.len() >= 1 << 10;
        assert!(
            all.bytes.starts_with(&some.bytes) && some.early == (long && full),
            "{line}"
        );
        assert_eq!(some.errors.len(), all.errors.len(), "{line}");
    }
    for line in [
        "-rn one link",
        "-rn secret .ssh",
        "-rn one /dev",
        "-rn one many",
        "-rnob one t",
        "-rhC1 one t",
        "-rn one t/c/f4/none",
    ] {
        let args: Vec<_> = line.split(' ').collect();
        assert!(
            inside(&home, &args, false, None, 1, None).is_none(),
            "{line}"
        );
    }
    // As in the command, a private file that turns up on the way stays out.
    let private = inside(&home, &["-rn", "secret", "t"], false, None, 1, None).unwrap();
    assert_eq!((private.code, private.bytes), (1, Vec::new()));
    let args = ["-rl", "two", "."];
    let names = |folder| inside(&home.join(folder), &args, false, None, 1, None).unwrap();
    let (there, here) = (names("link"), names("t"));
    assert!(there.bytes == here.bytes && here.code == 0 && here.bytes.starts_with(b"./"));
    let output = fs::metadata(home.join("t/c/f5")).unwrap();
    let output = Some((output.dev(), output.ino()));
    assert!(inside(&home, &["-rn", "one", "t"], false, output, 1, None).is_none());
}

/// What a shell gets.
#[allow(dead_code)] // The standalone command shows its answer piece by piece.
pub(crate) struct Inside {
    pub code: u8,
    pub bytes: Vec<u8>,
    /// What macOS grep says about its paths, each with the bytes of the answer before it.
    pub errors: Vec<(usize, Vec<u8>)>,
    /// It has enough and did not go on.
    pub early: bool,
}

/// The answer for a shell in the folder `cwd`. Nothing is shown before the end and no program
/// starts, so without a certain answer this is None. `enough` gets each piece of the answer in
/// order and says when nobody reads any more. When it reads the messages too, a message from later
/// stands in front of all lines that do not fill a block of this size.
#[allow(dead_code)]
pub(crate) fn inside(
    cwd: &Path,
    args: &[&str],
    utf8: bool,
    destination: Option<(u64, u64)>,
    block: usize,
    enough: Option<&(dyn Fn(&[u8]) -> bool + Sync)>,
) -> Option<Inside> {
    let request = Request::new(args, utf8)?;
    let context = request.before + request.after > 0 && !request.list;
    // Without names nobody can tell a note about a binary file from a line.
    if context && !request.names {
        return None;
    }
    let turns = Turns::new();
    let cwd = fs::canonicalize(cwd).ok()?;
    // An open file has no message, so then only macOS grep knows why there is no answer.
    let refusal = |path: &Path, place: &Path| {
        let error = open(place).err()?.raw_os_error();
        let known = matches!(error, Some(libc::ENOENT | libc::EACCES | libc::EPERM));
        known.then(|| message(path, error)).flatten()
    };
    let (mut rest, mut moved, mut missing) = (Vec::new(), Vec::new(), Vec::new());
    for &root in request.roots.iter().rev() {
        let direct = cwd.join(root);
        let Ok(meta) = fs::symlink_metadata(&direct) else {
            if request.wants_file(root.as_bytes()) {
                missing.push(refusal(Path::new(root), &direct)?);
                rest.push(Part::Files(vec![(PathBuf::from(root), false)]));
            }
            continue;
        };
        let place = fs::canonicalize(&direct).ok()?;
        if crate::files::on_devfs(&meta)? || crate::files::privacy::private(place.to_str()?) {
            return None;
        }
        if meta.is_dir() {
            if request.wants_folder(root.as_bytes()) {
                rest.push(Part::Folder((PathBuf::from(root), 0)));
            }
        } else if !meta.is_file() {
            return None;
        } else if request.wants_file(root.as_bytes()) {
            rest.push(Part::Files(vec![(PathBuf::from(root), true)]));
        }
        // Behind a link or `..`. All others are opened by their own name.
        if place != direct {
            moved.push((root, place));
        }
    }
    let search = Search {
        request: &request,
        utf8,
        list: request.list,
        destination,
        moved,
        turns: &turns,
        shell: Some((cwd, AtomicIsize::new(SHELL as isize))),
        held: None,
        early: enough.is_some(),
    };
    let mut found = Inside {
        code: 1,
        bytes: Vec::new(),
        errors: Vec::new(),
        early: false,
    };
    let (mut lines, mut shown, mut room) = (false, 0, crate::folders::TOTAL_LIMIT);
    let flow = stream(
        rest,
        &turns,
        |folder| {
            let place = search.place(&folder.0);
            let list = (search.spend(0)).and_then(|()| list(&place, &folder, &request, false));
            list.unwrap_or_else(|| List {
                files: vec![(folder.0.clone(), false)],
                folders: Vec::new(),
            })
        },
        |(path, file), buf| match file {
            true => search.file(path, buf, FILE_LIMIT),
            false => None,
        },
        |found| found.as_ref().map_or(1, Vec::capacity),
        |next| {
            let start = found.bytes.len();
            let size = match next {
                // The next answer takes a while.
                None => return ControlFlow::Continue(()),
                Some((_, Some(bytes))) if bytes.is_empty() => return ControlFlow::Continue(()),
                Some(((path, _), Some(bytes))) => {
                    let note = || {
                        let path = path.as_os_str().as_encoded_bytes();
                        [b"Binary file ", path, b" matches\n"].concat()
                    };
                    if context && bytes != note() && std::mem::replace(&mut lines, true) {
                        found.bytes.extend_from_slice(SEPARATOR);
                    }
                    found.bytes.extend_from_slice(&bytes);
                    found.code &= 2;
                    found.bytes.len() - start
                }
                Some(((path, _), None)) => {
                    let place = search.place(&path);
                    let Some(row) = refusal(&path, &place) else {
                        return ControlFlow::Break(());
                    };
                    // What it cannot look at counts as a file.
                    let unseen = fs::symlink_metadata(place).is_err();
                    if unseen && !request.wants_file(path.as_os_str().as_encoded_bytes()) {
                        return ControlFlow::Continue(());
                    }
                    found.code = 2;
                    let size = row.len();
                    if !request.silent {
                        found.errors.push((start, row));
                    }
                    size
                }
            };
            let Some(left) = room.checked_sub(size) else {
                return ControlFlow::Break(());
            };
            room = left;
            let full = &found.bytes[shown..blocks(found.bytes.len(), block)];
            let new = memrchr(b'\n', full).map_or(0, |at| at + 1);
            found.early = new > 0 && enough.is_some_and(|enough| enough(&full[..new]));
            shown += new;
            match found.early {
                true => ControlFlow::Break(()),
                false => ControlFlow::Continue(()),
            }
        },
    );
    if found.early && !request.silent {
        // Nobody would hear of these any more.
        for row in missing.into_iter().rev() {
            if found.errors.iter().all(|(_, said)| *said != row) {
                found.errors.push((found.bytes.len(), row));
            }
        }
    }
    (flow.is_continue() || found.early).then_some(found)
}
