//! The arguments of a recursive grep. None leaves the search to macOS grep.
use crate::lines::{Bounds, Lines, Syntax};
use memchr::{memchr, memmem::Finder, memrchr};
use std::ffi::{CStr, CString};

/// Keep ripgrep's pipe status for large CLI searches that can stop early.
pub(crate) const RG_FILE_LIMIT: usize = 64 << 20;

// ripgrep compares these path spellings with ignore rules in its own way.
pub(crate) fn rg_path(path: &str) -> bool {
    !path.starts_with("././") && path != "./." && !path.contains("//")
}

pub(crate) enum Matcher<'a> {
    /// Fixed text, `true` only at the start of a line.
    Text(Finder<'a>, bool),
    Choices(aho_corasick::AhoCorasick),
    Lines(Lines),
}

impl Matcher<'_> {
    /// A place in the first matching line. `rows` starts with a line.
    #[inline]
    pub(crate) fn find(&self, rows: &[u8]) -> Option<usize> {
        match self {
            Self::Text(needle, false) => needle.find(rows),
            Self::Text(needle, true) => needle
                .find_iter(rows)
                .find(|&i| i == 0 || rows[i - 1] == b'\n'),
            Self::Choices(terms) => terms.find(rows).map(|hit| hit.start()),
            Self::Lines(lines) => lines.find(rows),
        }
    }

    /// The answer is sure only for ASCII text.
    pub(crate) fn only_ascii(&self) -> bool {
        matches!(self, Self::Lines(lines) if lines.only_ascii)
    }

    /// The answer for this valid text can depend on the locale.
    pub(crate) fn doubtful(&self, text: &[u8]) -> bool {
        matches!(self, Self::Lines(lines) if lines.doubtful(text))
    }

    /// Without its fixed text nothing can match, whatever the bytes decode to.
    pub(crate) fn absent(&self, bytes: &[u8]) -> bool {
        match self {
            Self::Text(needle, _) => needle.find(bytes).is_none(),
            Self::Choices(terms) => !terms.is_match(bytes),
            Self::Lines(lines) => lines.texts().is_some_and(|all| !all.is_match(bytes)),
        }
    }

    /// The longest of these texts. None when nothing can show that a file has no match.
    pub(crate) fn longest(&self) -> Option<usize> {
        match self {
            Self::Text(needle, _) => Some(needle.needle().len()),
            Self::Choices(terms) => Some(terms.max_pattern_len()),
            Self::Lines(lines) => lines.texts().map(|all| all.max_pattern_len()),
        }
    }
}

pub(crate) struct Request<'a> {
    pub(crate) matcher: Matcher<'a>,
    /// macOS grep reads a file with NUL byte by byte, whatever the locale.
    pub(crate) bytes: Option<Matcher<'a>>,
    /// Decides for plain text in lines that are no valid text, in a UTF-8 locale.
    broken: Option<Lines>,
    pub(crate) roots: Vec<&'a str>,
    pub(crate) list: bool,
    pub(crate) numbered: bool,
    pub(crate) names: bool,
    pub(crate) before: usize,
    pub(crate) after: usize,
    /// `-I` passes over binary files.
    pub(crate) text_only: bool,
    /// Options and patterns for one file in macOS grep.
    pub(crate) single: Vec<&'a str>,
    files: Vec<(CString, bool)>,
    folders: Vec<CString>,
}

/// Option letters that take a value.
const VALUED: &str = "ABCDdefm";

/// The words of a grep command: option letters with their values, then the operands.
pub(crate) type Words<'a> = (Vec<(char, &'a str)>, Vec<&'a str>, Vec<&'a str>);
pub(crate) fn words<'a>(args: &[&'a str]) -> Option<Words<'a>> {
    let (mut short, mut long, mut plain) = (Vec::new(), Vec::new(), Vec::new());
    let mut rest = args.iter().copied();
    while let Some(word) = rest.next() {
        if word == "--" {
            plain.extend(rest);
            break;
        }
        if word.starts_with("--") {
            long.push(word);
        } else if let Some(flags) = word.strip_prefix('-').filter(|f| !f.is_empty()) {
            if !plain.is_empty() && std::env::var_os("POSIXLY_CORRECT").is_some() {
                return None;
            }
            for (i, c) in flags.char_indices() {
                if VALUED.contains(c) {
                    let value = &flags[i + 1..];
                    let value = if value.is_empty() {
                        rest.next()?
                    } else {
                        value
                    };
                    short.push((c, value));
                    break;
                }
                short.push((c, ""));
            }
        } else {
            plain.push(word);
        }
    }
    Some((short, long, plain))
}

