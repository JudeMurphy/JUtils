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

/// Largest file held in memory as a whole. Larger files can use independent regions.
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
        self.file_after(name, rows, chosen, 0);
    }

    pub(crate) fn file_after(
        &mut self,
        name: Option<&[u8]>,
        rows: &[u8],
        chosen: &[(usize, usize)],
        mut number: usize,
    ) {
        let end = |at: usize| memchr(b'\n', &rows[at..]).map_or(rows.len(), |i| at + i);
        // The first line that is not printed yet, and how many lines are before it.
        let mut next = 0;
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

    /// Split only between disjoint context groups. Keep enough complete lines for a
    /// possible match in the next read. At least one omitted line guarantees that a
    /// later group needs the same separator it would get in a whole-file search.
    fn context_prefix(&self, rows: &[u8], hits: &[(usize, usize)]) -> Option<(usize, usize)> {
        let mut end = rows.len();
        for n in (0..=hits.len()).rev() {
            if end < rows.len() / 2 {
                break;
            }
            let start = if n == 0 { 0 } else { hits[n - 1].1 + 1 };
            let gap = &rows[start..end];
            if memchr_iter(b'\n', gap).count() > self.before + self.after {
                let cut = memchr_iter(b'\n', gap).rev().nth(self.before)?;
                return Some((start + cut + 1, n));
            }
            if n > 0 {
                end = hits[n - 1].0;
            }
        }
        None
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

impl Matcher<'_> {
    fn find_checked(&self, invert: bool, rows: &[u8]) -> Option<usize> {
        if invert && let Matcher::Lines(lines) = self {
            lines.find_inverted(rows)
        } else {
            self.find(rows)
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

// A count needs neither line starts nor an allocation per selected range.
// Jump to the next line after each hit, even if this one has many matches.
pub(crate) fn count(find: impl Fn(&[u8]) -> Option<usize>, rows: &[u8], invert: bool) -> usize {
    let (mut at, mut hits) = (0, 0);
    while at < rows.len()
        && let Some(i) = find(&rows[at..])
    {
        hits += 1;
        let hit = at + i;
        at = memchr(b'\n', &rows[hit..]).map_or(rows.len(), |n| hit + n + 1);
    }
    if invert {
        crate::records::records_in_chunk(rows) as usize - hits
    } else {
        hits
    }
}

#[test]
fn grep_count_matches_selection_without_materializing_rows() {
    for rows in [b"".as_slice(), b"\n\n", b"xx\ny\nxx\nx", b"x\n\ny\nz\n"] {
        for needle in [b'x', b'y', b'z'] {
            let find = |rows: &[u8]| memchr(needle, rows);
            for invert in [false, true] {
                let picked = choose(&find, rows, invert, usize::MAX);
                assert_eq!(count(find, rows, invert), picked.len());
            }
        }
    }
}

/// A search in files or in the text before a pipe. With `utf8` grep reads characters.
struct Ask<'a> {
    matcher: Matcher<'a>,
    paths: Vec<&'a str>,
    utf8: bool,
    invert: bool,
    list: bool,
    without: bool,
    count: bool,
    quiet: bool,
    /// Maximum number of selected lines per named file.
    maximum: Option<usize>,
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
            .any(|&(c, _)| !"nlLciIvHFxeABChEGasqom".contains(c))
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
        let without = given('L');
        if without
            && (crate::SESSION
                || crate::EMBEDDED
                || paths.is_empty()
                || paths.contains(&"-")
                || short.iter().any(|&(c, value)| {
                    "olcq".contains(c) || "ABC".contains(c) && files::number(value).is_none()
                }))
        {
            return None;
        }
        let maximum = if given('m') {
            // Never consume extra bytes from stdin or change where a pipe stops.
            if crate::SESSION
                || crate::EMBEDDED
                || paths.is_empty()
                || paths.contains(&"-")
                || short.iter().any(|&(c, value)| {
                    c == 'o' || "ABC".contains(c) && files::number(value).is_none()
                })
            {
                return None;
            }
            if given('q') && (given('c') || given('l')) {
                return None;
            }
            let mut limits = short.iter().filter(|(c, _)| *c == 'm');
            let text = limits.next()?.1;
            if limits.next().is_some() || text.starts_with('0') {
                return None;
            }
            Some(files::number(text)?)
        } else {
            None
        };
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
            list: given('l') || without,
            without,
            count: given('c'),
            quiet: given('q'),
            maximum,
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

    fn report_count(&mut self, name: Option<&[u8]>, n: usize) -> Option<bool> {
        if let Some(path) = name {
            self.output.text.extend_from_slice(path);
            self.output.text.push(b':');
        }
        writeln!(self.output.text, "{n}").ok()?;
        let sure = self.output.text.len() <= TOTAL_LIMIT && !self.matcher.failed();
        sure.then_some(n != 0)
    }

    /// Counts depend only on complete lines. No output is committed until every
    /// region validates, the matcher succeeds and the file is still unchanged.
    fn large_count(&self, file: &File, meta: &Metadata) -> Option<usize> {
        if crate::SESSION
            || crate::EMBEDDED
            || !self.count
            || self.quiet
            || self.matcher.parted().is_some()
            || meta.len() > i32::MAX as u64
        {
            return None;
        }
        let valid = crate::records::text_check(!self.utf8);
        let check = |rows: &[u8]| valid(rows) && (!self.utf8 || !self.matcher.doubtful(rows));
        let work = |rows: &[u8], _, _: &mut Vec<u8>| {
            let n = count(
                |rows| self.matcher.find_checked(self.invert, rows),
                rows,
                self.invert,
            );
            [n as u64, 0]
        };
        let [n, _] =
            crate::regions::run(file, meta, Some(&check), false, work, &mut io::sink())?.ok()?;
        Some(n as usize)
    }

    /// Read in order when we can stop at one match or a context window can
    /// cross a read boundary. Keep output private until the final input check.
    fn sequential(
        &mut self,
        mut file: &File,
        meta: &Metadata,
        name: Option<&[u8]>,
    ) -> Option<bool> {
        let valid = crate::records::text_check(!self.utf8);
        let mut rows = Vec::new();
        let mut left = meta.len() as usize;
        let mut number = 0;
        let mut found = false;
        let one = self.quiet || self.list;
        let mut remaining = self.maximum.unwrap_or(usize::MAX);
        let limited = self.maximum.is_some();
        let context = self.output.before != 0 || self.output.after != 0;
        let mut chunk = if one || limited { 64 << 10 } else { 512 << 10 };
        while left > 0 {
            let read = left.min(chunk);
            chunk = 512 << 10;
            if rows.len() + read > FILE_LIMIT as usize
                || (&mut file).take(read as u64).read_to_end(&mut rows).ok()? != read
            {
                return None;
            }
            left -= read;
            let end = if left == 0 {
                rows.len()
            } else if let Some(i) = memrchr(b'\n', &rows) {
                i + 1
            } else {
                continue;
            };
            let complete = &rows[..end];
            if !valid(complete) || self.utf8 && self.matcher.doubtful(complete) {
                return None;
            }
            // BSD grep probes the first 32 KiB for binary data, including
            // any unfinished line, even when this search stops early.
            if (one || limited) && memchr(0, &rows[end..]).is_some() {
                return None;
            }
            if one {
                let matched = if self.invert {
                    !choose(
                        &|data| self.matcher.find_checked(self.invert, data),
                        complete,
                        true,
                        1,
                    )
                    .is_empty()
                } else {
                    self.matcher.find(complete).is_some()
                };
                if matched {
                    found = true;
                    break;
                }
                rows.drain(..end);
                continue;
            }
            const LIMIT: usize = 1 << 16;
            let hits = choose(
                &|data| self.matcher.find_checked(self.invert, data),
                complete,
                self.invert,
                LIMIT.min(remaining),
            );
            if hits.len() == LIMIT || self.matcher.failed() {
                return None;
            }
            if self.count {
                remaining -= hits.len();
                if remaining == 0 {
                    break;
                }
                rows.drain(..end);
                continue;
            }
            let last = hits.len() == remaining;
            // Once the limit is reached, subsequent matches are ordinary
            // context. Keep the group until all its trailing lines are here.
            if last && left > 0 && self.output.after > 0 {
                let tail = &complete[hits.last()?.1 + 1..];
                if memchr_iter(b'\n', tail)
                    .nth(self.output.after - 1)
                    .is_none()
                {
                    continue;
                }
            }
            let (cut, n) = if !context || last || left == 0 {
                (end, hits.len())
            } else {
                self.output.context_prefix(complete, &hits)?
            };
            let prefix = &rows[..cut];
            if n > 0 {
                // Each source byte is printed at most once. Include room for names,
                // numbers, group separators and a possible missing final newline.
                let lines = 1 + self.output.before + self.output.after;
                let extra = name.map_or(0, |path| path.len() + 1)
                    + if self.output.numbered { 11 } else { 0 };
                if self.output.text.len() + cut + 1 + n * (3 + lines * extra) > TOTAL_LIMIT {
                    return None;
                }
                self.output.file_after(name, prefix, &hits[..n], number);
                found = true;
                if limited {
                    remaining -= n;
                    if remaining == 0 {
                        break;
                    }
                }
                // A full block must reach a reader before another long scan.
                if left > 0
                    && (limited || self.invert)
                    && blocks(self.output.text.len(), block()) > 0
                {
                    return None;
                }
            }
            if left > 0 && self.output.numbered {
                number += memchr_iter(b'\n', prefix).count();
            }
            rows.drain(..cut);
        }
        if self.matcher.failed() || !crate::diff::unchanged(file, meta) {
            return None;
        }
        if self.count {
            return self.report_count(name, self.maximum? - remaining);
        }
        Some(found)
    }

    /// Only complete matching lines can be rendered independently. Keep the result private
    /// until every region validates, including any earlier files in this invocation.
    fn large_lines(&mut self, file: &File, meta: &Metadata, name: Option<&[u8]>) -> Option<bool> {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        let numbered = self.output.numbered;
        if crate::SESSION
            || crate::EMBEDDED
            || self.matcher.parted().is_some()
            // Bound the read before a pipe gets its first bytes.
            || meta.len() > 64 << 20
        {
            return None;
        }
        if self.quiet || self.list || self.output.before != 0 || self.output.after != 0 {
            return self.sequential(file, meta, name);
        }
        let matcher = &self.matcher;
        let valid = crate::records::text_check(!self.utf8);
        // Bound both the hit offsets and the expansion from names and line numbers.
        // Staying below STAGED prevents the region reader from switching to streaming.
        let capacity = (TOTAL_LIMIT - self.output.text.len()).min(crate::regions::STAGED);
        // Inverted searches can select almost the entire input. Leave full
        // blocks to macOS so a pipe reader can stop the command early.
        let capacity = if self.invert {
            block().saturating_sub(self.output.text.len()).min(capacity)
        } else {
            capacity
        };
        let used = AtomicUsize::new(0);
        let check = |rows: &[u8]| {
            used.load(Relaxed) <= capacity && valid(rows) && (!self.utf8 || !matcher.doubtful(rows))
        };
        let overhead = name.map_or(0, |n| n.len() + 1) + if numbered { 11 } else { 0 };
        let work = |rows: &[u8], before, buf: &mut Vec<u8>| {
            const LIMIT: usize = 1 << 16;
            let hits = choose(
                &|data| self.matcher.find_checked(self.invert, data),
                rows,
                self.invert,
                LIMIT.min(capacity + 1),
            );
            let need = hits
                .iter()
                .map(|&(a, b)| b - a + 1 + overhead)
                .sum::<usize>();
            if hits.len() == LIMIT || used.fetch_add(need, Relaxed) + need > capacity {
                return [0, 1];
            }
            let mut part = Output {
                text: std::mem::take(buf),
                numbered,
                before: 0,
                after: 0,
            };
            part.file_after(name, rows, &hits, before as usize);
            *buf = part.text;
            [hits.len() as u64, 0]
        };
        let [hits, declined] = crate::regions::run(
            file,
            meta,
            Some(&check),
            numbered,
            work,
            &mut self.output.text,
        )?
        .ok()?;
        (declined == 0 && !matcher.failed()).then_some(hits > 0)
    }

    fn report_file(&mut self, path: &str, found: bool) -> Option<()> {
        // macOS -L changes which names are printed, not the match status.
        if self.list && !self.quiet && found != self.without {
            writeln!(self.output.text, "{path}").ok()?;
        }
        (self.output.text.len() <= TOTAL_LIMIT).then_some(())
    }

    /// Whether it chose a line. None for text that the tool itself has to read.
    fn search(&mut self, path: &str, named: bool, rows: &[u8]) -> Option<bool> {
        if memchr(0, rows).is_some()
            || self.utf8
                && self.matcher.parted().is_none()
                && !rows.is_ascii()
                && (self.matcher.doubtful(rows) || crate::records::from_utf8(rows).is_err())
        {
            return None;
        }
        let find = |rows: &[u8]| self.matcher.find_checked(self.invert, rows);
        if self.count && !self.quiet {
            let n = count(find, rows, self.invert);
            return self.report_count(named.then_some(path.as_bytes()), n);
        }
        let found = {
            let limit = if self.list || self.quiet {
                1
            } else {
                usize::MAX
            };
            let chosen = choose(&find, rows, self.invert, limit);
            let name = named.then_some(path.as_bytes());
            if self.quiet || self.list {
                self.report_file(path, !chosen.is_empty())?;
            } else if let Some(lines) = self.matcher.parted() {
                self.output.parts(name, rows, &chosen, lines, self.passed)?;
            } else {
                self.output.file(name, rows, &chosen);
            }
            !chosen.is_empty()
        };
        let sure = self.output.text.len() <= TOTAL_LIMIT && !self.matcher.failed();
        sure.then_some(found)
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
        stage: bool,
        target: &Metadata,
        out: &mut impl Write,
    ) -> Option<io::Result<bool>> {
        let (name, named) = name;
        let (mut file, meta) = files::sized(path.to_str()?, FILE_LIMIT)?;
        if (meta.dev(), meta.ino()) == (target.dev(), target.ino()) {
            return None;
        }
        if self.maximum.is_some() {
            if meta.len() > PARTED {
                return None;
            }
            let found = self.sequential(&file, &meta, named.then_some(name.as_bytes()))?;
            self.report_file(name, found)?;
            return Some(Ok(found));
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
            if self.count {
                let n = self.large_count(&file, &meta)?;
                return self
                    .report_count(named.then_some(name.as_bytes()), n)
                    .map(Ok);
            }
            if !stage || !self.quiet && !self.list && crate::recursive::is_dev_null(target) {
                return None;
            }
            let found = self.large_lines(&file, &meta, named.then_some(name.as_bytes()))?;
            self.report_file(name, found)?;
            return Some(Ok(found));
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
    // macOS checks later paths even after a quiet hit. A long list can
    // reach a pipe before the last file, so leave that to macOS grep.
    let stage = paths.len() == 1
        || !ask.list
        || paths.iter().map(|path| path.len() + 1).sum::<usize>() <= block();
    // Small files do not go through large_lines. A long list can fill a
    // block even when every input is tiny, before the last path is opened.
    if !stage && (ask.without || ask.maximum.is_some()) {
        return None;
    }
    let mut found = false;
    let inverted_lines = ask.invert && !ask.count && !ask.quiet && !ask.list;
    let batch = ((ask.maximum.is_some() || inverted_lines) && paths.len() > 1).then(block);
    for (i, &path) in paths.iter().enumerate() {
        // If macOS would already have written a block, let it deliver that
        // output before opening the next path. Nothing has been emitted yet.
        if batch.is_some_and(|size| blocks(ask.output.text.len(), size) > 0) {
            return None;
        }
        let start = ask.written + ask.output.text.len() as u64;
        let known = !path.is_empty() && !path.starts_with(['-', '+']);
        let file = || ask.file(&cwd.join(path), (path, names), stage, &target, out);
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

#[test]
fn a_match_limit_counts_complete_lines_and_stops_at_the_last_hit() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    let mut rows = b"log:\n".to_vec();
    rows.extend_from_slice(&b"normal message.\n".repeat(160000));
    // The first match crosses the second read. Two hits in it still count once.
    let at = 5 + 36863 * 16;
    rows[at..at + 15].copy_from_slice(b"error and error");
    rows[at + 16..at + 31].copy_from_slice(b"error is second");
    rows[at + 32..at + 47].copy_from_slice(b"error is third!");
    rows.push(0xff);
    std::fs::write(path, &rows).unwrap();
    let mut out = Vec::new();
    for options in [&["-nEm2"][..], &["-nE", "-m", "2"]] {
        let args = [options, &["error", path]].concat();
        let status = run(Path::new(""), &args, true, &mut out).unwrap().unwrap();
        assert_eq!(status, 0);
        assert_eq!(out, b"36865:error and error\n36866:error is second\n");
        out.clear();
    }
    for args in [
        &["-m4", "error", path][..],
        &["-m2", "error", "-"],
        &["-m2", "error", path, "-"],
        &["-m2", "-o", "error", path],
        &["-m0", "error", path],
    ] {
        assert!(run(Path::new(""), args, true, &mut out).is_none());
        assert!(out.is_empty());
    }
}

#[test]
fn matching_limits_restart_for_each_file_including_counts() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let other = tempfile::NamedTempFile::new().unwrap();
    let a = file.path().to_str().unwrap();
    let b = other.path().to_str().unwrap();
    std::fs::write(a, b"build\nerror: one\nerror: two\n").unwrap();
    std::fs::write(b, b"build\ndone\n").unwrap();
    for options in [
        &["-nm1"][..],
        &["-nm1", "-C1"],
        &["-hvm1", "-A1"],
        &["-cm1"],
        &["-cvm2"],
    ] {
        let args = [options, &["error", a, b, a]].concat();
        let mut out = Vec::new();
        let got = run(Path::new(""), &args, true, &mut out);
        if block() == 1 {
            assert!(got.is_none() && out.is_empty());
            continue;
        }
        let want = Command::new("/usr/bin/grep").args(args).output().unwrap();
        assert_eq!(want.status.code(), Some(got.unwrap().unwrap().into()));
        assert_eq!(out, want.stdout, "{options:?}");
    }
    // A missing later file or a full block of pending output must leave
    // the whole operation to macOS before any prefix becomes visible.
    let mut out = Vec::new();
    assert!(run(Path::new(""), &["-m1", "error", a, ""], true, &mut out).is_none());
    std::fs::write(a, "error".repeat(block())).unwrap();
    assert!(run(Path::new(""), &["-m1", "error", a, b], true, &mut out).is_none());
    assert!(out.is_empty());
}

#[test]
fn a_limit_preserves_context_and_marks_later_hits_as_neighbors() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    let mut rows = b"normal message.\n".repeat(160000);
    // The first two adjacent hits end at the first read boundary. The
    // next group begins just after another boundary and needs earlier lines.
    for i in [4094, 4095, 4096, 4097, 69632, 69633] {
        rows[i * 16..i * 16 + 6].copy_from_slice(b"error!");
    }
    std::fs::write(path, rows).unwrap();
    for (flags, needle) in [
        ("-nEm2", "^error"),
        ("-nvEm2", "^normal"),
        ("-nEm5", "^error"),
    ] {
        for side in ["-A2", "-B2", "-C2"] {
            let args = [flags, side, needle, path];
            let mut out = Vec::new();
            let got = run(Path::new(""), &args, true, &mut out);
            // On a terminal even one line must be visible before the next read.
            if flags == "-nEm5" && block() == 1 {
                assert!(got.is_none() && out.is_empty());
                continue;
            }
            let got = got.unwrap().unwrap();
            let want = Command::new("/usr/bin/grep").args(args).output().unwrap();
            assert_eq!(want.status.code(), Some(got.into()));
            assert_eq!(out, want.stdout, "{args:?}");
        }
    }
}

#[test]
fn limited_filters_leave_the_input_stream_to_grep() {
    for flags in ["-m1", "-nm1", "-cm1", "-lm1", "-qm1"] {
        let mut out = Vec::new();
        assert!(stream(&[flags, "hit"], true, b"hit1\nhit2\n", &mut out).is_none());
        assert!(out.is_empty());
    }
}

#[test]
fn quiet_and_list_find_a_whole_line_across_reads() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    let mut rows = vec![b'x'; (64 << 10) - 5];
    rows.extend_from_slice(b"\nerror: E0412\n");
    rows.extend_from_slice("module 東京\n".repeat(180000).as_bytes());
    let run =
        |flags, needle, out: &mut Vec<u8>| run(Path::new(""), &[flags, needle, path], true, out);
    std::fs::write(path, &rows).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        run("-qE", "^error: E[0-9]{4}", &mut out).unwrap().unwrap(),
        0
    );
    assert_eq!(run("-l", "missing", &mut out).unwrap().unwrap(), 1);
    assert!(out.is_empty());
    assert_eq!(run("-l", "^error", &mut out).unwrap().unwrap(), 0);
    assert_eq!(out, format!("{path}\n").as_bytes());
    out.clear();
    let mut list = vec!["-l", "^error"];
    list.extend(std::iter::repeat_n(path, block() / (path.len() + 1) + 2));
    assert!(self::run(Path::new(""), &list, true, &mut out).is_none());
    assert!(out.is_empty());
    rows.push(0xff);
    std::fs::write(path, &rows).unwrap();
    assert!(run("-l", "missing", &mut out).is_none());
    // The first match ends before the first read, but the unfinished line
    // still belongs to the binary probe.
    rows[..8].copy_from_slice(b"hit\nabc\0");
    rows[(64 << 10) - 5] = b'x';
    std::fs::write(path, &rows).unwrap();
    assert!(run("-Il", "^hit", &mut out).is_none());
    assert!(out.is_empty());
}

#[test]
fn listing_absence_keeps_greps_match_status() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    let path = log.path().to_str().unwrap();
    let mut data = b"normal\n".repeat(400000);
    data.extend_from_slice(b"error: last");
    std::fs::write(path, data).unwrap();
    for (flags, needle) in [
        ("-L", "missing"),
        ("-L", "error"),
        ("-Lm1", "error"),
        ("-lEm1", "^error"),
        ("-lm1", "missing"),
        ("-lv", "^normal"),
        ("-qv", "^normal"),
        ("-qm1", "error"),
    ] {
        let args = [flags, needle, path];
        let mut out = Vec::new();
        let got = run(Path::new(""), &args, true, &mut out).unwrap().unwrap();
        let want = Command::new("/usr/bin/grep").args(args).output().unwrap();
        assert_eq!(want.status.code(), Some(got.into()), "{flags} {needle}");
        assert_eq!(out, want.stdout, "{flags} {needle}");
    }
    let mut out = Vec::new();
    assert!(run(Path::new(""), &["-qm1", "error", path, ""], true, &mut out).is_none());
    std::fs::write(path, b"small\n").unwrap();
    let mut many = vec!["-L", "missing"];
    many.extend(std::iter::repeat_n(path, block() / (path.len() + 1) + 2));
    assert!(run(Path::new(""), &many, true, &mut out).is_none());
    assert!(out.is_empty());
}

#[test]
fn large_context_keeps_groups_whole_across_reads() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut rows = b"normal message.\n".repeat(180000);
    for i in [0, 32766, 32767, 32768, 32773, 32779, 65535, 65537, 131072] {
        rows[i * 16..i * 16 + 5].copy_from_slice(b"error");
    }
    rows.extend_from_slice(b"error: final");
    for flags in ["-nEC2", "-nEB4", "-EA5"] {
        let args = [flags, "^error", "log"];
        let mut whole = Ask::new(&args, true).unwrap();
        assert!(whole.search("log", true, &rows).unwrap());
        std::fs::write(file.path(), &rows).unwrap();
        let mut split = Ask::new(&args, true).unwrap();
        let input = File::open(file.path()).unwrap();
        let meta = input.metadata().unwrap();
        assert!(split.large_lines(&input, &meta, Some(b"log")).unwrap());
        assert_eq!(split.output.text, whole.output.text);
    }
}

