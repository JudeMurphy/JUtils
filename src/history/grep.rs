//! `git grep` in the files of the working tree without starting Git. The names come from Git's
//! index. Each file is read at this moment, or comes out of a pack when its state shows that nobody
//! has written it since Git stored it. None leaves the whole call to Git before any output.
use super::entries::{Entries, LINK};
use super::picture::Attributes;
use super::places::Places;
use super::status::{Call, Caller, Inside, open, shared, untouched, whole};
use super::*;
use crate::crowd::{Files, SMALL, THREADS, Turns};
use crate::files::privacy::private;
use crate::lines::{Bounds, Expressions, Syntax};
use crate::named::{Output, choose};
use crate::records::verified_utf8_locale;
use crate::tree::{Matcher, Request};
use memchr::{memchr, memchr_iter, memmem};
use std::io::Write;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Git reads larger files itself.
const FILE: u64 = 64 << 20;
/// The answer waits until all files are read.
const TOTAL: usize = 32 << 20;
/// Up to this size a file comes out of a pack sooner than the kernel lets a program open it.
const PACKED: u32 = 32 << 10;
/// With fewer files the look at their folders is not worth it.
const MANY: usize = 64;
/// `head` often has its lines from so many files. The parts behind them are `STEP` times as long.
const FIRST: usize = 512;
const STEP: usize = 8;
/// PCRE takes these two for a `k` and an `s` when the case does not count.
const ALIKE: [(&str, &str); 2] = [("\u{212a}", "k"), ("\u{17f}", "s")];

#[derive(Clone, Copy, PartialEq)]
enum Show {
    Lines,
    Names,
    Counts,
    Nothing,
}

/// The words behind `git grep`.
pub(crate) struct Ask<'a> {
    syntax: Syntax,
    fold: bool,
    numbered: bool,
    names: bool,
    /// `-I` passes over binary files.
    text_only: bool,
    /// `-o` prints every match without the rest of its line.
    only: bool,
    show: Show,
    before: usize,
    after: usize,
    patterns: Vec<&'a str>,
    /// The word in front of `--`.
    commit: Option<&'a str>,
    paths: Vec<&'a str>,
    /// With `--` before them the paths cannot be anything else.
    parted: bool,
}