/// The lines before or after a match. The last option for that side counts.
pub(crate) fn context(short: &[(char, &str)], side: char) -> Option<usize> {
    let last = short.iter().rev().find(|(c, _)| *c == side || *c == 'C');
    let count = last.map_or(Ok(0), |(_, count)| count.parse::<usize>());
    count.ok().filter(|&n| n <= 1 << 20)
}

pub(crate) fn recursive(args: &[&str]) -> bool {
    words(args).is_some_and(|(short, ..)| short.iter().any(|(c, _)| matches!(c, 'r' | 'R')))
}

impl<'a> Request<'a> {
    pub(crate) fn new(args: &[&'a str], utf8: bool) -> Option<Self> {
        let (short, long, mut roots) = words(args)?;
        let given = |c| short.iter().any(|&(flag, _)| flag == c);
        if !(given('r') || given('R'))
            || short.iter().any(|(c, _)| !"rRnlhHEFGiIxseABC".contains(*c))
            || given('h') && given('H')
            || std::env::var_os("GREP_OPTIONS").is_some()
        {
            return None;
        }
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        for word in long {
            let (name, value) = word.split_once('=')?;
            // Without a locale of its own this process matches names byte by byte.
            if !value.is_ascii() || utf8 && value.contains(['?', '[']) {
                return None;
            }
            match name {
                "--include" | "--exclude" => {
                    files.push((CString::new(value).ok()?, name == "--include"));
                }
                "--exclude-dir" => folders.push(CString::new(value).ok()?),
                "--color" if value == "never" => {}
                _ => return None,
            }
        }
        let syntax = short
            .iter()
            .rev()
            .find_map(|(c, _)| match c {
                'E' => Some(Syntax::Extended),
                'F' => Some(Syntax::Fixed),
                'G' => Some(Syntax::Basic),
                _ => None,
            })
            .unwrap_or(Syntax::Basic);
        let mut patterns: Vec<&str> = short
            .iter()
            .filter_map(|&(c, value)| (c == 'e').then_some(value))
            .collect();
        if patterns.is_empty() {
            if roots.is_empty() {
                return None;
            }
            patterns.push(roots.remove(0));
        }
        // Without a folder macOS grep searches the current one.
        if roots.is_empty() {
            roots.push(".");
        }
        if roots.iter().any(|root| {
            root.is_empty() || root.starts_with('-') || root.ends_with('/') && !folders.is_empty()
        }) || patterns.iter().map(|p| p.len()).sum::<usize>() > 4096
        {
            return None;
        }
        let bounds = if given('x') {
            Bounds::Line
        } else {
            Bounds::Open
        };
        let matcher = Self::matcher(&patterns, syntax, given('i'), bounds, utf8)?;
        let (mut bytes, mut broken) = (None, None);
        if utf8 && matches!(matcher, Matcher::Lines(_)) {
            bytes = Some(Self::matcher(&patterns, syntax, given('i'), bounds, false)?);
        } else if utf8 {
            broken = Some(Lines::like_grep(&patterns, syntax, false, bounds)?);
        }
        let (before, after) = (context(&short, 'B')?, context(&short, 'A')?);
        let mut single = vec![if given('h') { "-h" } else { "-H" }];
        for &(c, count) in short.iter().filter(|(c, _)| "ABC".contains(*c)) {
            single.extend([["-A", "-B", "-C"][c as usize - 'A' as usize], count]);
        }
        for (c, word) in [
            ('n', "-n"),
            ('l', "-l"),
            ('i', "-i"),
            ('I', "-I"),
            ('x', "-x"),
            ('s', "-s"),
        ] {
            single.extend(given(c).then_some(word));
        }
        single.push(match syntax {
            Syntax::Extended | Syntax::Ripgrep => "-E",
            Syntax::Fixed => "-F",
            Syntax::Basic => "-G",
        });
        single.extend(patterns.iter().flat_map(|&p| ["-e", p]));
        single.push("--");
        Some(Self {
            matcher,
            bytes,
            broken,
            roots,
            list: given('l'),
            numbered: given('n'),
            names: !given('h'),
            before,
            after,
            text_only: given('I'),
            single,
            files,
            folders,
        })
    }

    /// A place in the first matching line of text, whatever its bytes are.
    pub(crate) fn find(&self, rows: &[u8]) -> Option<usize> {
        let Some(broken) = &self.broken else {
            return self.matcher.find(rows);
        };
        let mut at = 0;
        loop {
            let hit = at + self.matcher.find(rows.get(at..)?)?;
            let start = memrchr(b'\n', &rows[at..hit]).map_or(at, |i| at + i + 1);
            let end = memchr(b'\n', &rows[hit..]).map_or(rows.len(), |i| hit + i);
            let line = &rows[start..end];
            if std::str::from_utf8(line).is_ok() || broken.find(line).is_some() {
                return Some(hit);
            }
            at = end + 1;
        }
    }

    /// A line could not be judged, so the answers are not sure.
    pub(crate) fn failed(&self) -> bool {
        matches!(&self.matcher, Matcher::Lines(lines) if lines.failed())
            || self.broken.as_ref().is_some_and(Lines::failed)
    }

    pub(crate) fn matcher(
        patterns: &[&'a str],
        syntax: Syntax,
        fold: bool,
        bounds: Bounds,
        utf8: bool,
    ) -> Option<Matcher<'a>> {
        if let &[pattern] = patterns
            && !fold
            && bounds == Bounds::Open
        {
            let prefix = syntax != Syntax::Fixed && pattern.starts_with('^');
            let text = if prefix { &pattern[1..] } else { pattern };
            if (syntax == Syntax::Fixed || crate::records::literal(text))
                && pattern.is_ascii()
                && !text.is_empty()
                && !text.contains(['\n', '\0'])
            {
                return Some(Matcher::Text(Finder::new(text), prefix));
            }
            // For literal alternatives the prefilter already decides the whole match.
            if syntax == Syntax::Ripgrep
                && pattern.contains('|')
                && pattern.split('|').all(|s| !s.is_empty() && crate::records::literal(s))
            {
                let terms = aho_corasick::AhoCorasick::new(pattern.split('|')).ok()?;
                return Some(Matcher::Choices(terms));
            }
        }
        Some(Matcher::Lines(if utf8 {
            Lines::like_grep(patterns, syntax, fold, bounds)?
        } else {
            Lines::new(patterns, syntax, fold, bounds, false)?
        }))
    }

    /// The last rule that fits decides, as in macOS grep.
    pub(crate) fn wants_file(&self, path: &[u8]) -> bool {
        if self.files.is_empty() {
            return true;
        }
        let Ok(path) = CString::new(path) else {
            return false;
        };
        let bytes = path.to_bytes_with_nul();
        let name = memrchr(b'/', bytes).map_or(0, |i| i + 1);
        let name = CStr::from_bytes_with_nul(&bytes[name..]).unwrap_or(&path);
        self.files
            .iter()
            .rev()
            .find(|(rule, _)| fits(rule, &path) || fits(rule, name))
            .map_or(!self.files.iter().any(|&(_, include)| include), |r| r.1)
    }

    pub(crate) fn wants_folder(&self, path: &[u8]) -> bool {
        if self.folders.is_empty() {
            return true;
        }
        let name = memrchr(b'/', path).map_or(path, |i| &path[i + 1..]);
        let (Ok(path), Ok(name)) = (CString::new(path), CString::new(name)) else {
            return false;
        };
        !self
            .folders
            .iter()
            .any(|rule| fits(rule, &path) || fits(rule, &name))
    }
}

fn fits(rule: &CStr, name: &CStr) -> bool {
    // SAFETY: both strings end with NUL and stay alive for the call.
    unsafe { libc::fnmatch(rule.as_ptr(), name.as_ptr(), 0) == 0 }
}
