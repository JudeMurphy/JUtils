//! Searches in named files with the answers of macOS grep.
//! None means that nothing was written and the tool itself has to answer.
use crate::files::{self, Outcome};
use crate::lines::{Bounds, Lines, Syntax};
use crate::recursive::{block, blocks};
use crate::tree::{self, Matcher, Request};
use memchr::{memchr, memchr_iter, memrchr};
use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    path::Path,
    process::{Command, Stdio},
};

/// The tools read larger files as fast as this process does.
const FILE_LIMIT: u64 = 2 << 20;
/// With `-o` a longer file is read in pieces, and what was found is out before the next one, as from
/// macOS grep. That one can take minutes for the text around a word.
const WHOLE: u64 = 64 << 10;
const PIECE: usize = 32 << 10;
/// The longest line there, and the largest file for a worker.
const PARTED: u64 = 64 << 20;
const TOTAL_LIMIT: usize = 32 << 20;

pub(crate) struct Output {
    pub(crate) text: Vec<u8>,
    pub(crate) numbered: bool,
    pub(crate) before: usize,
    pub(crate) after: usize,
}

impl Output {
    fn line(&mut self, name: Option<&[u8]>, number: usize, mark: u8, line: &[u8]) {
        if let Some(name) = name {
            self.text.extend_from_slice(name);
            self.text.push(mark);
        }
        if self.numbered {
            crate::records::push_number(&mut self.text, number as u64);
            *self.text.last_mut().unwrap() = mark;
        }
        self.text.extend_from_slice(line);
        self.text.push(b'\n');
    }

    /// The chosen lines of one file with the lines around them.
    pub(crate) fn file(&mut self, name: Option<&[u8]>, rows: &[u8], chosen: &[(usize, usize)]) {
        let end = |at: usize| memchr(b'\n', &rows[at..]).map_or(rows.len(), |i| at + i);
        // The first line that is not printed yet, and how many lines are before it.
        let (mut next, mut number) = (0, 0);
        for (i, &(start, stop)) in chosen.iter().enumerate() {
            let mut from = start;
            for _ in 0..self.before {
                if from <= next {
                    break;
                }
                from = memrchr(b'\n', &rows[next..from - 1]).map_or(next, |i| next + i + 1);
            }
            let context = self.before + self.after > 0;
            if context && !self.text.is_empty() && (i == 0 || from > next) {
                self.text.extend_from_slice(b"--\n");
            }
            if self.numbered {
                number += memchr_iter(b'\n', &rows[next..from]).count();
            }
            next = from;
            while next < start {
                let stop = end(next);
                number += 1;
                self.line(name, number, b'-', &rows[next..stop]);
                next = stop + 1;
            }
            number += 1;
            self.line(name, number, b':', &rows[start..stop]);
            next = stop + 1;
            let limit = chosen.get(i + 1).map_or(rows.len(), |line| line.0);
            for _ in 0..self.after {
                if next >= limit {
                    break;
                }
                let stop = end(next);
                number += 1;
                self.line(name, number, b'-', &rows[next..stop]);
                next = stop + 1;
            }
        }
    }

    /// With `-o` the matches in the chosen lines. None when they are not sure or too many: with a
    /// long name in front of each letter they could fill the memory. `before` lines are in front
    /// of `rows`.
    pub(crate) fn parts(
        &mut self,
        name: Option<&[u8]>,
        rows: &[u8],
        chosen: &[(usize, usize)],
        lines: &Lines,
        before: usize,
    ) -> Option<()> {
        let (mut at, mut number) = (0, before + 1);
        for &(start, stop) in chosen {
            if self.numbered {
                number += memchr_iter(b'\n', &rows[at..start]).count();
                at = start;
            }
            for part in lines.parts(&rows[start..stop]) {
                self.line(name, number, b':', part);
                if self.text.len() > TOTAL_LIMIT {
                    return None;
                }
            }
        }
        (!lines.failed()).then_some(())
    }
}

/// Start and end of every line that matches, or of every other line.
pub(crate) fn choose(
    find: &dyn Fn(&[u8]) -> Option<usize>,
    rows: &[u8],
    invert: bool,
    limit: usize,
) -> Vec<(usize, usize)> {
    let mut chosen = Vec::new();
    let mut at = 0;
    while at < rows.len() && chosen.len() < limit {
        let hit = find(&rows[at..]).map(|i| {
            let start = memrchr(b'\n', &rows[at..at + i]).map_or(at, |i| at + i + 1);
            let end = memchr(b'\n', &rows[at + i..]).map_or(rows.len(), |n| at + i + n);
            (start, end)
        });
        let (start, end) = hit.unwrap_or((rows.len(), rows.len()));
        if invert {
            while at < start && chosen.len() < limit {
                let stop = memchr(b'\n', &rows[at..]).map_or(rows.len(), |i| at + i);
                chosen.push((at, stop));
                at = stop + 1;
            }
        } else {
            chosen.extend(hit);
        }
        at = end + 1;
    }
    chosen
}

