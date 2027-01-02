//! Folder searches with the answers of ripgrep, without starting it.
//! None means that nothing was written and ripgrep itself has to answer.
use crate::crowd::{OnCrash, THREADS, Turns};
use crate::files::Outcome;
use crate::held::{Held, Names};
use crate::lines::{Bounds, Look, Syntax};
use crate::named::{Output, choose};
use crate::rules::{Choice, Level, Present, Rules, kind};
use crate::tree::{Matcher, Request};
use memchr::{memchr, memrchr};
use regex::bytes::{Regex, RegexBuilder};
use std::{
    cell::{Cell, OnceCell},
    collections::VecDeque,
    ffi::{CStr, CString, OsStr},
    fs::File,
    io::{self, Read, Seek, Write},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, process::ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
    },
    thread::Scope,
    time::{Duration, Instant},
};

/// Larger files and answers go to ripgrep, which streams them.
const FILE_LIMIT: usize = crate::tree::RG_FILE_LIMIT;
pub(crate) const TOTAL_LIMIT: usize = 64 << 20;
/// ripgrep reads folders in pieces of this size and stops before the piece with a NUL.
const PIECE: usize = 64 << 10;
/// From this size on ripgrep's engine is worth its start.
const LARGE: usize = 1 << 20;
/// ripgrep writes pieces of this size. It does not look at what happens to the last one, which
/// it writes when its search is over.
pub(crate) const PRINTED: usize = 8 << 10;
/// Files that a thread takes at a time. Threads in one folder wait for each other.
const GROUP: usize = 128;
/// A thread keeps so many of them when others have nothing to do.
const PART: usize = 4;
/// More named files than this are read by several threads. With fewer they only wait for each other.
const MANY: usize = 128;
/// A shell gives up after so many bytes. It shows nothing before the end of a search, and
/// ripgrep shows the first lines of such a long one at once.
const SHELL_LIMIT: usize = 1 << 30;
/// What opening a file and reading a name cost, in bytes of this limit.
pub(crate) const FILE_COST: usize = 8 << 10;
const NAME_COST: usize = 1 << 10;
/// ripgrep comes about so far before somebody has read a few lines and left.
const AHEAD: usize = 1 << 20;

#[derive(Default)]
struct Ask<'a> {
    patterns: Vec<&'a str>,
    paths: Vec<&'a str>,
    globs: Rules,
    fixed: bool,
    fold: bool,
    word: bool,
    whole: bool,
    invert: bool,
    number: bool,
    list: bool,
    count: bool,
    /// Only the names of the files that would be searched.
    files: bool,
    hidden: bool,
    all: bool,
    names: Option<bool>,
    around: usize,
    before: Option<usize>,
    after: Option<usize>,
    threads: usize,
    sorted: bool,
    /// Without words about paths that are not there.
    silent: bool,
    /// Globs for the names of files of the chosen types.
    types: Vec<&'static str>,
    /// Folders are opened down to this level.
    depth: Option<usize>,
    /// Lines of one file.
    most: Option<usize>,
    /// The matches in place of their lines.
    only: bool,
}

/// Short options with a value.
const VALUES: &str = "egABCjtdm";

impl<'a> Ask<'a> {
    fn new(args: &[&'a str]) -> Option<Self> {
        let mut ask = Self::default();
        let mut config = std::env::var_os("RIPGREP_CONFIG_PATH").is_some();
        let mut unrestricted = 0;
        let mut rest = args.iter().copied();
        while let Some(word) = rest.next() {
            if word == "--" {
                ask.paths.extend(rest);
                break;
            }
            if let Some(long) = word.strip_prefix("--") {
                let (name, value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let letter = match name {
                    "regexp" => 'e',
                    "glob" => 'g',
                    "after-context" => 'A',
                    "before-context" => 'B',
                    "context" => 'C',
                    "threads" => 'j',
                    "type" => 't',
                    "max-depth" | "maxdepth" => 'd',
                    "max-count" => 'm',
                    "color" | "sort" => {
                        let value = value.or_else(|| rest.next())?;
                        // The order of the paths is always the sorted one.
                        if value != if name == "color" { "never" } else { "path" } {
                            return None;
                        }
                        ask.sorted |= name == "sort";
                        continue;
                    }
                    _ if value.is_some() => return None,
                    "line-number" => 'n',
                    "no-line-number" => 'N',
                    "files-with-matches" => 'l',
                    "count" => 'c',
                    "ignore-case" => 'i',
                    "case-sensitive" => 's',
                    "invert-match" => 'v',
                    "line-regexp" => 'x',
                    "word-regexp" => 'w',
                    "fixed-strings" => 'F',
                    "with-filename" => 'H',
                    "no-filename" => 'I',
                    "only-matching" => 'o',
                    "hidden" => '.',
                    "no-ignore" => {
                        ask.all = true;
                        continue;
                    }
                    "files" => {
                        ask.files = true;
                        continue;
                    }
                    "no-config" => {
                        config = false;
                        continue;
                    }
                    "no-heading" => continue,
                    "no-messages" => {
                        ask.silent = true;
                        continue;
                    }
                    _ => return None,
                };
                if VALUES.contains(letter) {
                    ask.value(letter, value.or_else(|| rest.next())?)?;
                } else {
                    ask.flag(letter)?;
                }
                continue;
            }
            let Some(flags) = word.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
                ask.paths.push(word);
                continue;
            };
            for (i, letter) in flags.char_indices() {
                if VALUES.contains(letter) {
                    let value = &flags[i + 1..];
                    let value = value.strip_prefix('=').unwrap_or(value);
                    let given = i + 1 < flags.len();
                    ask.value(letter, if given { value } else { rest.next()? })?;
                    break;
                }
                if letter == 'u' {
                    unrestricted += 1;
                    ask.all = true;
                    ask.hidden |= unrestricted == 2;
                    continue;
                }
                ask.flag(letter)?;
            }
        }
        if !ask.files && ask.patterns.is_empty() {
            if ask.paths.is_empty() {
                return None;
            }
            ask.patterns.push(ask.paths.remove(0));
        }
        let around = ask.around + ask.before.unwrap_or(0) + ask.after.unwrap_or(0) > 0;
        let odd = config
            || unrestricted > 2
            || ask.most.is_some_and(|most| most == 0 || around)
            || ask.only && (around || ask.count || ask.invert)
            || ask.list && ask.count
            || ask.word && ask.whole
            || ask.files && (ask.list || ask.count || !ask.patterns.is_empty())
            || ask.paths.iter().any(|path| path.is_empty() || *path == "-")
            || ask.patterns.iter().map(|p| p.len()).sum::<usize>() > 4096;
        (!odd).then_some(ask)
    }

    fn flag(&mut self, letter: char) -> Option<()> {
        match letter {
            'n' => self.number = true,
            'N' => self.number = false,
            'l' => self.list = true,
            'c' => self.count = true,
            'i' => self.fold = true,
            's' => self.fold = false,
            'v' => self.invert = true,
            'x' => self.whole = true,
            'w' => self.word = true,
            'F' => self.fixed = true,
            'H' => self.names = Some(true),
            'I' => self.names = Some(false),
            '.' => self.hidden = true,
            'o' => self.only = true,
            _ => return None,
        }
        Some(())
    }

    fn value(&mut self, letter: char, value: &'a str) -> Option<()> {
        let count = || value.parse().ok().filter(|&n: &usize| n <= 1 << 20);
        match letter {
            'e' => self.patterns.push(value),
            'g' => self.globs.add(value)?,
            'A' => self.after = Some(count()?),
            'B' => self.before = Some(count()?),
            'C' => self.around = count()?,
            't' => self.types.extend(kind(value)?),
            'd' => self.depth = Some(count()?),
            'm' => self.most = Some(count()?),
            // Only the status without a reader depends on the number of threads.
            _ => self.threads = count()?,
        }
        Some(())
    }
}

struct Judge<'a> {
    /// The fast way for plain text and for ASCII lines.
    matcher: Option<Matcher<'a>>,
    /// ripgrep's own engine for everything else.
    exact: OnceLock<Option<Regex>>,
    source: String,
    fold: bool,
}

impl<'a> Judge<'a> {
    fn new(ask: &Ask<'a>) -> Option<Self> {
        let (bounds, sides) = match (ask.word, ask.whole) {
            (true, _) => (Bounds::Word, [r"\b{start-half}", r"\b{end-half}"]),
            (_, true) => (Bounds::Line, ["^", "$"]),
            _ => (Bounds::Open, ["", ""]),
        };
        let (syntax, parts): (_, Vec<_>) = if ask.fixed {
            let escaped = ask.patterns.iter().map(|p| regex::escape(p));
            (Syntax::Fixed, escaped.collect())
        } else {
            let given = ask.patterns.iter().map(|&p| p.to_owned());
            (Syntax::Ripgrep, given.collect())
        };
        // The other case of such a letter can have other bytes, or be an ASCII letter.
        let plain = !ask.fold || ask.patterns.iter().all(|p| p.is_ascii());
        let judge = Self {
            matcher: plain
                .then(|| Request::matcher(&ask.patterns, syntax, ask.fold, bounds, None))
                .flatten(),
            exact: OnceLock::new(),
            source: format!("{}(?:(?:{})){}", sides[0], parts.join(")|(?:"), sides[1]),
            fold: ask.fold,
        };
        if judge.matcher.is_none() {
            // Line ends, the ends of the text and most flags mean something else in ripgrep.
            let odd = |p: &&str| {
                // `\x27` is an ordinary character.
                let plain = |rest: &str| {
                    let code = rest.get(..2).map(|two| u8::from_str_radix(two, 16));
                    matches!(code, Some(Ok(1..=9 | 11..=127)))
                };
                // `[^\n]` cannot leave its line. In other brackets it can mean the line end alone.
                let rest = p.replace(r"[^\n]", "");
                let safe = !rest.contains('[') && !p.contains(r"\[^\n]");
                let lines = if safe { &rest[..] } else { *p };
                let flags = p
                    .split("(?")
                    .skip(1)
                    .any(|rest| !rest.starts_with([':', 'i']));
                flags
                    || !p.split(r"\x").skip(1).all(plain)
                    || lines.contains(r"\n")
                    || ["\n", "\0", r"\u", r"\U", r"\A", r"\z"]
                        .iter()
                        .any(|s| p.contains(s))
            };
            if ask.patterns.iter().any(odd) {
                return None;
            }
            judge.exact()?;
        }
        Some(judge)
    }