impl<'a> Ask<'a> {
    fn new(mut words: &[&'a str]) -> Option<Self> {
        let mut ask = Self {
            syntax: Syntax::Basic,
            fold: false,
            numbered: false,
            names: true,
            text_only: false,
            only: false,
            show: Show::Lines,
            before: 0,
            after: 0,
            patterns: Vec::new(),
            commit: None,
            paths: Vec::new(),
            parted: false,
        };
        // Git takes options only in front of the first other word.
        while let [word, rest @ ..] = words
            && word.len() > 1
            && word.starts_with('-')
            && *word != "--"
        {
            words = rest;
            if let Some(long) = word.strip_prefix("--") {
                match long {
                    "line-number" => ask.numbered = true,
                    "ignore-case" => ask.fold = true,
                    "extended-regexp" => ask.syntax = Syntax::Extended,
                    "fixed-strings" => ask.syntax = Syntax::Fixed,
                    "name-only" | "files-with-matches" => ask.shows(Show::Names)?,
                    "count" => ask.shows(Show::Counts)?,
                    "only-matching" => ask.only = true,
                    "no-color" | "color=never" => {}
                    _ => return None,
                }
                continue;
            }
            // Git ends when three letters or more are the start of a long option.
            let starts = |long: &str| word.len() > 3 && long.starts_with(*word);
            if ["-line-number", "-heading"].into_iter().any(starts) {
                return None;
            }
            for (at, letter) in word[1..].char_indices() {
                match letter {
                    'n' => ask.numbered = true,
                    'i' => ask.fold = true,
                    'I' => ask.text_only = true,
                    'o' => ask.only = true,
                    'h' => ask.names = false,
                    'H' => ask.names = true,
                    'E' => ask.syntax = Syntax::Extended,
                    'F' => ask.syntax = Syntax::Fixed,
                    'G' => ask.syntax = Syntax::Basic,
                    'l' => ask.shows(Show::Names)?,
                    'c' => ask.shows(Show::Counts)?,
                    'q' => ask.shows(Show::Nothing)?,
                    'e' | 'A' | 'B' | 'C' => {
                        let mut value = &word[at + 2..];
                        if value.is_empty() {
                            let (next, rest) = words.split_first()?;
                            (value, words) = (next, rest);
                        }
                        if letter == 'e' {
                            ask.patterns.push(value);
                            break;
                        }
                        // Git reads some numbers with a zero in front as octal ones.
                        let octal = value.len() > 1 && value.starts_with('0');
                        if octal || !value.bytes().all(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        let count = value.parse().ok().filter(|&n: &usize| n <= 1000)?;
                        if letter != 'A' {
                            ask.before = count;
                        }
                        if letter != 'B' {
                            ask.after = count;
                        }
                        break;
                    }
                    _ => return None,
                }
            }
        }
        // Git takes a word like this for a group of patterns.
        if matches!(words, ["(" | ")", ..]) {
            return None;
        }
        if ask.patterns.is_empty() {
            let (pattern, rest) = words.split_first()?;
            if *pattern == "--" {
                return None;
            }
            ask.patterns.push(pattern);
            words = rest;
        }
        match words {
            ["--", rest @ ..] => (ask.parted, words) = (true, rest),
            [commit, "--", rest @ ..] if !commit.starts_with('-') => {
                (ask.commit, ask.parted, words) = (Some(*commit), true, rest);
            }
            _ => {}
        }
        // An option behind the pattern is an error.
        if !ask.parted && words.iter().any(|word| word.starts_with('-')) {
            return None;
        }
        if ask.only && ask.before + ask.after > 0 {
            return None;
        }
        ask.paths = words.to_vec();
        let length: usize = ask.patterns.iter().map(|p| p.len()).sum();
        let usual = |p: &&str| !p.is_empty() && !p.contains(['\n', '\0']);
        (length <= 4096 && ask.patterns.iter().all(usual)).then_some(ask)
    }

    fn shows(&mut self, show: Show) -> Option<()> {
        let before = std::mem::replace(&mut self.show, show);
        (before == Show::Lines || before == show).then_some(())
    }

    fn context(&self) -> bool {
        self.show == Show::Lines && self.before + self.after > 0
    }
}

/// The folder and the search, when it can be one of those known here.
pub(crate) fn form<'a>(mut args: &[&'a str]) -> Option<(PathBuf, Ask<'a>)> {
    let mut folder = PathBuf::from(".");
    loop {
        args = match args {
            // This search writes no index and needs nothing from a server.
            [
                "--no-optional-locks" | "--no-lazy-fetch" | "--no-pager",
                rest @ ..,
            ] => rest,
            ["-C", dir, rest @ ..] if !dir.is_empty() => {
                folder.push(dir);
                rest
            }
            ["grep", rest @ ..] => return Some((folder, Ask::new(rest)?)),
            _ => return None,
        };
    }
}