/// A search in files or in the text before a pipe. With `utf8` grep reads characters.
struct Ask<'a> {
    matcher: Matcher<'a>,
    paths: Vec<&'a str>,
    utf8: bool,
    invert: bool,
    list: bool,
    count: bool,
    quiet: bool,
    /// What `-H` or `-h` asks for.
    names: Option<bool>,
    output: Output,
    /// The lines of a file in front of the piece that is searched.
    passed: usize,
    /// So many bytes of the answer are out.
    written: u64,
    /// A shell leaves a long answer to a program.
    short: bool,
}

impl<'a> Ask<'a> {
    fn new(args: &[&'a str], utf8: bool) -> Option<Self> {
        let (short, long, mut paths) = tree::words(args)?;
        let given = |c| short.iter().any(|&(flag, _)| flag == c);
        if short
            .iter()
            .any(|&(c, _)| !"nlciIvHFxeABChEGasqo".contains(c))
            || given('o') && short.iter().any(|(c, _)| "vxABC".contains(*c))
            || long.iter().any(|&word| word != "--color=never")
            || given('l') && given('c')
            || given('H') && given('h')
            || std::env::var_os("GREP_OPTIONS").is_some()
        {
            return None;
        }
        let syntax = short.iter().rev().find_map(|(c, _)| match c {
            'E' => Some(Syntax::Extended),
            'F' => Some(Syntax::Fixed),
            'G' => Some(Syntax::Basic),
            _ => None,
        });
        let syntax = syntax.unwrap_or(Syntax::Basic);
        let mut patterns: Vec<&str> = short
            .iter()
            .filter_map(|&(c, text)| (c == 'e').then_some(text))
            .collect();
        if patterns.is_empty() {
            if paths.is_empty() {
                return None;
            }
            patterns.push(paths.remove(0));
        }
        if patterns.iter().map(|p| p.len()).sum::<usize>() > 4096 {
            return None;
        }
        let bounds = if given('x') {
            Bounds::Line
        } else if given('o') {
            Bounds::Parts
        } else {
            Bounds::Open
        };
        Some(Self {
            matcher: Request::matcher(
                &patterns,
                syntax,
                given('i'),
                bounds,
                utf8.then_some(!long.is_empty()),
            )?,
            paths,
            utf8,
            invert: given('v'),
            list: given('l'),
            count: given('c'),
            quiet: given('q'),
            names: (given('H') || given('h')).then(|| given('H')),
            output: Output {
                text: Vec::new(),
                numbered: given('n'),
                before: tree::context(&short, 'B')?,
                after: tree::context(&short, 'A')?,
            },
            passed: 0,
            written: 0,
            short: false,
        })
    }

    /// Whether it chose a line. None for text that the tool itself has to read.
    fn search(&mut self, path: &str, named: bool, rows: &[u8]) -> Option<bool> {
        if memchr(0, rows).is_some()
            || self.utf8
                && self.matcher.parted().is_none()
                && !rows.is_ascii()
                && (self.matcher.doubtful(rows) || std::str::from_utf8(rows).is_err())
        {
            return None;
        }
        let limit = if self.list || self.quiet {
            1
        } else {
            usize::MAX
        };
        let find = |rows: &[u8]| self.matcher.find(rows);
        let chosen = choose(&find, rows, self.invert, limit);
        let name = named.then_some(path);
        if self.quiet {
        } else if self.list {
            if !chosen.is_empty() {
                writeln!(self.output.text, "{path}").ok()?;
            }
        } else if self.count {
            if let Some(name) = name {
                write!(self.output.text, "{name}:").ok()?;
            }
            writeln!(self.output.text, "{}", chosen.len()).ok()?;
        } else if let Some(lines) = self.matcher.parted() {
            let name = name.map(str::as_bytes);
            (self.output).parts(name, rows, &chosen, lines, self.passed)?;
        } else {
            self.output.file(name.map(str::as_bytes), rows, &chosen);
        }
        let sure = self.output.text.len() <= TOTAL_LIMIT && !self.matcher.failed();
        sure.then_some(!chosen.is_empty())
    }

    /// The same for the text of a large file, whose reader can leave early.
    fn pieces(
        &mut self,
        path: &str,
        named: bool,
        mut file: File,
        out: &mut impl Write,
    ) -> Option<io::Result<bool>> {
        // The caller of a worker gets everything at the end. A shell stops when it is too much.
        let block = match (crate::SESSION, crate::EMBEDDED) {
            (true, _) => usize::MAX,
            (_, true) => 1,
            _ => block(),
        };
        if self.short {
            self.matcher.parted()?.leave_after(PIECE / 4);
        }
        let one = self.list || self.quiet;
        let (mut rows, mut found, mut more) = (Vec::new(), false, true);
        while more && !(found && one) {
            let old = rows.len();
            rows.resize(old + PIECE, 0);
            let piece = file.read(&mut rows[old..]).ok()?;
            rows.truncate(old + piece);
            more = piece > 0;
            let end = match more {
                true => memrchr(b'\n', &rows[old..]).map_or(0, |i| old + i + 1),
                false => rows.len(),
            };
            if end == 0 {
                if rows.len() as u64 > PARTED {
                    return None;
                }
                continue;
            }
            found |= self.search(path, named, &rows[..end])?;
            if self.output.numbered {
                self.passed += memchr_iter(b'\n', &rows[..end]).count();
            }
            rows.drain(..end);
            let text = &mut self.output.text;
            let full = blocks(text.len(), block);
            if full > 0 {
                let done = out.write_all(&text[..full]).and_then(|()| out.flush());
                if let Err(e) = done {
                    return Some(Err(e));
                }
                self.written += full as u64;
                text.drain(..full);
            }
        }
        self.passed = 0;
        Some(Ok(found))
    }

    /// Searches one of the files. `target` is the one that takes the answer.
    fn file(
        &mut self,
        path: &Path,
        name: (&str, bool),
        target: &Metadata,
        out: &mut impl Write,
    ) -> Option<io::Result<bool>> {
        let (name, named) = name;
        let (mut file, meta) = files::sized(path.to_str()?, FILE_LIMIT)?;
        if (meta.dev(), meta.ino()) == (target.dev(), target.ino()) {
            return None;
        }
        let parted = self.matcher.parted().filter(|_| !self.count);
        // Nobody can leave a worker before the end, and there macOS grep is as fast for the others.
        let pieces = match crate::SESSION {
            true => meta.len() <= PARTED && parted.is_some_and(Lines::quick),
            false => parted.is_some(),
        };
        let most = if crate::SESSION { FILE_LIMIT } else { WHOLE };
        if pieces && meta.len() > most {
            return self.pieces(name, named, file, out);
        }
        if meta.len() > FILE_LIMIT {
            return None;
        }
        let mut rows = Vec::with_capacity(meta.len() as usize + 1);
        (&mut file)
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut rows)
            .ok()?;
        if rows.len() as u64 > FILE_LIMIT {
            return None;
        }
        self.search(name, named, &rows).map(Ok)
    }
}

