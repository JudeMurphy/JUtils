//! Which files ripgrep leaves out: ignore files, hidden names and `-g`.
//! None means that a rule needs ripgrep itself.
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read},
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
    Class(bool, Vec<(u8, u8)>),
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
                let mut set = Vec::new();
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
                    set.push((low, high));
                }
                Token::Class(not, set)
            }
            b'\\' => {
                i += 1;
                Token::Byte(*text.get(i - 1)?)
            }
            _ => Token::Byte(b),
        };
        out.push(token);
    }
    // One bit for each token, one for the end and one for a `**/` in front.
    (out.len() < 127).then_some(out)
}

fn within(set: &[(u8, u8)], b: u8) -> bool {
    set.iter().any(|&(low, high)| low <= b && b <= high)
}

/// Has each token its byte?
fn same(tokens: &[Token], text: &[u8]) -> bool {
    let fits = |(token, &b): (&Token, &u8)| match token {
        Token::Byte(want) => b == *want,
        Token::Class(not, set) => within(set, b) != *not,
        Token::Any => b != b'/',
        _ => false,
    };
    tokens.len() == text.len() && tokens.iter().zip(text).all(fits)
}

#[derive(Debug)]
enum Glob {
    Plain(Vec<Token>),
    /// What is in front of the only star and what is behind it.
    Star(Vec<Token>, Vec<Token>),
    Other(Vec<Token>),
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
            _ => Self::Other(all),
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
            Self::Other(all) => follow(all, text),
        }
    }

    /// Steps for one path at most.
    fn work(&self) -> usize {
        let steps = |tokens: &[Token]| {
            let step = |token: &Token| match token {
                Token::Class(_, set) => set.len(),
                _ => 1,
            };
            tokens.iter().map(step).sum::<usize>()
        };
        1 + match self {
            Self::Plain(all) => steps(all),
            Self::Star(head, tail) => steps(head) + steps(tail),
            // Every byte of a path can meet all of them.
            Self::Other(all) => 64 * steps(all),
        }
    }
}