/// Finds the lines that Git finds.
enum Find<'a> {
    /// Plain text goes to PCRE, which finds it whatever the other bytes are. `true` when it can
    /// also stand there with one of the letters that are `ALIKE`.
    Text(Matcher<'a>, bool),
    /// The expressions of macOS, and for bytes that are no text the very same calls.
    Lines(Matcher<'a>, OnceLock<Option<Expressions>>),
}

impl<'a> Find<'a> {
    fn new(ask: &Ask<'a>, utf8: bool) -> Option<Self> {
        let patterns = &ask.patterns;
        let bounds = if ask.only {
            Bounds::Parts
        } else {
            Bounds::Open
        };
        let special = |p: &&str| p.contains(|c| "$()*+.?[\\^{|".contains(c));
        let specials = patterns.iter().filter(|p| special(p)).count();
        if ask.syntax == Syntax::Fixed || specials == 0 {
            // Git puts such a text between `\Q` and `\E`.
            if patterns
                .iter()
                .any(|p| p.contains("\\E") || ask.fold && !p.is_ascii())
            {
                return None;
            }
            let matcher = match patterns[..] {
                [one] if !ask.fold && !ask.only => Matcher::Text(memmem::Finder::new(one), false),
                _ => Request::matcher(patterns, Syntax::Fixed, ask.fold, bounds, None)?,
            };
            let letters = |p: &&str| p.contains(['k', 'K', 's', 'S']);
            let alike = ask.fold && utf8 && patterns.iter().any(letters);
            return Some(Self::Text(matcher, alike));
        }
        // Both ways in one search.
        if specials < patterns.len() {
            return None;
        }
        // Without the additions of macOS these are plain letters, unlike in its grep.
        let plus = |p: &&str| {
            let mut bytes = p.bytes();
            while let Some(b) = bytes.next() {
                let next = if b == b'\\' { bytes.next() } else { None };
                if next.is_some_and(|b| b.is_ascii_alphanumeric() || b"<>".contains(&b)) {
                    return true;
                }
            }
            false
        };
        if ask.syntax == Syntax::Extended && patterns.iter().any(plus) {
            return None;
        }
        let utf8 = utf8.then_some(true);
        let matcher = Request::matcher(patterns, ask.syntax, ask.fold, bounds, utf8)?;
        // Git finds one more empty line behind the end of a file.
        if matcher.find(b"\n").is_some() {
            return None;
        }
        Some(Self::Lines(matcher, OnceLock::new()))
    }

    /// Count and, when needed, byte ranges of matching lines. None delegates to Git.
    fn select(
        &self,
        rows: &[u8],
        limit: usize,
        ask: &Ask,
        utf8: bool,
    ) -> Option<(usize, Vec<(usize, usize)>)> {
        // Where the matches in such lines are only Git knows. With a limit nobody asks for that.
        let sure = |chosen: Vec<_>| {
            (!ask.only || limit == 1 || chosen.is_empty()).then_some((chosen.len(), chosen))
        };
        let (matcher, exact) = match self {
            Self::Text(matcher, alike) => {
                let there = |(sign, _): &(&str, _)| memmem::find(rows, sign.as_bytes()).is_some();
                if *alike && !rows.is_ascii() && ALIKE.iter().any(there) {
                    return sure(each(rows, limit, |line| {
                        matcher.find(&letters(line)).is_some()
                    }));
                }
                (matcher, None)
            }
            Self::Lines(matcher, exact) => (matcher, Some(exact)),
        };
        if let Some(exact) = exact {
            if matcher.absent(rows) {
                return Some((0, Vec::new()));
            }
            if memchr(0, rows).is_some() || utf8 && std::str::from_utf8(rows).is_err() {
                let extended = ask.syntax == Syntax::Extended;
                let exact = exact
                    .get_or_init(|| Expressions::like_git(&ask.patterns, extended, ask.fold, utf8));
                let exact = exact.as_ref()?;
                // An error in one line hides only that line.
                let hit = |line: &[u8]| !matcher.absent(line) && exact.matches(line);
                return sure(each(rows, limit, hit));
            }
        }
        let find = |rows: &[u8]| matcher.find(rows);
        if ask.show == Show::Counts {
            let n = crate::named::count(find, rows, false);
            return (!matcher.failed()).then_some((n, Vec::new()));
        }
        let chosen = choose(&find, rows, false, limit);
        (!matcher.failed()).then_some((chosen.len(), chosen))
    }
}

/// Start and end of the first lines with a hit, each looked at alone.
fn each(rows: &[u8], limit: usize, hit: impl Fn(&[u8]) -> bool) -> Vec<(usize, usize)> {
    let mut chosen = Vec::new();
    let mut start = 0;
    while start < rows.len() && chosen.len() < limit {
        let end = memchr(b'\n', &rows[start..]).map_or(rows.len(), |i| start + i);
        if hit(&rows[start..end]) {
            chosen.push((start, end));
        }
        start = end + 1;
    }
    chosen
}

/// The line with the letters that PCRE takes for the ones that are `ALIKE`.
fn letters(line: &[u8]) -> Vec<u8> {
    let mut line = line.to_vec();
    for (sign, letter) in ALIKE {
        while let Some(at) = memmem::find(&line, sign.as_bytes()) {
            line.splice(at..at + sign.len(), letter.bytes());
        }
    }
    line
}

/// A path as seen from a folder such as `a/b/`.
fn seen(path: &str, from: &str) -> String {
    let both = from.bytes().zip(path.bytes());
    let same = both.take_while(|(a, b)| a == b).count();
    let cut = from[..same].rfind('/').map_or(0, |at| at + 1);
    "../".repeat(from[cut..].matches('/').count()) + &path[cut..]
}

impl Repository {
    /// A word that Git surely does not take for a commit or another object.
    pub(super) fn no_object(&self, word: &str) -> Option<bool> {
        if word.contains(['~', '^', ':', '@', '{']) {
            return Some(false);
        }
        // No reference has such a name.
        if word.contains(['*', '?']) {
            return Some(true);
        }
        let short = |end: &str| end.len() >= 4 && end.bytes().all(|b| b.is_ascii_hexdigit());
        let described = word.rsplit_once("-g").is_some_and(|(_, end)| short(end));
        let word = word.trim_end_matches('/');
        if !super::usual(word) || word.starts_with("refs/") || short(word) || described {
            return Some(false);
        }
        for form in ["refs/", "refs/tags/", "refs/heads/", "refs/remotes/"] {
            if self.reference(&format!("{form}{word}"), 0)?.is_some() {
                return Some(false);
            }
        }
        let head = format!("refs/remotes/{word}/HEAD");
        Some(
            self.reference(&head, 0)?.is_none()
                && missing(&self.own.join(word))
                && missing(&self.common.join(word)),
        )
    }
}

/// The files of a commit that the paths of the call name, in Git's order.
struct Stored<'a> {
    objects: &'a Objects,
    places: &'a Places,
    files: Vec<(String, Id)>,
    /// How many bytes of its folders may still come. A few objects can stand for a tree without an
    /// end.
    left: usize,
}