/// The answer of macOS grep for `paths`, without the part of the first one that is out already.
/// It gets no earlier file: when one has grown since, its new lines would move all others.
fn rest(
    args: &[&str],
    names: bool,
    paths: &[&str],
    written: u64,
    out: &mut impl Write,
) -> io::Result<u8> {
    let mut grep = Command::new("/usr/bin/grep");
    grep.arg(if names { "-H" } else { "-h" }).args(args);
    let mut grep = grep.args(paths).stdout(Stdio::piped()).spawn()?;
    let mut done = Ok(0);
    if let Some(mut text) = grep.stdout.take() {
        done = io::copy(&mut (&mut text).take(written), &mut io::sink());
        done = done.and_then(|_| io::copy(&mut text, out));
    }
    if done.is_err() {
        // Nobody reads any more.
        let _ = grep.kill();
    }
    let code = grep.wait()?.code();
    done.map(|_| code.map_or(2, |code| code as u8))
}

/// Whether these words ask for parts of lines that JUtils finds without macOS. Only a shell asks.
#[allow(dead_code)]
pub(crate) fn quick(args: &[&str]) -> bool {
    Ask::new(args, true).is_some_and(|ask| ask.matcher.quick())
}

/// Searches files below `cwd`, or below the current folder when that is empty.
pub(crate) fn run(cwd: &Path, args: &[&str], utf8: bool, out: &mut impl Write) -> Outcome {
    within(cwd, args, utf8, false, out)
}