#[test]
fn inverted_regions_omit_known_messages_and_hold_back_dense_output() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut rows = b"normal message.\n".repeat(180000);
    let run = |rows: &[u8], flags, pattern| {
        std::fs::write(file.path(), rows).unwrap();
        let args = [flags, pattern, "log"];
        let mut ask = Ask::new(&args, true).unwrap();
        let input = File::open(file.path()).unwrap();
        let meta = input.metadata().unwrap();
        let found = ask.large_lines(&input, &meta, None)?;
        Some((found, ask.output.text))
    };
    assert_eq!(run(&rows, "-nvE", "^normal"), Some((false, Vec::new())));
    for i in [0, 16383, 16384, 16389, 32768, 65537, 131072] {
        rows[i * 16..i * 16 + 5].copy_from_slice(b"error");
    }
    rows.extend_from_slice(b"error: final");
    if block() > 1 {
        for flags in ["-nvE", "-nvEC2"] {
            let args = [flags, "^normal", "log"];
            let mut whole = Ask::new(&args, true).unwrap();
            assert!(whole.search("log", false, &rows).unwrap());
            assert_eq!(
                run(&rows, flags, "^normal"),
                Some((true, whole.output.text))
            );
        }
    }
    assert!(run(&rows, "-nvE", "^error").is_none());
    for byte in [0xff, 0] {
        rows.push(byte);
        assert!(run(&rows, "-nvE", "^normal").is_none());
        rows.pop();
    }
}

