//! Which files ripgrep leaves out: ignore files, hidden names and `-g`.
//! None means that a rule needs ripgrep itself.
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

/// ripgrep reads a larger ignore file itself, line by line.
const LARGEST: u64 = 1 << 20;
/// A checkout can bring any number of rules, also in folders inside each other. With more steps for
/// one path than this ripgrep is faster. The largest real ignore files need a third.
const MOST: usize = 32_000;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Byte(u8),
    Any,
    Star,
    /// `**/` at the start or after a slash.
    Before,
    /// `/**` at the end.
    Behind,
    /// ASCII characters as bits. With `true` it stands for all others.
    Class(bool, u128),
}

impl Token {
    /// Whether this stands for one byte, and for this one.
    fn takes(&self, b: u8) -> bool {
        match *self {
            Self::Byte(want) => b == want,
            Self::Class(not, set) => (b.is_ascii() && set >> b & 1 == 1) != not,
            Self::Any => b != b'/',
            Self::Star | Self::Before | Self::Behind => false,
        }
    }
}

/// The alternatives of all braces, written out.
fn braces(text: &[u8], all: &mut Vec<Vec<u8>>) -> Option<()> {
    let Some(open) = text.iter().position(|&b| b == b'{') else {
        all.push(text.to_vec());
        return (!text.contains(&b'}') && all.len() <= 64).then_some(());
    };
    // Classes and escapes can hide a brace, and `**` looks at its neighbours.
    if text.iter().any(|b| b"[\\".contains(b)) || text.windows(2).any(|w| w == b"**") {
        return None;
    }
    let (mut depth, mut from) = (0, open + 1);
    let mut parts = Vec::new();
    for (i, &b) in text.iter().enumerate().skip(open + 1) {
        match b {
            b'{' => depth += 1,
            b',' | b'}' if depth == 0 => {
                if i == from {
                    return None;
                }
                parts.push(&text[from..i]);
                from = i + 1;
                if b == b'}' {
                    for part in parts {
                        braces(&[&text[..open], part, &text[from..]].concat(), all)?;
                    }
                    return Some(());
                }
            }
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn tokens(text: &[u8]) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = text.get(i) {
        i += 1;
        let token = match b {
            b'?' => Token::Any,
            b'*' if text.get(i) != Some(&b'*') => Token::Star,
            b'*' => {
                i += 1;
                let next = text.get(i);
                match (i, next) {
                    (2, None) => return None,
                    (2, Some(b'/')) => {
                        i += 1;
                        Token::Before
                    }
                    (3.., None | Some(b'/')) if text[i - 3] == b'/' => {
                        i += 1;
                        match out.pop()? {
                            Token::Byte(b'/') if next.is_none() => Token::Behind,
                            Token::Byte(b'/') => {
                                out.push(Token::Byte(b'/'));
                                Token::Before
                            }
                            // One `**/` directly after another.
                            _ => return None,
                        }
                    }
                    _ => Token::Star,
                }
            }
            b'[' => {
                let not = matches!(text.get(i), Some(b'!' | b'^'));
                i += usize::from(not);
                let mut set = 0;
                let start = i;
                loop {
                    let low = *text.get(i)?;
                    i += 1;
                    if low == b']' && i > start + 1 {
                        break;
                    }
                    let mut high = low;
                    if text.get(i) == Some(&b'-') && text.get(i + 1) != Some(&b']') {
                        high = *text.get(i + 1)?;
                        i += 2;
                    }
                    if low > high || !low.is_ascii() || !high.is_ascii() || low == b'\\' {
                        return None;
                    }
                    set |= u128::MAX >> (127 - (high - low)) << low;
                }
                Token::Class(not, set)
            }
            b'\\' => {
                i += 1;
                Token::Byte(*text.get(i - 1)?)
            }
            _ => Token::Byte(b),
        };
        // Several stars in a row are one.
        if token != Token::Star || out.last() != Some(&token) {
            out.push(token);
        }
    }
    // One bit for each token, one for the end and one for a `**/` in front.
    (out.len() < 127).then_some(out)
}

/// Has each token its byte?
fn same(tokens: &[Token], text: &[u8]) -> bool {
    tokens.len() == text.len() && tokens.iter().zip(text).all(|(token, &b)| token.takes(b))
}

/// A glob with several stars or a `**` form. All ways through it are followed at once: bit i says
/// that the text so far fits the first i tokens. So a byte costs the same with any glob.
#[derive(Debug)]
struct Ways {
    /// The tokens that stand for this byte.
    takes: Box<[u128; 256]>,
    star: u128,
    before: u128,
    behind: u128,
    end: u128,
}

impl Ways {
    fn new(glob: &[Token]) -> Self {
        let mut ways = Self {
            takes: Box::new([0; 256]),
            star: 0,
            before: 0,
            behind: 0,
            end: 1 << glob.len(),
        };
        for (i, token) in glob.iter().enumerate() {
            let place = match token {
                Token::Star => &mut ways.star,
                Token::Before => &mut ways.before,
                Token::Behind => &mut ways.behind,
                Token::Byte(b) => &mut ways.takes[usize::from(*b)],
                Token::Any | Token::Class(..) => {
                    for b in (0..=255).filter(|&b| token.takes(b)) {
                        ways.takes[usize::from(b)] |= 1 << i;
                    }
                    continue;
                }
            };
            *place |= 1 << i;
        }
        ways
    }

    fn fit(&self, text: &[u8]) -> bool {
        let mut start = true;
        let mut now = self.skip(1, start);
        for &b in text {
            start = b == b'/';
            if start && now & self.behind != 0 {
                return true;
            }
            let stay = if start {
                self.before
            } else {
                self.before | self.star
            };
            now = now & stay | (now & self.takes[usize::from(b)]) << 1;
            if now == 0 {
                return false;
            }
            now = self.skip(now, start);
        }
        now & self.end != 0
    }

    /// A star can be empty, `**/` ends only where a name starts.
    fn skip(&self, mut now: u128, start: bool) -> u128 {
        let empty = if start {
            self.before | self.star
        } else {
            self.star
        };
        loop {
            let more = now | (now & empty) << 1;
            if more == now {
                return now;
            }
            now = more;
        }
    }
}

#[derive(Debug)]
enum Glob {
    Plain(Vec<Token>),
    /// What is in front of the only star and what is behind it.
    Star(Vec<Token>, Vec<Token>),
    Other(Ways),
}

impl Glob {
    fn new(mut all: Vec<Token>) -> Self {
        let star = |&i: &usize| matches!(all[i], Token::Star | Token::Before | Token::Behind);
        let mut stars = (0..all.len()).filter(star);
        match (stars.next(), stars.next()) {
            (None, _) => Self::Plain(all),
            (Some(i), None) if all[i] == Token::Star => {
                let tail = all.split_off(i + 1);
                all.pop();
                Self::Star(all, tail)
            }
            _ => Self::Other(Ways::new(&all)),
        }
    }

    fn fits(&self, text: &[u8]) -> bool {
        match self {
            Self::Plain(all) => same(all, text),
            Self::Star(head, tail) => {
                let end = text.len().checked_sub(tail.len());
                end.is_some_and(|end| {
                    end >= head.len()
                        && same(tail, &text[end..])
                        && same(head, &text[..head.len()])
                        && !text[head.len()..end].contains(&b'/')
                })
            }
            Self::Other(ways) => ways.fit(text),
        }
    }

    /// Steps for one path, about a nanosecond each.
    fn work(&self) -> usize {
        1 + match self {
            Self::Plain(all) => all.len(),
            Self::Star(head, tail) => head.len() + tail.len(),
            // Four for each byte of a path of 64.
            Self::Other(_) => 256,
        }
    }
}

#[derive(Debug)]
struct Rule {
    globs: Vec<Glob>,
    /// The globs are meant for the name alone.
    name: bool,
    folder: bool,
    skip: bool,
}

/// The last rule for everything and the last one for folders.
type Last = [Option<usize>; 2];

/// One ignore file or all `-g` options. The last rule that fits decides.
#[derive(Debug, Default)]
pub(crate) struct Rules {
    rules: Vec<Rule>,
    /// Rules for one name or one extension, found without trying each.
    names: HashMap<Vec<u8>, Last>,
    ends: HashMap<Vec<u8>, Last>,
    others: Vec<usize>,
    /// Steps for one path at most. ripgrep joins all rules of a file to one search.
    work: usize,
}

impl Rules {
    pub(crate) fn add(&mut self, line: &str) -> Option<()> {
        if line.starts_with('#') {
            return Some(());
        }
        let line = if line.ends_with("\\ ") {
            line
        } else {
            line.trim_end()
        };
        if line.is_empty() {
            return Some(());
        }
        let (mut line, mut skip, mut fixed) = (line, true, false);
        if line.starts_with("\\!") || line.starts_with("\\#") {
            line = &line[1..];
        } else {
            if let Some(rest) = line.strip_prefix('!') {
                (line, skip) = (rest, false);
            }
            if let Some(rest) = line.strip_prefix('/') {
                (line, fixed) = (rest, true);
            }
        }
        let folder = line.ends_with('/');
        line = line.strip_suffix('/').unwrap_or(line);
        if line.is_empty() || line.ends_with('\\') {
            return None;
        }
        let mut name = !fixed && !line.contains('/');
        let mut text = line.to_owned();
        if text.ends_with("/**") {
            text.push_str("/*");
        }
        let mut written = Vec::new();
        braces(text.as_bytes(), &mut written)?;
        let mut globs: Vec<_> = written
            .iter()
            .map(|text| tokens(text))
            .collect::<Option<_>>()?;
        let index = self.rules.len();
        for (text, glob) in written.iter().zip(&globs) {
            let plain = |text: &[u8]| !text.iter().any(|b| b"*?[\\".contains(b));
            let end = text.strip_prefix(b"*.").filter(|e| !e.contains(&b'.'));
            if name && plain(text) {
                self.names.entry(text.clone()).or_default()[usize::from(folder)] = Some(index);
            } else if let Some(end) = end.filter(|end| name && plain(end)) {
                self.ends.entry(end.to_vec()).or_default()[usize::from(folder)] = Some(index);
            } else if self.others.last() != Some(&index) {
                debug_assert!(!glob.is_empty());
                self.others.push(index);
            }
        }
        // `[!x]` can be a slash too, then the folders above count.
        let slash = |token: &Token| matches!(token, Token::Class(..)) && token.takes(b'/');
        if name && globs.iter().flatten().any(slash) {
            name = false;
            for glob in &mut globs {
                glob.insert(0, Token::Before);
            }
        }
        let globs: Vec<_> = globs.into_iter().map(Glob::new).collect();
        if index == 0 {
            self.work = 64;
        }
        if self.others.last() == Some(&index) {
            self.work += globs.iter().map(Glob::work).sum::<usize>();
        }
        self.rules.push(Rule {
            globs,
            name,
            folder,
            skip,
        });
        Some(())
    }

    fn read(path: &Path) -> Option<Self> {
        let text = match text(path) {
            Ok(text) => text?,
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(Self::default()),
            Err(_) => return None,
        };
        let mut rules = Self::default();
        for line in text.strip_prefix('\u{feff}').unwrap_or(&text).lines() {
            rules.add(line)?;
            if rules.work > MOST {
                return None;
            }
        }
        Some(rules)
    }

    /// `path` is relative to the place of the rules. True leaves it out, false takes it.
    pub(crate) fn judge(&self, path: &[u8], folder: bool) -> Option<bool> {
        if self.rules.is_empty() {
            return None;
        }
        let name = memchr::memrchr(b'/', path).map_or(path, |i| &path[i + 1..]);
        let end = memchr::memrchr(b'.', name).map(|i| &name[i + 1..]);
        let last = |rules: Option<&Last>| {
            let [all, folders] = *rules?;
            if folder { all.max(folders) } else { all }
        };
        let known = last(self.names.get(name)).max(last(end.and_then(|end| self.ends.get(end))));
        let mut others = self.others.iter().rev().copied();
        let found = others
            .by_ref()
            .take_while(|&i| known.is_none_or(|known| i > known))
            .find(|&i| {
                let rule = &self.rules[i];
                let text = if rule.name { name } else { path };
                (folder || !rule.folder) && rule.globs.iter().any(|glob| glob.fits(text))
            });
        found.or(known).map(|i| self.rules[i].skip)
    }

    /// The meaning of `-g`: a glob takes files, one with `!` leaves them out.
    fn chosen(&self, path: &[u8], folder: bool) -> Option<bool> {
        self.judge(path, folder).map(|takes| !takes).or_else(|| {
            let some = !folder && self.rules.iter().any(|rule| rule.skip);
            some.then_some(true)
        })
    }
}

/// The rules of one folder and of all folders above it.
#[derive(Debug)]
pub(crate) struct Level {
    above: Option<Arc<Level>>,
    /// Length of the absolute path of this folder with its slash.
    start: usize,
    /// `.rgignore`, `.ignore`, `.gitignore` and `.git/info/exclude`.
    files: [Rules; 4],
    repository: bool,
    /// This folder or one above it holds a repository.
    any: bool,
    /// Of all these rules for one path.
    work: usize,
}

pub(crate) const FILES: [&str; 3] = [".rgignore", ".ignore", ".gitignore"];

/// What the listing of a folder says about its rules.
#[derive(Clone, Copy, Default)]
pub(crate) struct Present {
    pub(crate) files: [bool; 3],
    pub(crate) git: bool,
    pub(crate) jj: bool,
    /// Such a name in capitals. ripgrep reads it with `--sort` and not without.
    pub(crate) odd: bool,
}

impl Present {
    pub(crate) fn note(&mut self, name: &[u8]) {
        for (file, seen) in FILES.iter().zip(&mut self.files) {
            *seen |= name == file.as_bytes();
        }
        self.git |= name == b".git";
        self.jj |= name == b".jj";
        let mut known = FILES.iter().chain(&[".git", ".jj"]);
        self.odd |= known.any(|&n| name != n.as_bytes() && name.eq_ignore_ascii_case(n.as_bytes()));
    }
}

/// The text of a file, or nothing when ripgrep has to read it itself. That one also waits until
/// somebody writes into a pipe with such a name.
fn text(path: &Path) -> std::io::Result<Option<String>> {
    // To open a pipe would let somebody go who waits there for ripgrep.
    if !fs::metadata(path)?.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(8 << 10);
    let mut options = fs::OpenOptions::new();
    let file = options
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let plain = file.metadata()?.is_file();
    let size = file.take(LARGEST).read_to_end(&mut bytes)?;
    let whole = plain && (size as u64) < LARGEST;
    Ok(String::from_utf8(bytes).ok().filter(|_| whole))
}

/// The folder in which ripgrep looks for `info/exclude`. A file instead of `.git` leads to a
/// repository elsewhere, for a worktree. If it does not, ripgrep goes on without that list.
fn repository_of(git: PathBuf) -> Option<Option<PathBuf>> {
    if fs::metadata(&git).ok()?.is_dir() {
        return Some(Some(git));
    }
    let line = |text: Option<String>| text?.lines().next().map(str::to_owned);
    let place = line(text(&git).ok()?)?;
    let place = PathBuf::from(place.strip_prefix("gitdir: ")?);
    // ripgrep looks for such a place from the current folder.
    if !place.is_absolute() {
        return None;
    }
    let common = match text(&place.join("commondir")) {
        Ok(common) => line(common)?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    (common.starts_with(['.', '/'])).then(|| Some(place.join(common)))
}

impl Level {
    /// `path` is absolute and ends with a slash.
    pub(crate) fn below(above: Option<Arc<Level>>, path: &Path, has: Present) -> Option<Arc<Self>> {
        if has.odd {
            return None;
        }
        let repository = has.git || has.jj;
        let start = path.as_os_str().len();
        if let Some(above) = &above
            && !repository
            && has.files == [false; 3]
        {
            // Nothing new here. The rules above count their own way to the path.
            return Some(above.clone());
        }
        let mut files: [Rules; 4] = Default::default();
        for ((rules, name), seen) in files.iter_mut().zip(FILES).zip(has.files) {
            if seen {
                *rules = Rules::read(&path.join(name))?;
            }
        }
        if has.git
            && let Some(git) = repository_of(path.join(".git"))?
        {
            files[3] = Rules::read(&git.join("info/exclude"))?;
        }
        let any = repository || above.as_ref().is_some_and(|above| above.any);
        let mut work = above.as_ref().map_or(0, |above| above.work);
        work += files.iter().map(|rules| rules.work).sum::<usize>();
        (work <= MOST).then(|| {
            Arc::new(Self {
                above,
                start,
                files,
                repository,
                any,
                work,
            })
        })
    }
}

const MARKDOWN: &[&str] = &[
    "*.markdown",
    "*.md",
    "*.mdown",
    "*.mdwn",
    "*.mdx",
    "*.mkd",
    "*.mkdn",
];

/// What ripgrep 15.2 and 16.0 take for these types. They know many more, which are for them.
const TYPES: &[(&str, &[&str])] = &[
    ("css", &["*.css", "*.scss"]),
    ("go", &["*.go"]),
    ("html", &["*.ejs", "*.htm", "*.html"]),
    ("java", &["*.java", "*.jsp", "*.jspx", "*.properties"]),
    ("js", &["*.cjs", "*.js", "*.jsx", "*.mjs", "*.vue"]),
    ("json", &["*.json", "*.sarif", "composer.lock"]),
    ("kotlin", &["*.kt", "*.kts"]),
    ("markdown", MARKDOWN),
    ("md", MARKDOWN),
    ("py", &["*.py", "*.pyi"]),
    ("python", &["*.py", "*.pyi"]),
    ("rust", &["*.rs"]),
    ("sql", &["*.psql", "*.sql"]),
    ("swift", &["*.swift"]),
    ("toml", &["*.toml", "Cargo.lock"]),
    ("ts", &["*.cts", "*.mts", "*.ts", "*.tsx"]),
    ("txt", &["*.txt"]),
    ("typescript", &["*.cts", "*.mts", "*.ts", "*.tsx"]),
    ("vue", &["*.vue"]),
    ("yaml", &["*.yaml", "*.yml"]),
];

/// The names of files that belong to a type.
pub(crate) fn kind(name: &str) -> Option<&'static [&'static str]> {
    let (_, globs) = TYPES.iter().find(|(known, _)| *known == name)?;
    Some(globs)
}

#[test]
fn file_types_are_those_of_ripgrep() {
    // An installation without ripgrep has nothing to compare with.
    let Ok(list) = std::process::Command::new("rg").arg("--type-list").output() else {
        return;
    };
    let list = String::from_utf8(list.stdout).unwrap();
    for (name, globs) in TYPES {
        let line = format!("{name}: {}", globs.join(", "));
        assert!(list.lines().any(|known| known == line), "{line}");
    }
}

/// Everything that decides about a path.
#[derive(Debug, Default)]
pub(crate) struct Choice {
    globs: Rules,
    /// A name or `*` with an ending. Only for files.
    types: Vec<&'static str>,
    hidden: bool,
    /// Git's own list for the user. It starts at the current folder.
    global: Rules,
    current: Vec<u8>,
}

impl Choice {
    pub(crate) fn new(
        globs: Rules,
        types: Vec<&'static str>,
        hidden: bool,
        all: bool,
        current: &Path,
    ) -> Option<Self> {
        let current = current.to_str()?.as_bytes().to_vec();
        Some(Self {
            globs,
            types,
            hidden,
            global: if all { Rules::default() } else { global()? },
            current,
        })
    }

    /// The levels above a folder, given by its absolute path. `known` keeps them for the next one.
    pub(crate) fn above(
        &self,
        path: &Path,
        known: &mut HashMap<PathBuf, Arc<Level>>,
    ) -> Option<Option<Arc<Level>>> {
        let mut level = None;
        let mut folders: Vec<_> = path.ancestors().skip(1).collect();
        folders.reverse();
        for folder in folders {
            if let Some(seen) = known.get(folder) {
                level = Some(seen.clone());
                continue;
            }
            let place = folder.to_owned();
            let mut has = Present::default();
            for name in FILES.iter().copied().chain([".git", ".jj"]) {
                if folder.join(name).symlink_metadata().is_ok() {
                    has.note(name.as_bytes());
                }
            }
            let mut folder = folder.as_os_str().to_owned();
            if folder != "/" {
                folder.push("/");
            }
            level = Some(Level::below(level, Path::new(&folder), has)?);
            known.insert(place, level.clone()?);
        }
        Some(level)
    }

    /// `path` is absolute, `shown` is how the user sees it.
    pub(crate) fn wants(
        &self,
        level: Option<&Level>,
        path: &[u8],
        shown: &[u8],
        folder: bool,
    ) -> bool {
        // These rules start at the current folder and see the path as it was given.
        // ripgrep compares it byte by byte and takes away one slash.
        let mut local = shown;
        for _ in 0..2 {
            local = local.strip_prefix(b"./").unwrap_or(local);
        }
        if local.contains(&b'/')
            && let Some(rest) = local.strip_prefix(&self.current[..])
        {
            local = rest.strip_prefix(b"/").unwrap_or(rest);
        }
        if !self.globs.rules.is_empty()
            && let Some(skip) = self.globs.chosen(local, folder)
        {
            return !skip;
        }
        // A rule of the first kind counts more than one of the second, however deep.
        let mut verdicts = [None; 4];
        let any = level.is_some_and(|level| level.any);
        let mut left = !any;
        let mut next = level;
        while let Some(level) = next {
            for (i, verdict) in verdicts.iter_mut().enumerate() {
                if verdict.is_none() && (i < 2 || !left) {
                    *verdict = level.files[i].judge(&path[level.start..], folder);
                }
            }
            left |= level.repository;
            next = level.above.as_deref();
        }
        let mut skip = verdicts.into_iter().flatten().next();
        if skip.is_none() && any {
            skip = self.global.judge(local, folder);
        }
        let name = memchr::memrchr(b'/', path).map_or(path, |i| &path[i + 1..]);
        if !folder && !self.types.is_empty() && skip != Some(true) {
            // A file of a chosen type is taken even with a hidden name.
            return self.types.iter().any(|glob| match glob.strip_prefix('*') {
                Some(end) => name.ends_with(end.as_bytes()),
                None => name == glob.as_bytes(),
            });
        }
        !skip.unwrap_or(!self.hidden && name.first() == Some(&b'.'))
    }
}

fn global() -> Option<Rules> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    // Another place for the list is named in Git's settings.
    let settings = [
        home.as_ref().map(|home| home.join(".gitconfig")),
        config.as_ref().map(|config| config.join("git/config")),
    ];
    for path in settings.into_iter().flatten() {
        match fs::read(path) {
            Ok(text)
                if !text
                    .to_ascii_lowercase()
                    .windows(12)
                    .any(|w| w == b"excludesfile") => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    config.map_or_else(
        || Some(Rules::default()),
        |config| Rules::read(&config.join("git/ignore")),
    )
}

#[test]
fn globs_fit_whole_paths_at_their_edges() {
    let long = "a".repeat(126);
    for (glob, path, want) in [
        ("*", "", true),
        ("*", "a", true),
        ("*", "a/b", false),
        ("?", "", false),
        ("?", "/", false),
        ("a*", "a", true),
        ("a*b*c", "abcbc", true),
        ("a*b*c", "abcb", false),
        ("*a", "ba/a", false),
        ("**/a", "a", true),
        ("**/a", "b/c/a", true),
        ("**/a", "ba", false),
        ("a/**/b", "a/b", true),
        ("a/**/b", "a/c/d/b", true),
        ("a/**/b", "ab", false),
        ("a/**/b", "a/cb", false),
        ("a/**", "a", false),
        ("a/**", "a/", true),
        ("a/**", "a/b/c", true),
        ("[!a]", "/", true),
        ("[!a]", "", false),
        ("[a-c]x", "cx", true),
        ("[a-c]x", "dx", false),
        ("[!\0-~]", "\u{7f}", true),
        ("a***b", "a.b", true),
        (&long, &long, true),
        (&long, &long[1..], false),
    ] {
        let tokens = tokens(glob.as_bytes()).unwrap();
        assert_eq!(
            Ways::new(&tokens).fit(path.as_bytes()),
            want,
            "{glob} {path}"
        );
        let glob = Glob::new(tokens);
        assert_eq!(glob.fits(path.as_bytes()), want, "{glob:?} {path}");
    }
    /// What a glob means, one way after the other.
    fn slow(glob: &[Token], text: &[u8], start: bool) -> bool {
        let Some((token, rest)) = glob.split_first() else {
            return text.is_empty();
        };
        let next = text.split_first();
        match token {
            Token::Star => {
                slow(rest, text, start)
                    || next.is_some_and(|(&b, text)| b != b'/' && slow(glob, text, false))
            }
            Token::Before => {
                start && slow(rest, text, start)
                    || next.is_some_and(|(&b, text)| slow(glob, text, b == b'/'))
            }
            Token::Behind => text.first() == Some(&b'/'),
            one => next.is_some_and(|(&b, text)| one.takes(b) && slow(rest, text, b == b'/')),
        }
    }
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    let mut seen = [[0; 2]; 2];
    for _ in 0..20_000 {
        let parts = [
            "a", "b", "/", "?", "*", "[ab]", "[!a]", "**/", "/**", "[+-.b-z]",
        ];
        let glob: String = (0..random(7)).map(|_| parts[random(10)]).collect();
        let text: Vec<u8> = (0..random(7)).map(|_| b"ab/"[random(3)]).collect();
        let Some(tokens) = tokens(glob.as_bytes()) else {
            continue;
        };
        let want = slow(&tokens, &text, true);
        assert_eq!(Ways::new(&tokens).fit(&text), want, "{glob} {text:?}");
        let own = Glob::new(tokens);
        assert_eq!(own.fits(&text), want, "{glob} {text:?}");
        seen[usize::from(matches!(own, Glob::Other(_)))][usize::from(want)] += 1;
    }
    assert!(seen.as_flattened().iter().all(|&n| n > 500), "{seen:?}");
    // Longer globs are left to ripgrep.
    assert_eq!(tokens(&[b'a'; 127]), None);
    assert_eq!(tokens(&[b'?'; 100_000]), None);
}

#[test]
fn an_ignore_file_that_would_slow_down_every_path_is_left_to_ripgrep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rules");
    for (text, known) in [
        // A glob with two stars and two letters takes 257 steps, a path of five letters 6.
        ("*a*b\n/ab/cd\n".repeat(120), true),
        ("*a*b\n".repeat(125), false),
        ("/ab/cd\n".repeat(5400), false),
        // Letters behind a star count, for all of them can fit to the last one.
        (format!("*{}bc\n", "a".repeat(119)).repeat(250), true),
        (format!("*{}bc\n", "a".repeat(119)).repeat(270), false),
        (format!("[{}]x\n", "a-c".repeat(100)).repeat(320), true),
        ("*.a\nb\n".repeat(5000), true),
        ("#".repeat(LARGEST as usize), false),
    ] {
        fs::write(&path, &text).unwrap();
        assert_eq!(Rules::read(&path).is_some(), known, "{:.20}", text);
    }
    // Folders inside each other count together.
    let mut level = None;
    let mut place = dir.path().to_owned();
    for depth in 1..=9 {
        place.push("in");
        fs::create_dir(&place).unwrap();
        fs::write(place.join(".gitignore"), "*a*b\n".repeat(15)).unwrap();
        let mut has = Present::default();
        has.note(b".gitignore");
        level = Level::below(level, &place.join(""), has);
        assert_eq!(level.is_some(), depth < 9, "{depth}");
    }
}

#[test]
fn the_last_rule_for_a_name_decides() {
    for (text, file, folder) in [
        ("a\n!a/\n", Some(true), Some(false)),
        ("!a/\na\n", Some(true), Some(true)),
        ("a/\n!a\n", Some(false), Some(false)),
        ("a/\n", None, Some(true)),
        ("*.x/\n!*.x\n*.x/\n", Some(false), Some(true)),
        ("*.x\na.x/\n!a.x/\n", Some(true), Some(false)),
        ("a\n!?/\n", Some(true), Some(false)),
    ] {
        let mut rules = Rules::default();
        text.lines().for_each(|line| rules.add(line).unwrap());
        let name: &[u8] = if text.contains(".x") {
            b"b/a.x"
        } else {
            b"b/a"
        };
        assert_eq!(rules.judge(name, false), file, "{text}");
        assert_eq!(rules.judge(name, true), folder, "{text}");
    }
}