    fn exact(&self) -> Option<&Regex> {
        let build = || {
            RegexBuilder::new(&self.source)
                .case_insensitive(self.fold)
                .multi_line(true)
                .build()
                .ok()
        };
        self.exact.get_or_init(build).as_ref()
    }

    fn lines(&self, rows: &[u8], invert: bool, limit: usize) -> Option<Vec<(usize, usize)>> {
        self.search(rows, invert, |find| choose(find, rows, invert, limit))
    }

    fn count(&self, rows: &[u8], invert: bool) -> Option<u64> {
        // Count each matching row once. No line starts or positions need storing.
        let hits = self.search(rows, invert, |find| {
            let sparse = |mut rest: &[u8]| {
                let mut hits = 0;
                while !rest.is_empty()
                    && let Some(i) = find(rest)
                {
                    hits += 1;
                    let Some(end) = memchr(b'\n', &rest[i..]) else {
                        break;
                    };
                    rest = &rest[i + end + 1..];
                }
                hits
            };
            if let Some(Matcher::Text(finder, false)) = &self.matcher
                && let [byte] = finder.needle()
            {
                // A dense header says little about the rest of a log.
                let mut rest = rows;
                let mut hits = 0;
                while rest.len() > PIECE {
                    let end = memrchr(b'\n', &rest[..PIECE])
                        .map(|i| i + 1)
                        .or_else(|| memchr(b'\n', &rest[PIECE..]).map(|i| PIECE + i + 1))
                        .unwrap_or(rest.len());
                    hits += count_block(&rest[..end], *byte, sparse);
                    rest = &rest[end..];
                }
                hits + count_block(rest, *byte, sparse)
            } else {
                sparse(rows)
            }
        })?;
        if invert {
            crate::records::records_in_chunk(rows).checked_sub(hits)
        } else {
            Some(hits)
        }
    }

    /// Only the positive search can skip selection when the literal is absent.
    fn search<T: Default>(
        &self,
        rows: &[u8],
        invert: bool,
        select: impl FnOnce(&dyn Fn(&[u8]) -> Option<usize>) -> T,
    ) -> Option<T> {
        let sure = match &self.matcher {
            Some(Matcher::Text(..) | Matcher::Choices(_)) => true,
            Some(Matcher::Lines(lines)) => {
                if !invert && !lines.possible(rows, self.fold) {
                    return Some(T::default());
                }
                rows.len() < LARGE
                    && (rows.is_ascii() || !lines.only_ascii && std::str::from_utf8(rows).is_ok())
            }
            None => false,
        };
        if sure && let Some(matcher) = &self.matcher {
            return Some(select(&|rows| matcher.find(rows)));
        }
        let exact = self.exact()?;
        let unclear = Cell::new(false);
        let find = |rows: &[u8]| {
            let mut look = Look::from(0);
            while let Some(piece) = look.next(rows) {
                let hit = exact.find(piece).map(|hit| hit.range());
                let start = hit.as_ref().map_or(piece.len(), |hit| {
                    memrchr(b'\n', &piece[..hit.start]).map_or(0, |i| i + 1)
                });
                let Some(hit) = hit.filter(|_| start < piece.len()) else {
                    look.at += piece.len();
                    continue;
                };
                let end = memchr(b'\n', &piece[start..]).map_or(piece.len(), |i| start + i);
                // Behind stray bytes at the start of a line the engine sees the line end before
                // them. ripgrep looks at such a line alone for some patterns and not for others.
                let stray = start > 0 && piece.get(start).is_some_and(|b| b & 0xc0 == 0x80);
                // A match that goes on in the next line does not count.
                if hit.end <= end && !stray || exact.is_match(&piece[start..end]) {
                    return Some(look.at + start);
                }
                if hit.end <= end {
                    unclear.set(true);
                    return None;
                }
                look = Look::from(look.at + end + 1);
            }
            None
        };
        let chosen = select(&find);
        (!unclear.get()).then_some(chosen)
    }
}

fn count_block(rows: &[u8], byte: u8, sparse: impl FnOnce(&[u8]) -> u64) -> u64 {
    if let Some(sample) = rows.get(..1024)
        && memchr::memchr_iter(byte, sample).count() >= 32
        && memchr::memchr_iter(b'\n', sample).count() >= 32
    {
        count_byte_lines(rows, byte)
    } else {
        sparse(rows)
    }
}

/// For frequent one-byte literals on short lines. The needle cannot be LF.
fn count_byte_lines(rows: &[u8], byte: u8) -> u64 {
    // Mark the high bit of each matching byte without carrying between bytes.
    let matches = |x: u64| {
        const LOW: u64 = 0x7f7f_7f7f_7f7f_7f7f;
        !(x | ((x & LOW) + LOW) | LOW)
    };
    let needle = u64::from_le_bytes([byte; 8]);
    let lf = u64::from_le_bytes([b'\n'; 8]);
    let (words, tail) = rows.as_chunks::<8>();
    let mut count = 0;
    let mut pending = false;
    for &word in words {
        let word = u64::from_le_bytes(word);
        let ends = matches(word ^ lf);
        let hits = matches(word ^ needle);
        // A hit starts a carry. More hits keep it set until LF takes it.
        let (sum, carry) = (!ends).overflowing_add(hits + u64::from(pending));
        count += u64::from((sum & ends).count_ones());
        pending = carry;
    }
    for &b in tail {
        if b == b'\n' {
            count += u64::from(pending);
            pending = false;
        } else {
            pending |= b == byte;
        }
    }
    count + u64::from(pending)
}

/// A match that can go on over line ends went to the last hit of the file, once for each line.
/// 26,000 lines took more than 20 s.
#[test]
fn a_match_over_line_ends_costs_no_more_than_its_line() {
    let ask = Ask::new(&["--no-config", "^[^#]*ERROR", "file"]).unwrap();
    let judge = Judge {
        matcher: None,
        ..Judge::new(&ask).unwrap()
    };
    let row = |i| {
        format!(
            "{i} {} a longer row of a log\n",
            if i % 20 == 0 { "ERROR" } else { "" }
        )
    };
    let rows: String = (0..8000).map(row).collect();
    let time = || {
        let start = Instant::now();
        assert_eq!(judge.count(rows.as_bytes(), false), Some(400));
        start.elapsed()
    };
    let limit = Duration::from_millis(if cfg!(debug_assertions) { 1000 } else { 100 });
    assert!((0..5).any(|_| time() < limit));
}

#[test]
fn a_line_matches_as_if_it_were_alone() {
    let mut random = rand_mt::Mt64::new(20261230);
    for pattern in [
        "^$", r"^\s*$", r"\s+b", "[^b]*a", "a$|^b", r"\Bb\b", r"a\s*", "(?:)",
    ] {
        let ask = Ask::new(&["--no-config", pattern, "file"]).unwrap();
        let judge = Judge {
            matcher: None,
            ..Judge::new(&ask).unwrap()
        };
        for size in (0..2000).step_by(41) {
            let rows: Vec<u8> = (0..size)
                .map(|_| b"ab  \n"[random.next_u64() as usize % 5])
                .collect();
            let mut at = 0;
            let mut want = Vec::new();
            for line in rows.split_inclusive(|&b| b == b'\n') {
                let text = line.strip_suffix(b"\n").unwrap_or(line);
                if judge.exact().unwrap().is_match(text) {
                    want.push((at, at + text.len()));
                }
                at += line.len();
            }
            let found = judge.lines(&rows, false, usize::MAX);
            assert_eq!(found, Some(want), "{pattern} {rows:?}");
        }
    }
}

#[test]
fn a_pattern_that_could_mean_the_line_end_is_left_to_ripgrep() {
    for (pattern, own) in [
        (r"a[^\n]*b", true),
        (r"\x27[^\n]+\x7f", true),
        (r"[^[^\n]]", false),
        (r"[^\][^\n]]", false),
        (r"[\s--[^\n]]", false),
        (r"\[^\n]", false),
        (r"a[^\n]\n", false),
        (r"\x0a", false),
        (r"\x{a}", false),
        (r"\x00", false),
        (r"\xff", false),
    ] {
        let ask = Ask::new(&["--no-config", pattern, "file"]).unwrap();
        assert_eq!(Judge::new(&ask).is_some(), own, "{pattern}");
    }
}

#[test]
fn a_word_behind_stray_bytes_at_the_start_of_a_line_is_left_to_ripgrep() {
    for (pattern, rows, want) in [
        ("error", &b"x\n\xa9error\n"[..], None),
        ("error", b"x\n\xa9 error\n", Some(vec![(2, 9)])),
        ("error", b"\xa9error\nerror\n", Some(vec![(7, 12)])),
        ("error", b"x\n\xc3\xa9error\n", Some(vec![])),
    ] {
        let ask = Ask::new(&["--no-config", "-w", pattern, "file"]).unwrap();
        let judge = Judge::new(&ask).unwrap();
        assert_eq!(judge.lines(rows, false, usize::MAX), want, "{rows:?}");
        assert_eq!(judge.count(rows, true).is_none(), want.is_none());
    }
}

#[test]
fn a_count_never_splits_a_long_line_between_dense_and_sparse_blocks() {
    let ask = Ask::new(&["--no-config", "-cF", "x", "file"]).unwrap();
    let judge = Judge::new(&ask).unwrap();
    let mut rows = b"xx\n".repeat(PIECE / 3);
    let dense = (rows.len() / 3) as u64;
    rows.extend_from_slice(b"x");
    rows.resize(rows.len() + PIECE, b'a');
    rows.extend_from_slice(b"x\nabsent\nx");
    assert_eq!(judge.count(&rows, false), Some(dense + 2));
    assert_eq!(judge.count(&rows, true), Some(1));
}