#[test]
fn region_matches_number_whole_lines_and_hold_back_bad_text() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path();
    let mut data = vec![b'x'; (256 << 10) - 5];
    data.extend_from_slice(b"\nerror: E0412\n");
    data.extend_from_slice("module 東京\n".repeat(180000).as_bytes());
    data.extend_from_slice(b"error: E0001");
    let args = ["-nE", "^error: E[0-9]{4}", path.to_str().unwrap()];
    let run = |data: &[u8]| {
        std::fs::write(path, data).unwrap();
        let mut ask = Ask::new(&args, true).unwrap();
        let meta = file.as_file().metadata().unwrap();
        let found = ask.large_lines(file.as_file(), &meta, Some(b"log"))?;
        Some((found, ask.output.text))
    };
    let (found, output) = run(&data).unwrap();
    assert!(found);
    assert_eq!(output, b"log:2:error: E0412\nlog:180003:error: E0001\n");
    for byte in [0xff, 0] {
        data.push(byte);
        assert!(run(&data).is_none());
        data.pop();
    }
}

#[test]
fn large_count_spans_boundaries_and_defers_bad_text() {
    if crate::SESSION || crate::EMBEDDED {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    // The first diagnostic crosses a 256 KiB region boundary.
    let mut data = vec![b'x'; (256 << 10) - 5];
    data.extend_from_slice(b"\nerror: E0412\n");
    data.extend_from_slice(&"module 東京\n".repeat(180000).into_bytes());
    data.extend_from_slice(b"error: E0001");
    std::fs::write(path, &data).unwrap();
    let grep = |flag, query, out: &mut Vec<u8>| run(Path::new(""), &[flag, query, path], true, out);
    for (flag, query, want) in [
        ("-cE", "^error: E[0-9]{4}", "2\n"),
        ("-cvF", "error:", "180001\n"),
        ("-cF", "missing", "0\n"),
    ] {
        let mut out = Vec::new();
        let status = grep(flag, query, &mut out).unwrap().unwrap();
        assert_eq!(status, u8::from(want == "0\n"));
        assert_eq!(out, want.as_bytes());
    }
    for byte in [0xff, 0] {
        data.push(byte);
        std::fs::write(path, &data).unwrap();
        let mut out = Vec::new();
        assert!(grep("-cF", "error:", &mut out).is_none());
        assert!(out.is_empty());
        data.pop();
    }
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