impl Stored<'_> {
    fn list(&mut self, tree: &Id, folder: &str) -> Option<()> {
        let (kind, data) = self.objects.read(tree)?;
        if kind != TREE || folder.len() > 4096 {
            return None;
        }
        self.left = self.left.checked_sub(data.len())?;
        for (mode, name, id) in items(&data)? {
            let path = format!("{folder}{name}");
            match mode {
                FOLDER if self.places.lead(&path) => self.list(&id, &format!("{path}/"))?,
                // Git passes over a link and another repository.
                FOLDER | LINK | OTHER => {}
                _ if self.places.hold(&path) => self.files.push((path, id)),
                _ => {}
            }
        }
        Some(())
    }
}

/// Private files are not opened here. The Git of the call searches them at the same time.
struct Asked<'a> {
    git: std::process::Child,
    ask: &'a Ask<'a>,
    /// Their rows in the index and their names in the answer.
    files: Vec<(u32, String)>,
}

/// The parts of an answer with the rows of their files.
type Parts = Vec<(u32, Vec<u8>)>;

impl<'a> Asked<'a> {
    /// `paths` are seen from the top of the files, the names from the current `folder`.
    fn new(
        ask: &'a Ask<'a>,
        git: &Path,
        folder: &Path,
        paths: &[&str],
        files: Vec<(u32, String)>,
    ) -> Option<Self> {
        // The name in front of a line tells the files apart, and Git can lose a line between them.
        if ask.context() || files.len() > 64 || files.iter().any(|f| f.1.contains(':')) {
            return None;
        }
        let mut git = std::process::Command::new(git);
        git.args(["--no-optional-locks", "grep", "--no-color"]);
        git.arg(match ask.syntax {
            Syntax::Extended => "-E",
            Syntax::Fixed => "-F",
            _ => "-G",
        });
        for (given, option) in [
            (ask.numbered, "-n"),
            (ask.fold, "-i"),
            (ask.text_only, "-I"),
            (ask.only, "-o"),
            (ask.show == Show::Names, "-l"),
            (ask.show == Show::Counts, "-c"),
            (ask.show == Show::Nothing, "-q"),
        ] {
            git.args(given.then_some(option));
        }
        git.args(ask.patterns.iter().flat_map(|&pattern| ["-e", pattern]));
        git.arg("--");
        git.args(paths.iter().map(|path| format!(":(top,literal){path}")));
        git.current_dir(folder);
        git.stdin(std::process::Stdio::null());
        git.stdout(std::process::Stdio::piped());
        git.stderr(std::process::Stdio::piped());
        let git = git.spawn().ok()?;
        Some(Self { git, ask, files })
    }

    /// Whether there was a hit, and the lines of each file. None when Git had something to say.
    fn answer(mut self) -> Option<(bool, Parts)> {
        let (mut out, mut errors) = (Vec::new(), self.git.stderr.take()?);
        // At the same time, or Git could wait for the reader of the other pipe.
        let said = std::thread::Builder::new().spawn(move || errors.read(&mut [0]));
        let most = TOTAL as u64;
        self.git
            .stdout
            .take()?
            .take(most)
            .read_to_end(&mut out)
            .ok()?;
        let said = said.ok()?.join().ok()?.ok()?;
        let code = self.git.wait().ok()?.code()?;
        if said > 0 || !matches!(code, 0 | 1) || out.len() >= TOTAL {
            return None;
        }
        let mut parts = Parts::new();
        let mut files = self.files.iter().peekable();
        for line in out.split_inclusive(|&b| b == b'\n') {
            // What the answer has of a line about this file.
            let of = |name: &str| match self.ask.show {
                Show::Names => (line == format!("{name}\n").as_bytes()).then_some(line),
                _ if line == format!("Binary file {name} matches\n").as_bytes() => Some(line),
                _ => {
                    let rest = line.strip_prefix(name.as_bytes())?.strip_prefix(b":")?;
                    Some(if self.ask.names { line } else { rest })
                }
            };
            let line = loop {
                match of(&files.peek()?.1) {
                    Some(line) => break line,
                    None => files.next(),
                };
            };
            let row = files.peek()?.0;
            match parts.last_mut() {
                Some(last) if last.0 == row => last.1.extend_from_slice(line),
                _ => parts.push((row, line.to_vec())),
            }
        }
        Some((code == 0, parts))
    }
}