/// The same for a shell that leaves everything but a `short` answer to a program.
pub(crate) fn within(
    cwd: &Path,
    args: &[&str],
    utf8: bool,
    short: bool,
    out: &mut impl Write,
) -> Outcome {
    let mut ask = Ask::new(args, utf8)?;
    ask.short = short;
    let paths = std::mem::take(&mut ask.paths);
    if paths.is_empty() {
        return None;
    }
    // Neither tool searches the file that it writes.
    let target = io::stdout().as_fd().try_clone_to_owned().ok()?;
    let target = File::from(target).metadata().ok()?;
    let names = ask.names.unwrap_or(paths.len() > 1);
    let mut found = false;
    for (i, &path) in paths.iter().enumerate() {
        let start = ask.written + ask.output.text.len() as u64;
        let known = !path.is_empty() && !path.starts_with(['-', '+']);
        let file = || ask.file(&cwd.join(path), (path, names), &target, out);
        match known.then(file).flatten() {
            Some(Ok(hit)) => found |= hit,
            Some(Err(e)) => return Some(Err(e)),
            None if ask.written > 0 && !crate::EMBEDDED => {
                // The end of the earlier files can still wait.
                let waiting = start.saturating_sub(ask.written) as usize;
                let mut args = args.to_vec();
                args.retain(|arg| !paths.iter().any(|path| std::ptr::eq(*arg, *path)));
                let done = out.write_all(&ask.output.text[..waiting]).and_then(|()| {
                    let out_already = ask.written.saturating_sub(start);
                    rest(&args, names, &paths[i..], out_already, out)
                });
                return Some(done.map(|code| if found && code == 1 { 0 } else { code }));
            }
            None => return None,
        }
    }
    Some(out.write_all(&ask.output.text).map(|()| u8::from(!found)))
}