/// Follows every way through the glob at once, so many stars cost no more time than one.
fn follow(glob: &[Token], text: &[u8]) -> bool {
    // Bit i: the text so far fits the first i tokens.
    let mut now = 1u128;
    let mut start = true;
    for at in 0..=text.len() {
        let byte = text.get(at).copied();
        let mut next = 0;
        while now != 0 {
            let i = now.trailing_zeros() as usize;
            now &= now - 1;
            let Some(token) = glob.get(i) else {
                if byte.is_none() {
                    return true;
                }
                continue;
            };
            // A star can be empty, `**/` ends only where a name starts.
            if *token == Token::Star || *token == Token::Before && start {
                now |= 1 << (i + 1);
            }
            let Some(b) = byte else { continue };
            let (stays, goes) = match token {
                Token::Star => (b != b'/', false),
                Token::Before => (true, false),
                Token::Behind if b == b'/' => return true,
                Token::Behind => (false, false),
                Token::Any => (false, b != b'/'),
                Token::Byte(want) => (false, b == *want),
                Token::Class(not, set) => (false, within(set, b) != *not),
            };
            next |= u128::from(stays) << i | u128::from(goes) << (i + 1);
        }
        now = next;
        if now == 0 {
            return false;
        }
        start = byte == Some(b'/');
    }
    false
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
        let slash =
            |token: &Token| matches!(token, Token::Class(not, set) if within(set, b'/') != *not);
        if name && globs.iter().flatten().any(slash) {
            name = false;
            for glob in &mut globs {
                glob.insert(0, Token::Before);
            }
        }
        self.rules.push(Rule {
            globs: globs.into_iter().map(Glob::new).collect(),
            name,
            folder,
            skip,
        });
        Some(())
    }

    /// What each path costs here. ripgrep joins all rules of a file to one search.
    fn work(&self) -> usize {
        let globs = self.others.iter().flat_map(|&i| &self.rules[i].globs);
        64 * usize::from(!self.rules.is_empty()) + globs.map(Glob::work).sum::<usize>()
    }

    fn read(path: &Path) -> Option<Self> {
        let mut bytes = Vec::with_capacity(8 << 10);
        let file = fs::File::open(path);
        match file.and_then(|file| file.take(LARGEST).read_to_end(&mut bytes)) {
            Ok(len) if (len as u64) < LARGEST => {}
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(Self::default()),
            _ => return None,
        }
        let text = String::from_utf8(bytes).ok()?;
        let mut rules = Self::default();
        for line in text.strip_prefix('\u{feff}').unwrap_or(&text).lines() {
            rules.add(line)?;
        }
        (rules.work() <= MOST).then_some(rules)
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
        if has.git {
            // A file instead of a folder leads to a repository elsewhere.
            if !fs::metadata(path.join(".git")).ok()?.is_dir() {
                return None;
            }
            files[3] = Rules::read(&path.join(".git/info/exclude"))?;
        }
        let any = repository || above.as_ref().is_some_and(|above| above.any);
        let mut work = above.as_ref().map_or(0, |above| above.work);
        work += files.iter().map(Rules::work).sum::<usize>();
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

/// Everything that decides about a path.
#[derive(Debug, Default)]
pub(crate) struct Choice {
    globs: Rules,
    hidden: bool,
    /// Git's own list for the user. It starts at the current folder.
    global: Rules,
    current: Vec<u8>,
}

impl Choice {
    pub(crate) fn new(globs: Rules, hidden: bool, all: bool, current: &Path) -> Option<Self> {
        let current = current.to_str()?.as_bytes().to_vec();
        Some(Self {
            globs,
            hidden,
            global: if all { Rules::default() } else { global()? },
            current,
        })
    }

    /// The levels above a folder, given by its absolute path.
    pub(crate) fn above(&self, path: &Path) -> Option<Option<Arc<Level>>> {
        let mut level = None;
        let mut folders: Vec<_> = path.ancestors().skip(1).collect();
        folders.reverse();
        for folder in folders {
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
        ("[a-c]x", "bx", true),
        (&long, &long, true),
        (&long, &long[1..], false),
    ] {
        let tokens = tokens(glob.as_bytes()).unwrap();
        assert_eq!(follow(&tokens, path.as_bytes()), want, "{glob} {path}");
        let glob = Glob::new(tokens);
        assert_eq!(glob.fits(path.as_bytes()), want, "{glob:?} {path}");
    }
    // Both ways to look at a glob with one star or none give the same answer.
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    let (mut yes, mut no) = (0, 0);
    for _ in 0..20_000 {
        let parts = ["a", "b", "/", "?", "*", "[ab]", "[!a]"];
        let glob: String = (0..random(6)).map(|_| parts[random(7)]).collect();
        let text: Vec<u8> = (0..random(7)).map(|_| b"ab/"[random(3)]).collect();
        let Some(tokens) = tokens(glob.as_bytes()) else {
            continue;
        };
        let want = follow(&tokens, &text);
        let own = Glob::new(tokens);
        assert_eq!(own.fits(&text), want, "{glob} {text:?}");
        if !matches!(own, Glob::Other(_)) {
            (yes, no) = (yes + usize::from(want), no + usize::from(!want));
        }
    }
    assert!(yes > 1000 && no > 1000, "{yes} {no}");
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
        // Each part of a class is a step of its own.
        (format!("[{}]x\n", "a-c".repeat(100)).repeat(300), true),
        (format!("[{}]x\n", "a-c".repeat(100)).repeat(320), false),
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
        let name: &[u8] = if text.contains(".x") { b"b/a.x" } else { b"b/a" };
        assert_eq!(rules.judge(name, false), file, "{text}");
        assert_eq!(rules.judge(name, true), folder, "{text}");
    }
}