#[test]
fn byte_counts_cross_word_boundaries_and_include_an_open_line() {
    // All combinations of hits, non-hits and newlines in a word, with
    // and without an incoming match. The high bit must distinguish bytes.
    for mut code in 0..3usize.pow(8) {
        let mut text = [0xf8; 24];
        for b in &mut text[8..16] {
            *b = [b'x', b'\n', 0xf8][code % 3];
            code /= 3;
        }
        for len in 16..=24 {
            text[7] = if len % 2 == 0 { b'x' } else { b'\n' };
            text[16..].copy_from_slice(b".x\nxx\n.x");
            let rows = &text[..len];
            let expected = rows
                .split(|&b| b == b'\n')
                .filter(|s| s.contains(&b'x'))
                .count();
            assert_eq!(count_byte_lines(rows, b'x'), expected as u64, "{rows:?}");
        }
    }
}

/// A folder whose files are searched.
pub(crate) struct Folder {
    /// Null when the names were known without opening it.
    stream: *mut libc::DIR,
    /// Its path with a slash at the end, for a search that keeps what it reads.
    place: Vec<u8>,
    shown: Vec<u8>,
    root: usize,
}
// SAFETY: the stream is read by one thread before it is shared. Then only its descriptor counts.
unsafe impl Send for Folder {}
// SAFETY: see above.
unsafe impl Sync for Folder {}

impl Folder {
    pub(crate) fn open(name: &CStr, nofollow: i32, shown: Vec<u8>, root: usize) -> Option<Self> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | nofollow;
        Self::of(open(name, flags)?, shown, root)
    }

    /// This reads the first names.
    fn of(folder: File, shown: Vec<u8>, root: usize) -> Option<Self> {
        // SAFETY: the descriptor is a folder, the stream takes it over.
        let stream = unsafe { libc::fdopendir(folder.as_raw_fd()) };
        if stream.is_null() {
            return None;
        }
        std::mem::forget(folder);
        Some(Self {
            stream,
            place: Vec::new(),
            shown,
            root,
        })
    }

    fn names(&mut self) -> Option<Names> {
        let (mut all, mut rules) = (Vec::new(), Present::default());
        while let Some((name, kind)) = self.next()? {
            let bytes = name.to_bytes();
            if matches!(bytes, b"." | b"..") {
                continue;
            }
            rules.note(bytes);
            match kind {
                libc::DT_DIR | libc::DT_REG => {
                    all.push((name.to_owned(), kind == libc::DT_DIR));
                }
                libc::DT_UNKNOWN => return None,
                _ => {}
            }
        }
        Some(Names { all, rules })
    }

    pub(crate) fn next(&mut self) -> Option<Option<(&CStr, u8)>> {
        // SAFETY: errno distinguishes EOF. The borrow ends before the next readdir.
        unsafe {
            *libc::__error() = 0;
            let entry = libc::readdir(self.stream);
            if entry.is_null() {
                return (*libc::__error() == 0).then_some(None);
            }
            Some(Some((
                CStr::from_ptr((*entry).d_name.as_ptr()),
                (*entry).d_type,
            )))
        }
    }

    pub(crate) fn metadata(&self) -> Option<std::fs::Metadata> {
        // SAFETY: the stream keeps its descriptor. This value never closes it.
        let folder = unsafe { File::from_raw_fd(libc::dirfd(self.stream)) };
        std::mem::ManuallyDrop::new(folder).metadata().ok()
    }

    fn file(&self, name: &CStr) -> Option<File> {
        if self.stream.is_null() {
            let flags = libc::O_RDONLY | libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK;
            return open(&CString::new(self.path(name)).ok()?, flags);
        }
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: the stream is open for as long as this value lives.
        let fd = unsafe { libc::openat(libc::dirfd(self.stream), name.as_ptr(), flags) };
        // SAFETY: a new descriptor belongs to nobody else.
        (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })
    }

    fn path(&self, name: &CStr) -> Vec<u8> {
        [&self.place[..], name.to_bytes()].concat()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if !self.stream.is_null() {
            // SAFETY: opened by fdopendir and closed only here.
            unsafe { libc::closedir(self.stream) };
        }
    }
}

fn open(path: &CStr, flags: i32) -> Option<File> {
    // SAFETY: the path ends with NUL.
    let fd = unsafe { libc::open(path.as_ptr(), flags | libc::O_CLOEXEC) };
    // SAFETY: a new descriptor belongs to nobody else.
    (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })
}

enum Task {
    Folder {
        path: Vec<u8>,
        shown: Vec<u8>,
        level: Option<Arc<Level>>,
        root: usize,
        /// Levels of folders to open, with this one.
        deep: usize,
    },
    Files(Arc<Folder>, VecDeque<CString>),
    /// Files that the call names: their number in it, the name and the place.
    Named(VecDeque<(usize, String, PathBuf)>),
}

#[derive(Default)]
struct Queue {
    tasks: Vec<Task>,
    busy: usize,
    threads: usize,
}

/// A shell keeps its folder to itself and can send its output to another file.
pub(crate) struct Shell<'a> {
    pub(crate) cwd: &'a Path,
    /// Device and number of the file that takes the answer.
    pub(crate) target: Option<(u64, u64)>,
    /// Gets each piece of the answer from several threads, which may stop once it says so.
    pub(crate) enough: Option<&'a (dyn Fn(&[u8]) -> bool + Sync)>,
    pub(crate) end: Cell<End>,
    /// What ripgrep says on standard error.
    pub(crate) errors: Cell<String>,
}

/// How a search for a shell ended.
#[allow(dead_code)] // The standalone command does not ask.
#[derive(Clone, Copy, Default)]
pub(crate) struct End {
    /// Before it had seen everything.
    pub(crate) early: bool,
    pub(crate) threads: bool,
    /// The code of ripgrep when its reader leaves before it has all of the answer.
    pub(crate) unread: u8,
}

struct Found {
    root: usize,
    shown: Vec<u8>,
    text: Vec<u8>,
}

struct Search<'a> {
    ask: &'a Ask<'a>,
    judge: Option<Judge<'a>>,
    match_limit: usize,
    needed: Option<&'a (dyn Fn(&[u8]) -> bool + Sync)>,
    full: AtomicBool,
    /// How much a shell may still read.
    left: Option<AtomicIsize>,
    /// Something was left out, because nobody would read it.
    early: AtomicBool,
    /// A row did not fit into the buffer of ripgrep, which stays larger from then on.
    wide: AtomicBool,
    /// Rows count although there is a NUL behind them. How many depends on that buffer.
    late: AtomicBool,
    choice: Choice,
    names: bool,
    /// Device and number of the file that takes the answer.
    target: Option<(u64, u64)>,
    limit: usize,
    turns: Turns,
    queue: Mutex<Queue>,
    more: Condvar,
    /// Threads that will take the next tasks. They wait for one or have just been started.
    waiting: AtomicUsize,
    failed: AtomicBool,
    /// ripgrep explains itself when its filters leave nothing in the current folder.
    searched: AtomicBool,
    size: AtomicUsize,
    found: Mutex<Vec<Found>>,
    held: Option<Arc<Held>>,
}

