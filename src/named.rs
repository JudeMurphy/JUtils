//! Searches in named files with the answers of macOS grep.
//! None means that nothing was written and the tool itself has to answer.
use crate::files::{self, Outcome};
use crate::lines::{Bounds, Syntax};
use crate::tree::{self, Matcher, Request};
use memchr::{memchr, memchr_iter, memrchr};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    path::Path,
};

/// The tools read larger files as fast as this process does.
const FILE_LIMIT: u64 = 2 << 20;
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
}

impl<'a> Ask<'a> {
    fn new(args: &[&'a str], utf8: bool) -> Option<Self> {
        let (short, long, mut paths) = tree::words(args)?;
        let given = |c| short.iter().any(|&(flag, _)| flag == c);
        if short
            .iter()
            .any(|&(c, _)| !"nlciIvHFxeABChEGasq".contains(c))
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
        })
    }

    /// Whether it chose a line. None for text that the tool itself has to read.
    fn search(&mut self, path: &str, named: bool, rows: &[u8]) -> Option<bool> {
        if memchr(0, rows).is_some()
            || self.utf8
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
        } else {
            self.output.file(name.map(str::as_bytes), rows, &chosen);
        }
        (self.output.text.len() <= TOTAL_LIMIT).then_some(!chosen.is_empty())
    }
}

/// Searches files below `cwd`, or below the current folder when that is empty.
pub(crate) fn run(cwd: &Path, args: &[&str], utf8: bool, out: &mut impl Write) -> Outcome {
    let mut ask = Ask::new(args, utf8)?;
    let paths = std::mem::take(&mut ask.paths);
    if paths.is_empty() {
        return None;
    }
    // Neither tool searches the file that it writes.
    let target = io::stdout().as_fd().try_clone_to_owned().ok()?;
    let target = File::from(target).metadata().ok()?;
    let names = ask.names.unwrap_or(paths.len() > 1);
    let mut found = false;
    for path in paths {
        if path.is_empty() || path.starts_with(['-', '+']) {
            return None;
        }
        let (mut file, meta) = files::regular_info(cwd.join(path).to_str()?)?;
        if meta.len() > FILE_LIMIT || (meta.dev(), meta.ino()) == (target.dev(), target.ino()) {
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
        found |= ask.search(path, names, &rows)?;
    }
    Some(out.write_all(&ask.output.text).map(|()| u8::from(!found)))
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