/// The first line of a 53 MB log came after a second, where macOS grep has it at once.
#[test]
fn a_large_file_is_left_to_macos_or_comes_in_pieces() {
    /// It leaves after the first block.
    struct Head(usize);
    impl Write for Head {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            match std::mem::replace(&mut self.0, bytes.len()) {
                0 => Ok(bytes.len()),
                _ => Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let row = "{\"id\":12345,\"value\":\"some words\"}\n";
    let rows = row.repeat(FILE_LIMIT as usize / row.len() + 1);
    let long = "x".repeat(24 * PIECE);
    let text = format!("{rows}{long} value {long}\n\u{e9}value\u{e9}\n");
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(text.as_bytes()).unwrap();
    let path = file.path().to_str().unwrap().to_owned();
    let run = |args: &[&str], out: &mut dyn Write| {
        let args = [args, &[&path]].concat();
        run(Path::new(""), &args, true, &mut Box::new(out))
    };
    let around = ["-onE", ".{0,3}(value|none).{0,2}"];
    // Only macOS knows how long the matches of these are.
    for options in [&["-oE", "\"id\":[0-9]+"][..], &["-oE", "[a-z]+"], &around] {
        let quick = options == around;
        if crate::EMBEDDED || crate::SESSION && !quick {
            let mut out = Vec::new();
            assert!(run(options, &mut out).is_none() && out.is_empty());
        } else if !crate::SESSION {
            let end = run(options, &mut Head(0)).unwrap();
            assert_eq!(end.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        }
    }
    if crate::EMBEDDED {
        return;
    }
    // At the end stands what nobody could know when the first lines came out.
    for end in ["", "last value", "value\n\0 value\nvalue\n"] {
        file.write_all(end.as_bytes()).unwrap();
        for options in [
            &around[..],
            &["-ohE", "value"],
            &["-olE", "value"],
            &["-onE", "[1-3]+|w"],
        ] {
            let mut grep = Command::new("/usr/bin/grep");
            grep.args(options).arg(&path).env("LC_ALL", "en_US.UTF-8");
            let want = grep.output().unwrap();
            let mut out = Vec::new();
            let Some(code) = run(options, &mut out) else {
                assert!(crate::SESSION && (end.contains('\0') || options[1].starts_with('[')));
                continue;
            };
            assert_eq!(Some(code.unwrap().into()), want.status.code());
            assert!(out == want.stdout, "{end:?} {options:?}");
        }
    }
}

/// The first match of a file with 1.4 MB came after 30 ms and not after 9, since all of it was read
/// before. A shell even found them all and then left the same work to a program.
#[test]
fn the_first_parts_of_lines_do_not_wait_for_the_end_of_a_smaller_file() {
    struct Shut;
    impl Write for Shut {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all("some value 12345\n".repeat(20_000).as_bytes())
        .unwrap();
    let path = file.path().to_str().unwrap().to_owned();
    let (args, mut out) = (["-oE", "[0-9]+", &path], Vec::new());
    if crate::EMBEDDED {
        assert!(within(Path::new(""), &args, true, true, &mut out).is_none());
    } else if !crate::SESSION {
        // Whoever reads that far leaves all of it to macOS grep.
        file.write_all(b"\0\n").unwrap();
        assert!(run(Path::new(""), &args, true, &mut Shut).unwrap().is_err());
    }
    // A few matches are no work for a shell.
    std::fs::write(&path, "some value\n".repeat(20_000) + "last 6\n").unwrap();
    let code = run(Path::new(""), &["-onE", "[0-9]+", &path], true, &mut out);
    assert_eq!((code.unwrap().unwrap(), &out[..]), (0, &b"20001:6\n"[..]));
}

/// macOS grep read all files again for the last one. A line that came to the first one in the
/// meantime moved the others, so some came twice.
#[test]
fn a_file_that_grows_does_not_move_the_lines_of_the_next_ones() {
    if crate::EMBEDDED || crate::SESSION {
        return;
    }
    /// The first file gets another line when lines of the second one come out.
    struct Grows<'a>(&'a str, &'a str, Vec<u8>);
    impl Write for Grows<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if memchr::memmem::find(bytes, self.1.as_bytes()).is_some() {
                let mut file = File::options().append(true).open(self.0)?;
                file.write_all(b"new value 1\n")?;
            }
            self.2.extend(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let folder = tempfile::tempdir().unwrap();
    let path = |name| folder.path().join(name).to_str().unwrap().to_owned();
    let (a, b, late, none) = (path("a"), path("b"), path("late"), path("none"));
    let rows = "some value 12345\n".repeat(FILE_LIMIT as usize / 17 + 1);
    std::fs::write(&b, &rows).unwrap();
    std::fs::write(&late, format!("{rows}\0 value\nvalue\n")).unwrap();
    std::fs::write(&none, "\0").unwrap();
    for (args, code) in [
        (vec!["-onE", "value.{2}", &a, &b, &late], 0),
        (vec!["-oE", "value.{2}", &a, "-h", &none], 0),
        (vec!["-oE", &a, "-e", "value.{2}", &b, "--", "-gone"], 2),
        (vec!["-oE", "--", "value.{2}", &a, "-gone", &b], 2),
    ] {
        std::fs::write(&a, &rows).unwrap();
        let grep = Command::new("/usr/bin/grep").args(&args).output().unwrap();
        assert_eq!(grep.status.code(), Some(code.into()), "{args:?}");
        let mut out = Grows(&a, &b, Vec::new());
        assert_eq!(
            run(Path::new(""), &args, true, &mut out).unwrap().unwrap(),
            code
        );
        assert!(out.2 == grep.stdout, "{args:?}");
    }
}

/// macOS grep takes minutes for the characters around a word in a file with such lines.
#[test]
fn the_text_around_a_word_in_a_long_line_is_found_here() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let row = "x".repeat(FILE_LIMIT as usize);
    write!(file, "{row}needle{row}\nneedle\n{row}").unwrap();
    let path = file.path().to_str().unwrap();
    let args = ["-n", "-o", r".\{250\}needle.\{2,250\}", path];
    let around = "x".repeat(250);
    for utf8 in [false, true] {
        let mut out = Vec::new();
        let code = run(Path::new(""), &args, utf8, &mut out);
        if crate::EMBEDDED {
            assert!(code.is_none(), "a shell would stand still");
            continue;
        }
        let code = code.unwrap().unwrap();
        assert_eq!((code, out.len()), (0, 2 + 250 + 6 + 250 + 1));
        assert_eq!(out, format!("1:{around}needle{around}\n").as_bytes());
    }
}

/// Searches the text that came before a pipe.
pub(crate) fn stream(args: &[&str], utf8: bool, rows: &[u8], out: &mut impl Write) -> Outcome {
    let mut ask = Ask::new(args, utf8)?;
    // An early end can stop the stage before with SIGPIPE.
    let early = (ask.list || ask.quiet) && rows.len() >= 4096;
    if early || !matches!(ask.paths[..], [] | ["-"]) {
        return None;
    }
    let named = ask.names == Some(true);
    let found = ask.search("(standard input)", named, rows)?;
    Some(out.write_all(&ask.output.text).map(|()| u8::from(!found)))
}