impl<'a> Search<'a> {
    fn work<'s>(&'s self, scope: &'s Scope<'s, '_>, mut started: bool) {
        let _crash = OnCrash(|| {
            self.failed.store(true, Ordering::Relaxed);
            // Nobody is between a look at that and the wait now.
            drop(self.queue.lock());
            self.more.notify_all();
        });
        let mut found = Vec::new();
        let mut buffer = Vec::new();
        while let Some(task) = self.next(std::mem::take(&mut started)) {
            let done = match task {
                Task::Folder {
                    path,
                    shown,
                    level,
                    root,
                    deep,
                } => self.folder(scope, path, shown, level, (root, deep), &mut found),
                Task::Files(folder, mut names) => loop {
                    self.share(scope, &mut names, |half| Task::Files(folder.clone(), half));
                    let Some(name) = names.pop_front() else {
                        break Some(());
                    };
                    let done = self.member(&folder, &name, &mut buffer, &mut found);
                    if done.is_none() {
                        break None;
                    }
                },
                Task::Named(mut files) => loop {
                    self.share(scope, &mut files, Task::Named);
                    let Some((root, name, place)) = files.pop_front() else {
                        break Some(());
                    };
                    let done = self.named((root, &name, &place), &mut buffer, &mut found);
                    if done.is_none() {
                        break None;
                    }
                },
            };
            if done.is_none() {
                self.failed.store(true, Ordering::Relaxed);
            }
            let over = done.is_none() || self.enough();
            let mut queue = self.queue.lock().unwrap();
            queue.busy -= 1;
            if queue.busy == 0 && queue.tasks.is_empty() || over {
                self.more.notify_all();
            }
        }
        self.found.lock().unwrap().append(&mut found);
    }

    fn next(&self, started: bool) -> Option<Task> {
        let mut queue = self.queue.lock().unwrap();
        self.waiting.fetch_sub(started.into(), Ordering::Relaxed);
        loop {
            if self.failed.load(Ordering::Relaxed) {
                return None;
            }
            if queue.threads > self.limit() {
                queue.threads -= 1;
                // This thread can have been called for a task.
                self.more.notify_one();
                return None;
            }
            if let Some(task) = queue.tasks.pop() {
                if self.enough() {
                    self.early.store(true, Ordering::Relaxed);
                    return None;
                }
                queue.busy += 1;
                return Some(task);
            }
            if queue.busy == 0 {
                return None;
            }
            self.waiting.fetch_add(1, Ordering::Relaxed);
            queue = self.more.wait(queue).unwrap();
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn give<'s>(&'s self, scope: &'s Scope<'s, '_>, tasks: Vec<Task>) {
        let mut queue = self.queue.lock().unwrap();
        queue.tasks.extend(tasks);
        let free = queue.tasks.len().saturating_sub(1);
        for _ in 0..free.min(self.waiting.load(Ordering::Relaxed)) {
            self.more.notify_one();
        }
        // This thread takes one itself.
        self.start(scope, &mut queue, 1);
    }

    /// Whoever has nothing to do gets half of the files that this thread has left. Next to a crowd
    /// a file takes milliseconds, and the others waited for the last thread as long as they had
    /// searched.
    fn share<'s, T>(
        &'s self,
        scope: &'s Scope<'s, '_>,
        files: &mut VecDeque<T>,
        task: impl FnOnce(VecDeque<T>) -> Task,
    ) {
        if self.waiting.load(Ordering::Relaxed) == 0 && self.turns.more() == 0 {
            return;
        }
        let mut queue = self.queue.lock().unwrap();
        let waiting = self.waiting.load(Ordering::Relaxed);
        let free = waiting + self.limit().saturating_sub(queue.threads);
        if files.len() >= 2 * PART && queue.tasks.len() < free {
            let half = files.split_off(files.len().div_ceil(2));
            queue.tasks.push(task(half));
            self.more.notify_one();
        }
        self.start(scope, &mut queue, 0);
    }

    /// Starts threads for the tasks that nobody waits for, except for `own` of them.
    fn start<'s>(&'s self, scope: &'s Scope<'s, '_>, queue: &mut Queue, own: usize) {
        let waiting = self.waiting.load(Ordering::Relaxed);
        let free = queue.tasks.len().saturating_sub(own + waiting);
        for _ in 0..free.min(self.limit().saturating_sub(queue.threads)) {
            let thread = std::thread::Builder::new();
            let work = || self.work(scope, true);
            if thread.spawn_scoped(scope, work).is_err() {
                break;
            }
            queue.threads += 1;
            self.waiting.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// How many threads there may be now.
    fn limit(&self) -> usize {
        match self.limit {
            1 => 1,
            limit => limit + self.turns.more(),
        }
    }

    /// Both paths end with a slash, the shown one can be empty.
    fn folder<'s>(
        &'s self,
        scope: &'s Scope<'s, '_>,
        mut path: Vec<u8>,
        mut shown: Vec<u8>,
        level: Option<Arc<Level>>,
        (root, deep): (usize, usize),
        found: &mut Vec<Found>,
    ) -> Option<()> {
        let name = CString::new(&path[..path.len().max(2) - 1]).ok()?;
        let held = self.held.as_deref();
        let known = held.and_then(|held| held.folder(name.to_bytes()));
        let (folder, names) = if let Some(names) = known {
            let folder = Folder {
                stream: std::ptr::null_mut(),
                place: path.clone(),
                shown: shown.clone(),
                root,
            };
            (folder, Names::clone(&names))
        } else {
            let turn = self.turns.take();
            let folder = open(&name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW)?;
            let stamp = held.and_then(|held| held.stamp(name.to_bytes(), &folder));
            let mut folder = Folder::of(folder, shown.clone(), root)?;
            #[cfg(test)]
            meanwhile(held, &path);
            let names = folder.names()?;
            drop(turn);
            if let Some(held) = held {
                held.keep_folder(name.to_bytes(), stamp, &names);
                folder.place.clone_from(&path);
            }
            (folder, names)
        };
        let entries = names.all;
        self.spend(NAME_COST * entries.len())?;
        let level = if self.ask.all {
            None
        } else {
            let place = Path::new(OsStr::from_bytes(&path));
            Some(Level::below(level, place, names.rules)?)
        };
        let (long, short) = (path.len(), shown.len());
        let mut names = Vec::new();
        let mut tasks = Vec::new();
        for (name, inner) in entries {
            path.extend_from_slice(name.to_bytes());
            shown.extend_from_slice(name.to_bytes());
            let near = !inner || deep > 1;
            if near && self.choice.wants(level.as_deref(), &path, &shown, inner) {
                if crate::EMBEDDED && crate::files::privacy::component(name.to_bytes()) {
                    return None;
                }
                if inner {
                    path.push(b'/');
                    shown.push(b'/');
                    tasks.push(Task::Folder {
                        path: path.clone(),
                        shown: shown.clone(),
                        level: level.clone(),
                        root,
                        deep: deep - 1,
                    });
                } else if self.ask.files {
                    self.keep(root, shown.clone(), Vec::new(), found)?;
                } else {
                    self.searched.store(true, Ordering::Relaxed);
                    names.push(name);
                }
            }
            path.truncate(long);
            shown.truncate(short);
        }
        self.spend(FILE_COST * names.len())?;
        let folder = Arc::new(folder);
        while !names.is_empty() {
            let rest = names.split_off(names.len().min(GROUP));
            tasks.push(Task::Files(folder.clone(), names.into()));
            names = rest;
        }
        self.give(scope, tasks);
        Some(())
    }

    fn member(
        &self,
        folder: &Folder,
        name: &CStr,
        buffer: &mut Vec<u8>,
        found: &mut Vec<Found>,
    ) -> Option<()> {
        if self.enough() {
            self.early.store(true, Ordering::Relaxed);
            return Some(());
        }
        #[cfg(test)]
        meet(name, &self.waiting, self.turns.more());
        let held = self.held.as_deref();
        let path = held.map_or_else(Vec::new, |_| folder.path(name));
        let known = held.and_then(|held| held.file(&path));
        let rows = if let Some(rows) = &known {
            &rows[..]
        } else {
            let mut turn = self.turns.take();
            let mut file = folder.file(name)?;
            if self.is_target(&file)? {
                return Some(());
            }
            let stamp = held.and_then(|held| held.stamp(&path, &file));
            let (mut size, more) = first_piece(&mut file, buffer)?;
            if let Some(meta) = more {
                if held.is_none()
                    && meta.len() >= crate::regions::MIN
                    && meta.is_file()
                    && !self.ask.invert
                    && !self.ask.list
                    && !self.ask.only
                    && self.match_limit == usize::MAX
                    && self.before() + self.after() == 0
                    && let Some(matcher @ Matcher::Text(finder, _)) = &self.judge.as_ref()?.matcher
                    && (!self.ask.count || finder.needle().len() > 1)
                    && !buffer.starts_with(b"\xff\xfe")
                    && !buffer.starts_with(b"\xfe\xff")
                {
                    // File opens take turns under load. Don't hold a turn through a long scan.
                    drop(turn.take());
                    let shown = [&folder.shown[..], name.to_bytes()].concat();
                    let name = self.names.then_some(shown.as_slice());
                    let mut input = (&buffer[..size]).chain((&file).take(meta.len() - size as u64));
                    if let Some(text) = stream_lines(
                        &mut input,
                        matcher,
                        name,
                        self.ask.number,
                        self.ask.count,
                        &self.wide,
                    )? {
                        if input.get_ref().1.limit() != 0 || !crate::diff::unchanged(&file, &meta) {
                            return None;
                        }
                        self.turns.note(meta.len() as usize);
                        self.spend(meta.len() as usize)?;
                        if !text.is_empty() {
                            self.keep(folder.root, shown, text, found)?;
                        }
                        return Some(());
                    }
                    // Reuse the binary warning and original read limits on a late NUL.
                    file.seek(std::io::SeekFrom::Start(size as u64)).ok()?;
                }
                size = read_rest(&mut file, buffer, size)?;
            }
            #[cfg(test)]
            meanwhile(held, &path);
            drop(file);
            drop(turn);
            self.turns.note(size);
            if let Some(held) = held {
                held.keep_file(&path, stamp, &buffer[..size]);
            }
            &buffer[..size]
        };
        self.spend(rows.len())?;
        let shown = || [&folder.shown[..], name.to_bytes()].concat();
        if let Some(text) = self.text(rows, &shown, false)? {
            self.keep(folder.root, shown(), text, found)?;
        }
        Some(())
    }

    /// A file that the call names. It can be behind a link.
    fn named(
        &self,
        (root, path, place): (usize, &str, &Path),
        buffer: &mut Vec<u8>,
        found: &mut Vec<Found>,
    ) -> Option<()> {
        if self.enough() {
            self.early.store(true, Ordering::Relaxed);
            return Some(());
        }
        let shown = || path.as_bytes().to_vec();
        if self.ask.files {
            return self.keep(root, shown(), Vec::new(), found);
        }
        // The shell leaves private files to ripgrep, also those below a link with another name.
        if crate::EMBEDDED {
            let real = crate::paths::physical(place)?;
            if crate::files::privacy::private(real.to_str()?) {
                return None;
            }
        }
        // One thread has a few files at most. Then nobody waits for this one.
        let turn = (self.limit > 1).then(|| self.turns.take());
        let (mut file, meta) = crate::files::regular_info(place.to_str()?)?;
        if self.is_target(&file)? {
            return None;
        }
        let text = if self.ask.count
            && (crate::regions::MIN..=FILE_LIMIT as u64).contains(&meta.len())
            && matches!(self.judge.as_ref()?.matcher, Some(Matcher::Text(..)))
        {
            drop(turn);
            self.wide.store(true, Ordering::Relaxed);
            self.count_file(&file, &meta)?
        } else {
            let size = read(&mut file, buffer)?;
            drop((file, turn));
            if self.limit > 1 {
                self.turns.note(size);
                self.spend(size + FILE_COST)?;
            }
            self.text(&buffer[..size], &shown, true)?
        };
        match text {
            Some(text) => self.keep(root, shown(), text, found),
            None => Some(()),
        }
    }

    fn spend(&self, cost: usize) -> Option<()> {
        let left = |left: &AtomicIsize| left.fetch_sub(cost as isize, Ordering::Relaxed) > 0;
        self.left.as_ref().is_none_or(left).then_some(())
    }

    /// Once this is true it stays true.
    fn enough(&self) -> bool {
        let left = |left: &AtomicIsize| left.load(Ordering::Relaxed);
        self.full.load(Ordering::Relaxed)
            && self.left.as_ref().map_or(0, left) <= (SHELL_LIMIT - AHEAD) as isize
    }

    fn is_target(&self, file: &File) -> Option<bool> {
        let Some(target) = self.target else {
            return Some(false);
        };
        let meta = file.metadata().ok()?;
        Some((meta.dev(), meta.ino()) == target)
    }

    fn keep(
        &self,
        root: usize,
        shown: Vec<u8>,
        text: Vec<u8>,
        found: &mut Vec<Found>,
    ) -> Option<()> {
        if let Some(enough) = self.needed
            && !self.full.load(Ordering::Relaxed)
        {
            // As it is written at the end.
            let full = if self.ask.list || self.ask.files {
                enough(&[&shown[..], b"\n"].concat())
            } else if self.ask.count && self.names {
                enough(&[&shown[..], b":", &text].concat())
            } else {
                enough(&text)
            };
            self.full.fetch_or(full, Ordering::Relaxed);
        }
        let size = shown.len() + text.len();
        let before = self.size.fetch_add(size, Ordering::Relaxed);
        found.push(Found { root, shown, text });
        (before + size <= TOTAL_LIMIT).then_some(())
    }

    fn count_file(&self, file: &File, meta: &std::fs::Metadata) -> Option<Option<Vec<u8>>> {
        let judge = self.judge.as_ref()?;
        let mut input = file.take(meta.len());
        let mut first = true;
        let mut count = 0;
        // Only the first chunk can start with a byte order mark. A later NUL
        // must still send the entire search to ripgrep before we print anything.
        let valid = crate::records::scan_chunks(&mut input, false, |mut rows| {
            if first {
                first = false;
                if rows.starts_with(b"\xff\xfe") || rows.starts_with(b"\xfe\xff") {
                    return Ok(false);
                }
                rows = rows.strip_prefix(b"\xef\xbb\xbf").unwrap_or(rows);
            }
            if memchr(0, rows).is_some() {
                return Ok(false);
            }
            let Some(n) = judge.count(rows, self.ask.invert) else {
                return Ok(false);
            };
            count += n;
            Ok(true)
        })
        .ok()?;
        if !valid || input.limit() != 0 || !crate::diff::unchanged(file, meta) {
            return None;
        }
        Some(self.counted(count))
    }

    fn counted(&self, n: u64) -> Option<Vec<u8>> {
        let n = self.ask.most.map_or(n, |most| n.min(most as u64));
        (n > 0).then(|| format!("{n}\n").into_bytes())
    }

    /// The answer for one file, or nothing when no line was chosen.
    fn text(
        &self,
        rows: &[u8],
        shown: &dyn Fn() -> Vec<u8>,
        given: bool,
    ) -> Option<Option<Vec<u8>>> {
        let judge = self.judge.as_ref()?;
        // Text in two bytes per character is translated by ripgrep.
        if rows.starts_with(b"\xff\xfe") || rows.starts_with(b"\xfe\xff") {
            return None;
        }
        let mark = rows.starts_with(b"\xef\xbb\xbf");
        let mut rows = if mark { &rows[3..] } else { rows };
        let mut warning = None;
        if let Some(nul) = memchr(0, rows) {
            if given {
                return None;
            }
            // The rows around a hit stay in the buffer of ripgrep, so its pieces end elsewhere.
            if nul >= PIECE && self.before() + self.after() > 0 {
                return None;
            }
            // Only whole lines of the pieces before the one with the NUL are searched.
            // The first three bytes are a piece if a line ends there and they are no mark.
            let mut whole = match memrchr(b'\n', &rows[..rows.len().min(3)]) {
                Some(end) if nul > 2 && !mark => end + 1,
                _ => 0,
            };
            while whole + PIECE <= nul {
                self.late.store(true, Ordering::Relaxed);
                whole += memrchr(b'\n', &rows[whole..whole + PIECE]).map(|i| i + 1)?;
            }
            rows = &rows[..whole];
            let most = self.ask.most.is_some();
            if self.ask.count && !most || judge.lines(rows, self.ask.invert, 1)?.is_empty() {
                return Some(None);
            }
            if self.ask.list && !self.ask.invert {
                return Some(Some(Vec::new()));
            }
            // With such a limit ripgrep may not come to the NUL.
            if mark || self.ask.list || self.before() + self.after() > 0 || most || self.ask.only {
                return None;
            }
            warning = Some(nul);
        } else if has_long_row(rows) {
            self.wide.store(true, Ordering::Relaxed);
        }
        let ask = self.ask;
        if ask.count {
            let n = judge.count(rows, ask.invert)?;
            return Some(self.counted(n));
        }
        let chosen = judge.lines(rows, ask.invert, self.match_limit)?;
        if chosen.is_empty() {
            return Some(None);
        }
        if ask.list {
            return Some(Some(Vec::new()));
        }
        let shown = shown();
        let name = self.names.then_some(&shown[..]);
        if ask.only {
            return Some(Some(self.matches(rows, &chosen, name)?));
        }
        let mut output = Output {
            text: Vec::new(),
            numbered: ask.number,
            before: self.before(),
            after: self.after(),
        };
        output.file(name, rows, &chosen);
        if let Some(nul) = warning {
            if let Some(name) = name {
                output.text.extend_from_slice(name);
                output.text.extend_from_slice(b": ");
            }
            let note = "WARNING: stopped searching binary file after match";
            writeln!(
                output.text,
                "{note} (found \"\\0\" byte around offset {nul})"
            )
            .ok()?;
        }
        Some(Some(output.text))
    }

    /// Each match on a line of its own.
    fn matches(
        &self,
        rows: &[u8],
        chosen: &[(usize, usize)],
        name: Option<&[u8]>,
    ) -> Option<Vec<u8>> {
        let exact = self.judge.as_ref()?.exact()?;
        let mut text = Vec::new();
        let (mut number, mut at) = (1, 0);
        for &(start, end) in chosen {
            number += memchr::memchr_iter(b'\n', &rows[at..start]).count();
            at = start;
            let mut from = start;
            while let Some(hit) = exact.find_at(&rows[..end], from) {
                // ripgrep has its own way with empty ones.
                if hit.is_empty() {
                    return None;
                }
                if let Some(name) = name {
                    text.extend_from_slice(name);
                    text.push(b':');
                }
                if self.ask.number {
                    write!(text, "{number}:").ok()?;
                }
                text.extend_from_slice(hit.as_bytes());
                text.push(b'\n');
                from = hit.end();
            }
        }
        Some(text)
    }

    fn before(&self) -> usize {
        self.ask.before.unwrap_or(self.ask.around)
    }
    fn after(&self) -> usize {
        self.ask.after.unwrap_or(self.ask.around)
    }
}