/// The real Git may start in this process later. It must not find a child that it does not know.
impl Drop for Asked<'_> {
    fn drop(&mut self) {
        let _ = self.git.kill();
        let _ = self.git.wait();
    }
}

/// A file with a hit. Without text it is a binary one that nobody asked for.
struct Hit {
    binary: bool,
    text: Vec<u8>,
}

/// The files with a hit by their row in the index.
type Hits = Vec<(u32, Hit)>;

/// The answer as far as it is known, in the order of the index.
#[derive(Default)]
struct Found {
    parts: Parts,
    size: usize,
    lines: usize,
}

impl Found {
    /// None when it gets too long.
    fn add(&mut self, row: u32, text: Vec<u8>) -> Option<()> {
        self.size += text.len();
        self.lines += memchr_iter(b'\n', &text).count();
        self.parts.push((row, text));
        (self.size <= TOTAL).then_some(())
    }
}

/// What the rows stand for.
enum Rows<'a> {
    Tracked(&'a Entries<'a>),
    /// The word for the commit, and its files.
    Stored(&'a str, &'a [(String, Id)]),
}

struct Search<'a> {
    ask: &'a Ask<'a>,
    find: Find<'a>,
    utf8: bool,
    rows: Rows<'a>,
    /// The current folder, as seen from the top.
    from: &'a str,
    /// The file that this program writes, with its device.
    target: Option<(u64, u64)>,
    /// The reader takes no more lines than this.
    enough: usize,
    turns: Turns,
}