/// Whether a row has the length of a piece without its line end.
fn has_long_row(rows: &[u8]) -> bool {
    let mut at = 0;
    while let Some(piece) = rows.get(at..at + PIECE) {
        match memrchr(b'\n', piece) {
            Some(end) => at += end + 1,
            None => return true,
        }
    }
    false
}

/// Stream complete lines for unbounded literal searches without context.
/// Discard tentative output on a late NUL and let the buffered reader decide.
fn stream_lines(
    input: impl Read,
    matcher: &Matcher,
    name: Option<&[u8]>,
    numbered: bool,
    count: bool,
    wide: &AtomicBool,
) -> Option<Option<Vec<u8>>> {
    let mut long = false;
    let mut hits = 0;
    let mut out = Output {
        text: Vec::new(),
        numbered,
        before: 0,
        after: 0,
    };
    let mut first = true;
    let mut before = 0;
    let valid = crate::records::scan_chunks(input, false, |mut rows| {
        if first {
            first = false;
            rows = rows.strip_prefix(b"\xef\xbb\xbf").unwrap_or(rows);
        }
        if memchr(0, rows).is_some() {
            return Ok(false);
        }
        long |= has_long_row(rows);
        if count {
            hits += crate::named::count(|rows| matcher.find(rows), rows, false);
            return Ok(true);
        }
        let chosen = choose(&|rows| matcher.find(rows), rows, false, usize::MAX);
        out.file_after(name, rows, &chosen, before);
        if numbered {
            before += crate::files::vector::newlines(rows) as usize;
        }
        Ok(out.text.len() <= TOTAL_LIMIT)
    })
    .ok()?;
    if valid && long {
        wide.store(true, Ordering::Relaxed);
    }
    if hits > 0 {
        writeln!(out.text, "{hits}").ok()?;
    }
    Some(valid.then_some(out.text))
}

fn first_piece(
    file: &mut File,
    buffer: &mut Vec<u8>,
) -> Option<(usize, Option<std::fs::Metadata>)> {
    if buffer.len() < PIECE {
        buffer.resize(PIECE, 0);
    }
    let size = file.read(&mut buffer[..PIECE]).ok()?;
    if size < PIECE || memchr(0, &buffer[..size]).is_some() {
        return Some((size, None));
    }
    let meta = file.metadata().ok()?;
    (meta.len() <= FILE_LIMIT as u64).then_some((size, Some(meta)))
}

/// Reads a file, or its start with the first NUL. ripgrep does not go on behind that either.
fn read(file: &mut File, buffer: &mut Vec<u8>) -> Option<usize> {
    let (size, more) = first_piece(file, buffer)?;
    if more.is_none() {
        return Some(size);
    }
    read_rest(file, buffer, size)
}

fn read_rest(file: &mut File, buffer: &mut Vec<u8>, mut size: usize) -> Option<usize> {
    loop {
        let most = (4 * size).clamp(PIECE, FILE_LIMIT + 1);
        if buffer.len() < most {
            buffer.resize(most, 0);
        }
        // A regular file gives everything that fits.
        let more = file.read(&mut buffer[size..most]).ok()?;
        let nul = memchr(0, &buffer[size..size + more]).is_some();
        size += more;
        if size < most || nul {
            return Some(size);
        }
        if size > FILE_LIMIT {
            return None;
        }
    }
}

/// The whole input of a pipe. None when it takes a break or does not end soon.
fn drain(input: &mut File, buffer: &mut Vec<u8>) -> Option<usize> {
    let start = Instant::now();
    buffer.clear();
    loop {
        let mut ready = libc::pollfd {
            fd: input.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll gets one valid entry.
        if unsafe { libc::poll(&mut ready, 1, 50) } < 1 {
            return None;
        }
        let size = buffer.len();
        buffer.resize(size + PIECE, 0);
        let more = input.read(&mut buffer[size..]);
        buffer.truncate(size + *more.as_ref().unwrap_or(&0));
        let more = more.ok()?;
        if more == 0 {
            return Some(buffer.len());
        }
        if buffer.len() > FILE_LIMIT || start.elapsed() > Duration::from_millis(200) {
            return None;
        }
    }
}

/// ripgrep goes on with what was already read and with the rest as it comes.
fn hand_over(args: &[&str], taken: &[u8], mut input: File) -> io::Result<u8> {
    let mut rg = ripgrep()
        .unwrap_or_else(|| Command::new("rg"))
        .args(rg_threads())
        .args(args)
        .stdin(Stdio::piped())
        .spawn()?;
    if let Some(mut to) = rg.stdin.take() {
        // ripgrep can end before its input does.
        let _ = to
            .write_all(taken)
            .and_then(|()| io::copy(&mut input, &mut to));
    }
    let status = rg.wait()?;
    let signal = status.signal().unwrap_or_default();
    Ok(status.code().unwrap_or(128 + signal) as u8)
}

/// ripgrep from `PATH`. Agents often start with the `PATH` of macOS alone, then from where Homebrew
/// puts it. A `PATH` without `/usr/bin` is meant to be short and stays so.
pub(crate) fn ripgrep() -> Option<Command> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&path).any(|dir| dir.join("rg").is_file()) {
        return Some(Command::new("rg"));
    }
    std::env::split_paths(&path).find(|dir| dir == Path::new("/usr/bin"))?;
    let places = ["/opt/homebrew/bin/rg", "/usr/local/bin/rg"];
    let place = places.iter().find(|place| Path::new(place).is_file())?;
    Some(Command::new(place))
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// With more work than cores, ripgrep's usual twelve threads cost three times the
/// processor time of four and finish no sooner. A thread option in the call comes later and wins.
pub(crate) fn rg_threads() -> Option<&'static str> {
    let mut load = [0.0];
    // SAFETY: the buffer holds the one value that is asked for.
    let known = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1;
    let cores = std::thread::available_parallelism().ok()?.get();
    let own = std::env::var_os("RIPGREP_CONFIG_PATH").is_some();
    (known && !own).then(|| few_threads(load[0], cores))?
}

fn few_threads(load: f64, cores: usize) -> Option<&'static str> {
    (cores > 4 && load > cores as f64).then_some("-j4")
}

#[test]
fn ripgrep_gets_few_threads_only_on_a_busy_mac() {
    assert_eq!(few_threads(100.0, 32), Some("-j4"));
    assert_eq!(few_threads(20.0, 32), None);
    assert_eq!(few_threads(100.0, 4), None);
}

/// Where the last piece of an answer starts. ripgrep fills a buffer of 8 KiB line by line and
/// writes it while it searches. Only for the last one it does not look whether anybody reads.
/// shortcut: it writes path and number of a line apart, so a piece can also start behind them.
/// That matters only for the exit code after a reader that left at a full pipe.
pub fn last_piece(text: &[u8]) -> usize {
    // The first lines of a long answer change this place by some lines at most.
    let far = text.len().saturating_sub(16 * PRINTED);
    let (mut start, mut at) = (far, far);
    for i in memchr::memchr_iter(b'\n', &text[far..]) {
        let end = far + i + 1;
        if end - start > PRINTED {
            start = at;
        }
        // It writes a longer line at once.
        if end - at >= PRINTED {
            start = end;
        }
        at = end;
    }
    start
}

/// Nothing waits at this input, so ripgrep would search the current folder.
pub(crate) fn quiet(fd: RawFd) -> bool {
    let mut meta = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat fills the value when it succeeds.
    let mode = unsafe {
        if libc::fstat(fd, meta.as_mut_ptr()) != 0 {
            return false;
        }
        meta.assume_init().st_mode & libc::S_IFMT
    };
    !matches!(mode, libc::S_IFREG | libc::S_IFIFO | libc::S_IFSOCK)
}

/// For each of these commands the folders in which later searches read again what it reads, without
/// a link in their paths.
pub(crate) fn later<'a>(stages: impl Iterator<Item = &'a [&'a str]>) -> Vec<Vec<PathBuf>> {
    let mut all: Vec<_> = stages.map(roots).collect();
    let here = match all.iter().flatten().count() {
        0 | 1 => None,
        _ => crate::paths::current_dir().ok(),
    };
    let Some(here) = here else {
        return Vec::new();
    };
    let folders = |paths: Vec<&str>| {
        let mut all: Vec<_> = paths.iter().map(|path| here.join(path)).collect();
        all.retain(|path| path.is_dir());
        if paths.is_empty() {
            all.push(here.clone());
        }
        // Without a link, once for all commands before it.
        let real = |path: PathBuf| (path, OnceCell::new());
        all.into_iter().map(real).collect()
    };
    let all: Vec<_> = all
        .iter_mut()
        .map(|paths| paths.take().map_or_else(Vec::new, folders))
        .collect();
    let meet = |now: &Path, later: &Path| now.starts_with(later) || later.starts_with(now);
    (1..=all.len())
        .map(|next| {
            let later = all[next..].iter().flatten();
            let read =
                later.filter(|(later, _)| all[next - 1].iter().any(|(now, _)| meet(now, later)));
            read.filter_map(|(path, real)| real.get_or_init(|| path.canonicalize().ok()).clone())
                .collect()
        })
        .collect()
}