impl Search<'_> {
    fn path(&self, row: u32) -> &str {
        match &self.rows {
            Rows::Tracked(entries) => entries.entry(row as usize).path(),
            Rows::Stored(_, files) => &files[row as usize].0,
        }
    }

    /// As the answer names it.
    fn name(&self, row: u32) -> String {
        let name = seen(self.path(row), self.from);
        match &self.rows {
            Rows::Tracked(_) => name,
            Rows::Stored(commit, _) => format!("{commit}:{name}"),
        }
    }

    /// The outer None is a file that Git has to read, the inner one a file without a hit.
    fn file(&self, row: u32, buf: &mut Vec<u8>) -> Option<Option<Hit>> {
        let flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY;
        let mut options = File::options();
        let mut file = match options.read(true).custom_flags(flags).open(self.path(row)) {
            Ok(file) => file,
            // Git passes over a file that is gone.
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
            Err(_) => return None,
        };
        if buf.len() < SMALL {
            buf.resize(SMALL, 0);
        }
        // One read shows a file as it was at one moment. A longer one is checked at the end.
        let mut size = file.read(&mut buf[..SMALL]).ok()?;
        if size == SMALL || self.target.is_some() {
            let meta = file.metadata().ok()?;
            let own = self.target == Some((meta.dev(), meta.ino()));
            if own || !meta.is_file() || meta.len() > FILE {
                return None;
            }
            if size == SMALL {
                size = meta.len() as usize;
                buf.resize(size.max(buf.len()), 0);
                file.read_exact_at(&mut buf[..size], 0).ok()?;
                if !crate::diff::unchanged(&file, &meta) {
                    return None;
                }
            }
        }
        self.turns.note(size);
        let _away = (size > 2 << 20).then(|| self.turns.away());
        self.hit(row, &buf[..size])
    }

    fn hit(&self, row: u32, rows: &[u8]) -> Option<Option<Hit>> {
        // Git looks for a NUL at the start only.
        let binary = memchr(0, &rows[..rows.len().min(8000)]).is_some();
        let (ask, mut text) = (self.ask, Vec::new());
        if binary && ask.text_only {
            return Some(Some(Hit { binary, text }));
        }
        let limit = match ask.show {
            Show::Lines if !binary => usize::MAX,
            Show::Counts => usize::MAX,
            _ => 1,
        };
        let (count, chosen) = self.find.select(rows, limit, ask, self.utf8)?;
        if count == 0 {
            return Some(None);
        }
        let name = self.name(row);
        match ask.show {
            Show::Nothing => {}
            Show::Names => writeln!(text, "{name}").ok()?,
            Show::Counts if ask.names => writeln!(text, "{name}:{count}").ok()?,
            Show::Counts => writeln!(text, "{count}").ok()?,
            Show::Lines if binary => text = self.binary(&name)?,
            Show::Lines => {
                let mut out = Output {
                    text,
                    numbered: ask.numbered,
                    before: ask.before,
                    after: ask.after,
                };
                let name = ask.names.then_some(name.as_bytes());
                let (Find::Text(matcher, _) | Find::Lines(matcher, _)) = &self.find;
                match matcher.parted() {
                    Some(lines) => {
                        // macOS takes longer for the matches than it took to open the file.
                        let long = !lines.quick() && rows.len() <= 2 << 20;
                        let _away = long.then(|| self.turns.away());
                        if long && lines.hard() {
                            self.turns.over();
                        }
                        out.parts(name, rows, &chosen, lines, 0)?;
                    }
                    None => out.file(name, rows, &chosen),
                }
                text = out.text;
            }
        }
        Some(Some(Hit { binary, text }))
    }

    /// With lines around the hits Git loses this line when it is the first one.
    fn binary(&self, name: &str) -> Option<Vec<u8>> {
        let line = || format!("Binary file {name} matches\n").into_bytes();
        (!self.ask.context()).then(line)
    }

    /// Searches the files whose bytes come without opening them. The others are the second part of
    /// the answer.
    fn unpacked(
        &self,
        rows: &[u32],
        data: impl Fn(u32) -> Option<Vec<u8>> + Sync,
    ) -> Option<(Hits, Vec<u32>)> {
        let size = AtomicUsize::new(0);
        let each = |at: Range<usize>, (hits, left): &mut (Hits, Vec<u32>)| {
            for &row in &rows[at] {
                let Some(data) = data(row) else {
                    left.push(row);
                    continue;
                };
                if let Some(hit) = self.hit(row, &data)? {
                    let more = hit.text.len();
                    if size.fetch_add(more, Ordering::Relaxed) + more > TOTAL {
                        return None;
                    }
                    hits.push((row, hit));
                }
            }
            Some(())
        };
        let (mut hits, mut left) = (Hits::new(), Vec::new());
        let threads = THREADS.min(1 + rows.len() / 16);
        for part in shared(rows.len(), 4, threads, || Some(()), each)? {
            hits.extend(part.0);
            left.extend(part.1);
        }
        hits.sort_unstable_by_key(|hit| hit.0);
        left.sort_unstable();
        Some((hits, left))
    }

    /// Whether nobody needs more than this.
    fn done(&self, found: &Found) -> bool {
        found.lines >= self.enough || self.ask.show == Show::Nothing && !found.parts.is_empty()
    }

    /// Adds these hits until that is all that anybody needs. The attributes of a file can say
    /// that it is binary.
    fn add(&self, hits: Hits, attributes: &mut Attributes, found: &mut Found) -> Option<()> {
        let ask = self.ask;
        for (
            row,
            Hit {
                mut binary,
                mut text,
            },
        ) in hits
        {
            if self.done(found) {
                break;
            }
            if ask.show == Show::Lines || ask.text_only {
                match attributes.of(self.path(row))?.text() {
                    Some(true) if binary => return None,
                    Some(false) if !binary => {
                        binary = true;
                        if ask.show == Show::Lines {
                            text = self.binary(&self.name(row))?;
                        }
                    }
                    _ => {}
                }
                if binary && ask.text_only {
                    continue;
                }
            }
            found.add(row, text)?;
        }
        Some(())
    }

    /// Reads these files and puts what they have between the lines that are known.
    fn run(&self, rows: &[u32], known: Found, attributes: &mut Attributes) -> Option<Found> {
        let mut files = Files::new();
        rows.iter().for_each(|&row| files.push(row));
        let (mut known, mut found) = (known.parts.into_iter().peekable(), Found::default());
        // There is nothing else to come in front of `row`.
        let mut give = |row: u32, hit: Option<Hit>| {
            let all = || {
                while !self.done(&found)
                    && let Some((row, text)) = known.next_if(|part| part.0 < row)
                {
                    found.add(row, text)?;
                }
                self.add(
                    hit.map(|hit| (row, hit)).into_iter().collect(),
                    attributes,
                    &mut found,
                )
            };
            let sure = all().is_some();
            match sure && !self.done(&found) {
                true => ControlFlow::Continue(()),
                false => ControlFlow::Break(sure),
            }
        };
        let mut flow = files.read(
            &self.turns,
            |&row, buf| self.file(row, buf),
            |hit| match hit {
                Some(None) => 0,
                Some(Some(hit)) => hit.text.len() + 1,
                None => 1,
            },
            |i, hit| match hit {
                Some(None) => ControlFlow::Break(false),
                Some(Some(hit)) => give(files.all[i], hit),
                None => give(files.all[i], None),
            },
        );
        if flow.is_continue() {
            flow = give(u32::MAX, None);
        }
        (flow != ControlFlow::Break(false)).then_some(found)
    }
}