/// The paths of a search that this process answers.
fn roots<'a>(stage: &'a [&'a str]) -> Option<Vec<&'a str>> {
    let mut parts = stage.split(|word| *word == "::");
    let command = parts.next()?;
    // Programs answer such a search, so that it can end early.
    if parts.any(|filter| filter.first() == Some(&"head")) {
        return None;
    }
    match command {
        ["rg", args @ ..] => Ask::new(args).map(|ask| ask.paths),
        ["grep", args @ ..] if command == stage && crate::tree::recursive(args) => {
            let (short, _, mut paths) = crate::tree::words(args)?;
            if !short.iter().any(|&(letter, _)| letter == 'e') && !paths.is_empty() {
                paths.remove(0);
            }
            Some(paths)
        }
        _ => None,
    }
}

/// `input` is the text of a filter. Without it `quiet` says that nobody writes to standard input.
pub(crate) fn run(
    args: &[&str],
    quiet: bool,
    input: Option<&[u8]>,
    out: &mut impl Write,
) -> Outcome {
    run_with_head(args, quiet, input, None, out)
}

pub(crate) fn run_with_head(
    args: &[&str],
    quiet: bool,
    input: Option<&[u8]>,
    head: Option<usize>,
    out: &mut impl Write,
) -> Outcome {
    run_in(None, args, quiet, input, head, out)
}

/// `shell` is there when a shell answers in the place of ripgrep.
pub(crate) fn run_in(
    shell: Option<&Shell>,
    args: &[&str],
    quiet: bool,
    input: Option<&[u8]>,
    head: Option<usize>,
    out: &mut impl Write,
) -> Outcome {
    let mut ask = Ask::new(args)?;
    // With these ripgrep leaves the rest of its input to the next reader. If nobody else reads, the
    // command before it ends with SIGPIPE, and a shell has to know that.
    let early = ask.list || ask.most.is_some();
    let cut = |text: &[u8]| crate::EMBEDDED && early && text.len() >= 4096;
    if input.is_some_and(|text| cut(text) || !ask.paths.is_empty() || ask.files) {
        return None;
    }
    let globs = std::mem::take(&mut ask.globs);
    let piped = ask.paths.is_empty() && (!quiet || input.is_some()) && !ask.files;
    // Never drain inherited stdin first.
    if piped && input.is_none() && (early || shell.is_some()) {
        return None;
    }
    let roots = if piped {
        Vec::new()
    } else if ask.paths.is_empty() {
        vec!["."]
    } else {
        ask.paths.clone()
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut missing = Vec::new();
    for (root, &path) in roots.iter().enumerate() {
        if !crate::tree::rg_path(path) {
            return None;
        }
        let place = shell.map_or_else(|| path.into(), |shell| shell.cwd.join(path));
        // ripgrep follows a link that it gets as an argument.
        let meta = match std::fs::metadata(&place) {
            Ok(meta) => meta,
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => {
                missing.push((path, e));
                continue;
            }
            Err(_) => return None,
        };
        if meta.is_file() {
            files.push((root, path, place));
            continue;
        }
        if !meta.is_dir() || crate::files::on_devfs(&meta)? {
            return None;
        }
        folders.push((root, path, place));
    }
    // ripgrep searches these with one thread, which writes while it searches.
    let mut alone = ask.sorted || ask.threads == 1 || folders.is_empty() && roots.len() < 2;
    // One thread tells about such a path when it comes to it.
    if alone && roots.len() > 1 && !missing.is_empty() {
        return None;
    }
    // Explicit files and pipe input never consult directory ignore rules or start workers.
    let current = match shell {
        _ if folders.is_empty() => PathBuf::new(),
        Some(shell) => crate::paths::real(shell.cwd).ok()?,
        None => crate::paths::current_dir().ok()?,
    };
    let target = match shell {
        Some(shell) => shell.target,
        None if input.is_some() => None,
        None => {
            let target = io::stdout().as_fd().try_clone_to_owned().ok()?;
            let target = File::from(target).metadata().ok()?;
            target.is_file().then(|| (target.dev(), target.ino()))
        }
    };
    // Each selected line contributes at least one output line. Only cap a
    // single named file. Counts need all matches and folders may emit warnings.
    let match_limit = if ask.list {
        1
    } else if !ask.count && files.len() == 1 && folders.is_empty() {
        head.unwrap_or(usize::MAX)
    } else {
        usize::MAX
    };
    let types = std::mem::take(&mut ask.types);
    let mut search = Search {
        match_limit: match_limit.min(ask.most.unwrap_or(usize::MAX)),
        judge: if ask.files {
            None
        } else {
            Some(Judge::new(&ask)?)
        },
        choice: Choice::new(
            globs,
            types,
            ask.hidden,
            ask.all || folders.is_empty(),
            &current,
        )?,
        names: ask.names.unwrap_or(roots.len() > 1 || !folders.is_empty()),
        ask: &ask,
        target,
        needed: shell.and_then(|shell| shell.enough).filter(|_| !alone),
        full: AtomicBool::new(false),
        left: shell.map(|_| AtomicIsize::new(SHELL_LIMIT as isize)),
        early: AtomicBool::new(false),
        wide: AtomicBool::new(false),
        late: AtomicBool::new(false),
        limit: if folders.is_empty() && files.len() <= MANY {
            1
        } else {
            cores().min(THREADS)
        },
        turns: Turns::new(),
        queue: Mutex::default(),
        more: Condvar::new(),
        waiting: AtomicUsize::new(0),
        failed: AtomicBool::new(false),
        searched: AtomicBool::new(false),
        size: AtomicUsize::new(0),
        found: Mutex::default(),
        held: crate::held::held(),
    };
    let mut tasks = Vec::with_capacity(folders.len());
    let mut known = Default::default();
    for (root, path, _) in folders {
        let place = crate::paths::real(&current.join(path)).ok()?;
        if crate::EMBEDDED && crate::files::privacy::private(place.to_str()?) {
            return None;
        }
        let level = if ask.all {
            None
        } else {
            search.choice.above(&place, &mut known)?
        };
        let slash = |mut path: Vec<u8>| {
            if path.last() != Some(&b'/') {
                path.push(b'/');
            }
            path
        };
        if ask.depth == Some(0) {
            continue;
        }
        tasks.push(Task::Folder {
            path: slash(place.as_os_str().as_bytes().to_vec()),
            shown: if ask.paths.is_empty() {
                Vec::new()
            } else {
                slash(path.as_bytes().to_vec())
            },
            level,
            root,
            deep: ask.depth.unwrap_or(usize::MAX),
        });
    }
    let mut buffer = Vec::new();
    let mut given = Vec::new();
    let shown = || b"<stdin>".to_vec();
    if let Some(input) = input {
        if let Some(text) = search.text(input, &shown, true)? {
            search.keep(0, shown(), text, &mut given)?;
        }
    } else if piped {
        let mut input = File::from(io::stdin().as_fd().try_clone_to_owned().ok()?);
        let place = input.stream_position().ok();
        let size = match place {
            Some(_) => read(&mut input, &mut buffer),
            None => drain(&mut input, &mut buffer),
        };
        let text = size.and_then(|size| search.text(&buffer[..size], &shown, true));
        match (text, place) {
            (Some(Some(text)), _) => search.keep(0, shown(), text, &mut given)?,
            (Some(None), _) => {}
            (None, Some(place)) => {
                input.seek(io::SeekFrom::Start(place)).ok()?;
                return None;
            }
            (None, None) => return Some(hand_over(args, &buffer, input)),
        }
    }
    if files.len() > MANY {
        let owned = |&(root, path, ref place): &(usize, &str, PathBuf)| {
            (root, path.to_owned(), place.clone())
        };
        let groups = files.chunks(GROUP / 4);
        tasks.extend(groups.map(|group| Task::Named(group.iter().map(owned).collect())));
        files.clear();
    }
    for (root, path, place) in &files {
        search.named((*root, path, place), &mut buffer, &mut given)?;
    }
    if !tasks.is_empty() {
        search.queue.get_mut().unwrap().threads = 1;
        std::thread::scope(|scope| {
            search.give(scope, tasks);
            search.work(scope, false);
        });
        search.turns.pause();
    }
    let nothing = ask.paths.is_empty() && !piped && !ask.files && !search.searched.into_inner();
    // Several threads have a buffer each, and nobody knows who gets which file.
    let moved = alone && search.wide.into_inner() && search.late.into_inner();
    if nothing || moved || search.failed.into_inner() {
        return None;
    }
    let mut found = search.found.into_inner().unwrap();
    found.append(&mut given);
    // Folder by folder, as ripgrep sorts.
    let key = |shown: &[u8]| -> Vec<u8> {
        let slash = |&b: &u8| if b == b'/' { 0 } else { b };
        shown.iter().map(slash).collect()
    };
    found.sort_by_cached_key(|found| (found.root, key(&found.shown)));
    // One thread has no match to tell about before the end of the first file.
    let seen = |found: &Found| found.text.len() > PRINTED;
    if let Some(shell) = shell {
        shell.end.set(End {
            early: search.early.into_inner(),
            threads: !alone,
            unread: if missing.is_empty() {
                (alone && found.first().is_some_and(seen)).into()
            } else {
                2
            },
        });
    }
    if !missing.is_empty() && !ask.silent {
        let text = complaints(&missing, alone);
        if let Some(shell) = shell {
            shell.errors.set(text);
        } else {
            let _ = out.flush();
            // ripgrep ends here when nobody can read that.
            if let Err(e) = io::stderr().write_all(text.as_bytes()) {
                let gone = e.kind() == io::ErrorKind::BrokenPipe;
                return Some(Ok(if gone { 0 } else { 2 }));
            }
        }
    }
    let failed = if missing.is_empty() { None } else { Some(2) };
    let around = ask.before.unwrap_or(ask.around) + ask.after.unwrap_or(ask.around) > 0;
    let plain = ask.list || ask.files;
    let mut write = || {
        for (i, found) in found.iter().enumerate() {
            if plain || ask.count && search.names {
                out.write_all(&found.shown)?;
                out.write_all(if plain { b"\n" } else { b":" })?;
            } else if around && i > 0 && !ask.count {
                out.write_all(b"--\n")?;
            }
            let cut = if alone { last_piece(&found.text) } else { 0 };
            if cut > 0 {
                out.write_all(&found.text[..cut])?;
                out.flush()?;
            }
            alone = false;
            out.write_all(&found.text[cut..])?;
        }
        Ok(failed.unwrap_or(found.is_empty().into()))
    };
    let done: io::Result<u8> = write();
    Some(match done {
        // Several threads count a file before they write it. One thread counts it afterwards.
        Err(e) if !alone && e.kind() == io::ErrorKind::BrokenPipe => Ok(failed.unwrap_or(0)),
        done => done,
    })
}

/// The words of ripgrep about paths that are not there. With one thread it has more of them.
fn complaints(missing: &[(&str, io::Error)], alone: bool) -> String {
    let line = |(path, error): &(&str, io::Error)| {
        if alone {
            format!("rg: {path}: IO error for operation on {path}: {error}\n")
        } else {
            format!("rg: {path}: {error}\n")
        }
    };
    missing.iter().map(line).collect()
}

#[test]
fn named_searches_answer_like_grep_and_ripgrep() {
    // JUTILS_CASES=4000 for the long comparison.
    let cases: usize = std::env::var("JUTILS_CASES").map_or(60, |v| v.parse().unwrap());
    let mut seed = std::env::var("JUTILS_SEED").map_or(5u64, |v| v.parse().unwrap());
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    const LINES: &[&str] = &[
        "",
        "foo",
        "bar",
        "foo bar",
        "a.b",
        "axb",
        "Foo(1)",
        "kiss 42",
        "KISS",
        "\tx = 7;",
        "foo_bar",
        "x\r",
        "caf\u{e9} foo",
        "\u{17f}oo \u{212a}iss",
        "\u{a0}foo",
        "-e",
        "a{2}",
        "[x]",
        "aa",
        "\u{e9}",
    ];
    const PATTERNS: &[&str] = &[
        "foo",
        "^foo",
        "bar$",
        "foo|bar",
        "a.b",
        "a\\.b",
        "\\bfoo\\b",
        "\\w+ \\d+",
        "^\\s*x",
        "[0-9]+;",
        "[^a-z]",
        "f.*r",
        "^.$",
        "^.+$",
        "(foo|kiss) ",
        "kiss",
        "Foo\\(",
        "a{2}",
        "\\[x\\]",
        "^$",
        "^\\b",
        "\\Bo",
        "[a-f]x?b",
        "foo\\|bar",
        "x*",
        "\\<foo\\>",
        "a{2",
        "[\\w]",
        "[[:digit:]]",
        "\\-e",
        "^[^f]*$",
        "(",
        "é",
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut own = [0; 3];
    let mut run_as = |rg: bool, utf8: bool, args: &[String]| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut got = Vec::new();
        let code = if rg {
            crate::folders::run(&args, true, None, &mut got)
        } else {
            crate::named::run(Path::new(""), &args, utf8, &mut got)
        };
        let Some(code) = code else {
            return;
        };
        own[usize::from(rg) + 2 * usize::from(utf8)] += 1;
        let mut tool = std::process::Command::new(if rg { "rg" } else { "/usr/bin/grep" });
        if rg {
            tool.args(["--no-config", "-j1"]);
        }
        // An installation without ripgrep still tests grep.
        let Ok(want) = tool
            .args(&args)
            .env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" })
            .output()
        else {
            return;
        };
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert_eq!(
            (Some(i32::from(code.unwrap())), text(&got)),
            (want.status.code(), text(&want.stdout)),
            "rg {rg} utf8 {utf8} {args:?}"
        );
    };
    for case in 0..cases {
        let mut paths = Vec::new();
        for n in 0..1 + pick(3) {
            let path = dir.path().join(format!("{case}-{n}"));
            let ascii = pick(2) == 0;
            let mut rows: Vec<&str> = (0..pick(14)).map(|_| LINES[pick(LINES.len())]).collect();
            rows.retain(|row| !ascii || row.is_ascii());
            let end = if rows.is_empty() || pick(3) == 0 {
                ""
            } else {
                "\n"
            };
            std::fs::write(&path, rows.join("\n") + end).unwrap();
            paths.push(path.to_str().unwrap().to_owned());
        }
        let mut options = Vec::new();
        for option in [
            "-n", "-i", "-v", "-x", "-c", "-l", "-H", "-A1", "-B2", "-C3", "-A0", "-F", "-o",
        ] {
            if pick(if option == "-n" { 2 } else { 7 }) == 0 {
                options.push(option.to_owned());
            }
        }
        let pattern = PATTERNS[pick(PATTERNS.len())].to_owned();
        for (rg, utf8) in [(false, false), (false, true), (true, false)] {
            let mut args = options.clone();
            if !rg && pick(3) > 0 && !args.contains(&"-F".to_owned()) {
                args.push("-E".to_owned());
            }
            if pick(6) == 0 {
                args.extend(["-e".to_owned(), "42".to_owned()]);
                args.push("-e".to_owned());
            }
            args.push(pattern.clone());
            args.extend(paths.iter().cloned());
            run_as(rg, utf8, &args);
        }
    }
    assert!(own.iter().all(|&n| n * 4 > cases), "{own:?} of {cases}");
}

/// Threads wait here for each other, so that a test knows how many there are.
#[cfg(test)]
fn meet(name: &CStr, waiting: &AtomicUsize, more: usize) {
    use crate::crowd::tests::{Meeting, soon};
    static MEETINGS: [Meeting; 3] = [const { Meeting::new() }; 3];
    static FIRST: AtomicBool = AtomicBool::new(true);
    match name.to_bytes() {
        b"crash" => panic!("as intended"),
        b"folders" if more > 0 => MEETINGS[0].come(12),
        name if name.starts_with(b"files") && more > 0 => MEETINGS[1].come(12),
        name if name.starts_with(b"shared") => {
            if FIRST.swap(false, Ordering::Relaxed) {
                // The other thread has nothing to do, or it has got its half already.
                let ready = || waiting.load(Ordering::Relaxed) > 0 || MEETINGS[2].begun();
                assert!(soon(ready), "nobody waits");
            } else {
                MEETINGS[2].come(2);
            }
        }
        _ => {}
    }
}

/// Another program writes at the worst moment, when a search has read something and not kept it.
#[cfg(test)]
pub(crate) fn meanwhile(held: Option<&Held>, path: &[u8]) {
    let path = Path::new(OsStr::from_bytes(path));
    let name = path.file_name().filter(|_| held.is_some());
    if name.is_some_and(|name| name == "grows") {
        std::fs::write(path.join("new"), "disk 8\n").unwrap();
    } else if name.is_some_and(|name| name == "changes") {
        std::fs::write(path, "disk 9\n").unwrap();
    }
}

#[test]
fn a_change_while_a_batch_reads_shows_in_its_next_search() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("grows")).unwrap();
    for name in ["changes", "grows/a"] {
        std::fs::write(root.join(name), "disk 1\n").unwrap();
    }
    crate::held::fresh();
    let mut out = Vec::new();
    for _ in 0..2 {
        out.clear();
        let args = ["--no-config", "-I", "disk", root.to_str().unwrap()];
        run(&args, true, None, &mut out).unwrap().unwrap();
    }
    assert_eq!(String::from_utf8(out).unwrap(), "disk 9\ndisk 1\ndisk 8\n");
}

/// Each search of a batch opened all files of its folders once more.
#[test]
fn a_batch_reads_again_only_what_has_changed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("in")).unwrap();
    for name in ["a", "b", "in/c", "in/d", "in/left out"] {
        std::fs::write(root.join(name), "disk 1\n").unwrap();
    }
    let rows = || {
        let mut out = Vec::new();
        let args = ["--no-config", "disk|memory", root.to_str().unwrap()];
        run(&args, true, None, &mut out).unwrap().unwrap();
        let root = format!("{}/", root.display());
        String::from_utf8(out).unwrap().replace(&root, "")
    };
    crate::held::fresh();
    let first = "a:disk 1\nb:disk 1\nin/c:disk 1\nin/d:disk 1\nin/left out:disk 1\n";
    assert_eq!(rows(), first);
    crate::held::mark();
    assert_eq!(rows(), "a:memory\nb:memory\nin/c:memory\nin/d:memory\n");
    // The same size and time, but not the same bytes.
    let time = std::fs::metadata(root.join("a")).unwrap().modified();
    std::fs::write(root.join("a"), "disk 2\n").unwrap();
    let file = File::options().write(true).open(root.join("a")).unwrap();
    file.set_modified(time.unwrap()).unwrap();
    assert_eq!(rows(), "a:disk 2\nb:memory\nin/c:memory\nin/d:memory\n");
    std::fs::write(root.join("in/e"), "disk 3\n").unwrap();
    std::fs::rename(root.join("in/e"), root.join("in/d")).unwrap();
    std::fs::remove_file(root.join("b")).unwrap();
    let last = "a:disk 2\nin/c:memory\nin/d:disk 3\nin/left out:memory\n";
    assert_eq!(rows(), last);
}

#[test]
fn a_batch_keeps_files_only_for_a_later_search_of_the_same_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let [one, two, long] = ["one", "two", "one2"].map(|name| format!("{root}/{name}"));
    for name in [&one, &two, &long] {
        std::fs::create_dir_all(format!("{name}/in")).unwrap();
        std::fs::write(format!("{name}/file"), "").unwrap();
    }
    let (inner, file) = (format!("{one}/./in"), format!("{one}/file"));
    // For each command the folders that count for it: 1, 2, i for `one/in` and a dot for this one.
    for (batch, want) in [
        (vec!["rg", "a", &one, ":::", "rg", "b", &one], "1 -"),
        (
            vec!["rg", "a", &one, ":::", "rg", "b", &inner, "::", "sort"],
            "i -",
        ),
        (
            vec!["rg", "a", &inner, ":::", "ls", ":::", "rg", "b", &two, &one],
            "1 - -",
        ),
        (
            [
                &["rg", "a", &one, &two][..],
                &["rg", "b", &two],
                &["rg", "c"],
            ]
            .join(&":::"),
            "2 - -",
        ),
        (vec!["rg", "a", ":::", "rg", "-g", "*.rs", "b", "."], ". -"),
        (
            vec!["grep", "-rn", "a", &one, ":::", "rg", "b", &one],
            "1 -",
        ),
        (vec!["rg", "a", ":::", "grep", "-r", "-e", "b"], ". -"),
        (vec!["rg", "a", &one, ":::", "rg", "b", &two], "- -"),
        (vec!["rg", "a", &one, ":::", "rg", "b", &long], "- -"),
        (vec!["rg", "a", &one, ":::", "grep", "-n", "b", &one], ""),
        (vec!["rg", "a", &one, &inner, ":::", "cat", &file], ""),
        (vec!["rg", "a", &file, ":::", "rg", "b", &one], "- -"),
        (
            vec!["rg", "a", &one, "::", "head", ":::", "rg", "b", &one],
            "",
        ),
        (vec!["rg", "--json", "a", &one, ":::", "rg", "b", &one], ""),
    ] {
        let known = [
            (".".into(), "."),
            (one.clone(), "1"),
            (two.clone(), "2"),
            (inner.clone(), "i"),
        ];
        let known = known.map(|(path, sign)| (std::fs::canonicalize(path).unwrap(), sign));
        let sign = |path: &PathBuf| known.iter().find(|(known, _)| known == path).unwrap().1;
        let stages = batch.split(|word| *word == ":::");
        let got = later(stages).into_iter().map(|all| match &all[..] {
            [] => "-".to_owned(),
            all => all.iter().map(sign).collect(),
        });
        assert_eq!(got.collect::<Vec<_>>().join(" "), want, "{batch:?}");
    }
}

/// With four threads a search next to programs that take no turns got a small share.
#[test]
fn more_threads_search_next_to_a_crowd() {
    use crate::crowd::tests::{OWN, mark, places};
    let (_dir, places) = places();
    OWN.set(Some(places));
    let _mark = mark(places);
    let file = |folder: usize, n: usize| (format!("{folder:03}"), format!("files{n:04}"));
    let both = |i| ["a", "folders"].map(|name| (format!("{i:03}"), name.to_owned()));
    let folders = (0..300).flat_map(both).collect::<Vec<_>>();
    for files in [folders, (0..600).map(|n| file(0, n)).collect()] {
        let root = tempfile::tempdir().unwrap();
        let mut want = String::new();
        for (folder, name) in files {
            let folder = root.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(&name), "fn x\n").unwrap();
            want += &format!("{}/{name}:1:fn x\n", folder.display());
        }
        let mut got = Vec::new();
        let args = ["-n", "fn", root.path().to_str().unwrap()];
        assert_eq!(run(&args, true, None, &mut got).unwrap().unwrap(), 0);
        assert_eq!(String::from_utf8(got).unwrap(), want);
    }
    OWN.set(None);
}

#[test]
fn a_thread_without_work_gets_half_of_the_files_of_another() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..101 {
        let (folder, name) = match i {
            100 => ("a", "x"),
            _ => ("b", "shared"),
        };
        let folder = root.path().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{name}{i}")), "fn x\n").unwrap();
    }
    let mut got = Vec::new();
    let args = ["-c", "fn", root.path().to_str().unwrap()];
    assert_eq!(run(&args, true, None, &mut got).unwrap().unwrap(), 0);
    assert_eq!(got.iter().filter(|&&byte| byte == b'\n').count(), 101);
}

#[test]
fn a_crash_of_one_thread_ends_the_search() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..40 {
        let folder = root.path().join(i.to_string());
        std::fs::create_dir(&folder).unwrap();
        let name = if i == 20 { "crash" } else { "file" };
        std::fs::write(folder.join(name), "fn x\n").unwrap();
    }
    let path = root.path().to_str().unwrap().to_owned();
    assert!(crate::crowd::tests::crashes(move || {
        let _ = run(&["-n", "fn", &path], true, None, &mut Vec::new());
    }));
}

#[test]
fn streamed_literal_keeps_numbers_across_pieces_and_retries_binary() {
    let matcher = Matcher::Text(memchr::memmem::Finder::new(b"needle"), false);
    let wide = AtomicBool::new(false);
    let mut data = b"\xef\xbb\xbfneedle\nother\n".to_vec();
    data.resize(PIECE - 2, b'x');
    data.extend_from_slice(b"needle\n");
    data.extend(b"line\n".repeat(65536));
    data.extend_from_slice(b"needle");
    let scan = |data: &[u8], count| {
        let input = (&data[..PIECE]).chain(&data[PIECE..]);
        stream_lines(input, &matcher, Some(b"log"), true, count, &wide).unwrap()
    };
    let mut expected = b"log:1:needle\nlog:3:".to_vec();
    expected.extend_from_slice(&data[16..PIECE + 4]);
    expected.extend_from_slice(b"\nlog:65540:needle\n");
    assert_eq!(scan(&data, false).unwrap(), expected);
    assert_eq!(scan(&data, true).unwrap(), b"3\n");
    data.push(0);
    assert!(scan(&data, false).is_none());
    assert!(scan(&data, true).is_none());
}