/// A search in one repository, before its files are known.
struct Start<'a> {
    call: Call,
    ask: Ask<'a>,
    utf8: bool,
    /// The current folder as seen from the top, with a slash at its end.
    from: String,
    places: Places,
}

impl<'a> Start<'a> {
    fn new(args: &[&'a str]) -> Option<Self> {
        let (folder, mut ask) = form(args)?;
        let utf8 = {
            let set = |key: &&str| std::env::var_os(key).filter(|value| !value.is_empty());
            // Without a variable one of the two Gits asks the Mac for a language.
            let locale = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(set)?;
            locale != "C" && locale != "POSIX"
        };
        if utf8 && !verified_utf8_locale() {
            return None;
        }
        let call = Call::new(Caller::new()?, &folder)?;
        let (repo, folder) = (&call.repo, &call.folder);
        let from = call.from()?;
        // Without `--` a single word that is no file can be a commit too.
        if let [word] = ask.paths[..]
            && !ask.parted
            && !repo.no_object(word)?
            && missing(&folder.join(word))
        {
            ask.commit = Some(word);
            ask.paths.clear();
        }
        for (i, word) in ask.paths.iter().enumerate().filter(|_| !ask.parted) {
            // Without `--` Git wants to know what a word is.
            let odd = i == 0 && !repo.no_object(word)?;
            if odd || !word.contains(['*', '?']) && there(&folder.join(word)) != Some(true) {
                return None;
            }
        }
        let places = Places::new(&ask.paths, &from, &repo.tree, &from)?;
        Some(Self {
            call,
            ask,
            utf8,
            from,
            places,
        })
    }

    fn search<'b>(
        &'b self,
        rows: Rows<'b>,
        target: Option<(u64, u64)>,
        enough: usize,
    ) -> Option<Search<'b>> {
        Some(Search {
            ask: &self.ask,
            find: Find::new(&self.ask, self.utf8)?,
            utf8: self.utf8,
            rows,
            from: &self.from,
            target,
            enough,
            turns: Turns::new(),
        })
    }

    /// Searches the files of a commit.
    fn stored(&self, word: &str) -> Option<(bool, Parts)> {
        let repo = &self.call.repo;
        let commit = repo.commit(repo.named(word)?)?;
        let mut stored = Stored {
            objects: repo.objects()?,
            places: &self.places,
            files: Vec::new(),
            left: LARGEST,
        };
        stored.list(&commit.tree()?, "")?;
        let Stored { objects, files, .. } = stored;
        if files.iter().any(|(path, _)| private(path)) {
            return None;
        }
        let search = self.search(Rows::Stored(word, &files), None, usize::MAX)?;
        let rows: Vec<_> = (0..files.len() as u32).collect();
        // Behind the first file that only Git can read nothing else counts.
        let stop = AtomicBool::new(false);
        let (hits, left) = search.unpacked(&rows, |row| {
            let data = || objects.blob(&files[row as usize].1, FILE as usize);
            let data = (!stop.load(Ordering::Relaxed)).then(data).flatten();
            stop.fetch_or(data.is_none(), Ordering::Relaxed);
            data
        })?;
        if !left.is_empty() {
            return None;
        }
        if hits.is_empty() {
            return Some((false, Parts::new()));
        }
        // Git takes the attributes of the working tree here too.
        let data = whole(&open(&repo.own.join("index"))??)?;
        let entries = Entries::read(&data)?;
        let _inside = Inside::new(&self.call)?;
        let mut found = Found::default();
        search.add(hits, &mut self.call.attributes(&entries)?, &mut found)?;
        Some((!found.parts.is_empty(), found.parts))
    }

    /// Searches the files of the working tree for so many lines at least.
    fn tracked(&self, enough: usize) -> Option<(bool, Parts)> {
        let Self {
            call, ask, from, ..
        } = self;
        let repo = &call.repo;
        let index = open(&repo.own.join("index"))??;
        let data = whole(&index)?;
        let entries = Entries::read(&data)?;
        let (mut rows, mut hidden, mut paths) = (Vec::new(), Vec::new(), Vec::new());
        for row in 0..entries.len() {
            let entry = entries.entry(row);
            let path = entry.path();
            if entry.mode() == LINK || !self.places.hold(path) {
                continue;
            }
            if u64::from(entry.size()) > FILE {
                return None;
            }
            if private(path) {
                hidden.push((row as u32, seen(path, from)));
                paths.push(path);
            } else {
                rows.push(row as u32);
            }
        }
        // Git alone would do all of the work.
        if rows.is_empty() && !hidden.is_empty() {
            return None;
        }
        let search = self.search(Rows::Tracked(&entries), call.output, enough)?;
        let asked = match hidden.is_empty() {
            true => None,
            false => {
                let git = call.program.map_or(&*call.git, Path::new);
                Some(Asked::new(ask, git, &call.folder, &paths, hidden)?)
            }
        };
        let _inside = Inside::new(&self.call)?;
        let mut attributes = call.attributes(&entries)?;
        let (mut known, mut left) = (Found::default(), Vec::new());
        // Whether a folder was looked at, and which files are as Git left them.
        let mut looked = vec![false; entries.folders.len()];
        let mut same = vec![true; entries.len()];
        let mut step = if enough == usize::MAX {
            rows.len()
        } else {
            FIRST
        };
        if rows.len() < MANY {
            left = std::mem::take(&mut rows);
        }
        let objects = (!rows.is_empty()).then(|| repo.objects()).flatten();
        while !rows.is_empty() && !search.done(&known) {
            let part: Vec<_> = rows.drain(..step.min(rows.len())).collect();
            step *= STEP;
            let mut wanted = vec![false; entries.len()];
            part.iter().for_each(|&row| wanted[row as usize] = true);
            let wanted = |&row: &u32| wanted[row as usize];
            let folders: Vec<_> = (0..looked.len())
                .filter(|&folder| !looked[folder] && entries.files(folder).iter().any(wanted))
                .collect();
            folders.iter().for_each(|&folder| looked[folder] = true);
            // Only Git knows what other attributes do with the bytes of a file.
            let mut usual = true;
            let first = || {
                usual = folders.iter().all(|&folder| {
                    let first = entries.entry(entries.files(folder)[0] as usize);
                    attributes.of(first.path()).is_some()
                });
                usual.then_some(())
            };
            let now = untouched(&entries, &index, folders.clone(), first);
            if !usual {
                return None;
            }
            let Some((now, objects)) = now.zip(objects.as_ref()) else {
                left.extend(part);
                left.append(&mut rows);
                break;
            };
            same.iter_mut()
                .zip(now)
                .for_each(|(same, now)| *same &= now);
            // Such a file has the bytes that a pack holds. With another length Git changed them
            // when it wrote the file.
            let (hits, others) = search.unpacked(&part, |row| {
                let entry = entries.entry(row as usize);
                let small = same[row as usize] && entry.size() <= PACKED;
                let (kind, data) = small.then(|| objects.packed(&entry.id())).flatten()?;
                (kind == BLOB && data.len() == entry.size() as usize).then_some(data)
            })?;
            search.add(hits, &mut attributes, &mut known)?;
            left.extend(others);
        }
        let last = |found: &Found| found.parts.last().map(|part| part.0);
        if search.done(&known) {
            let end = last(&known);
            left.retain(|&row| ask.show != Show::Nothing && Some(row) < end);
        }
        let found = search.run(&left, known, &mut attributes)?;
        // The lines of private files can come behind all that anybody needs.
        let late = |asked: &Asked| {
            search.done(&found)
                && (ask.show == Show::Nothing || last(&found) < Some(asked.files[0].0))
        };
        let asked = asked.filter(|asked| !late(asked));
        let (mut hit, mut parts) = (!found.parts.is_empty(), found.parts);
        if let Some(asked) = asked {
            let (also, more) = asked.answer()?;
            hit |= also;
            parts.extend(more);
            parts.sort_by_key(|part| part.0);
        }
        Some((hit, parts))
    }
}

/// The exit code and the answer. With `enough` the reader takes only so many lines, and what
/// would come behind them can be missing.
pub(crate) fn read(args: &[&str], enough: Option<usize>) -> Option<(u8, Vec<u8>)> {
    let start = Start::new(args)?;
    let (found, parts) = match start.ask.commit {
        Some(word) => start.stored(word)?,
        None => start.tracked(enough.unwrap_or(usize::MAX))?,
    };
    let between: &[u8] = if start.ask.context() { b"--\n" } else { b"" };
    let answer: Vec<_> = parts.into_iter().map(|part| part.1).collect();
    Some((u8::from(!found), answer.join(between)))
}

#[test]
fn counts_skip_ranges_and_count_each_line_once() {
    let rows = b"hit hit\n\nother\nhit";
    for flags in ["-cF", "-cE"] {
        let pattern = if flags == "-cF" { "hit" } else { "^hit" };
        let ask = Ask::new(&[flags, pattern]).unwrap();
        let find = Find::new(&ask, true).unwrap();
        let (n, ranges) = find.select(rows, usize::MAX, &ask, true).unwrap();
        assert_eq!(n, 2);
        assert_eq!(ranges.capacity(), 0);
    }
}
