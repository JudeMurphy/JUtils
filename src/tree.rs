//! The arguments of a recursive grep. None leaves the search to macOS grep.
use crate::lines::{Bounds, Lines, Syntax, Texts};
use memchr::{memchr, memmem::Finder, memrchr};
use std::ffi::CString;

/// Keep ripgrep's pipe status for large CLI searches that can stop early.
pub(crate) const RG_FILE_LIMIT: usize = 64 << 20;

// ripgrep compares these path spellings with ignore rules in its own way.
pub(crate) fn rg_path(path: &str) -> bool {
    !path.starts_with("././") && path != "./." && !path.contains("//")
}

pub(crate) enum Matcher<'a> {
    /// Fixed text, `true` only at the start of a line.
    Text(Finder<'a>, bool),
    Choices(Texts),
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
            Self::Choices(terms) => terms.find(rows),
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
            Self::Choices(terms) => Some(terms.all.max_pattern_len()),
            Self::Lines(lines) => lines.texts().map(|texts| texts.all.max_pattern_len()),
        }
    }

    /// With `-o` it knows the matches in a line.
    pub(crate) fn parted(&self) -> Option<&Lines> {
        match self {
            Self::Lines(lines) if lines.parted => Some(lines),
            _ => None,
        }
    }

    /// It knows them in a large file sooner than macOS grep.
    pub(crate) fn quick(&self) -> bool {
        self.parted().is_some_and(Lines::quick)
    }

    /// A line could not be judged, so the answers are not sure.
    pub(crate) fn failed(&self) -> bool {
        matches!(self, Self::Lines(lines) if lines.failed())
    }
}

pub(crate) struct Request<'a> {
    pub(crate) matcher: Matcher<'a>,
    pub(crate) utf8: bool,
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
    /// `-s` says nothing about a path that cannot be read.
    pub(crate) silent: bool,
    /// Options and patterns for one file in macOS grep.
    pub(crate) single: Vec<&'a str>,
    /// The same for a folder.
    pub(crate) below: Vec<&'a str>,
    files: Vec<(Rule, bool)>,
    folders: Vec<Rule>,
}

/// A rule for names, such as `*.rs`.
enum Rule {
    /// `*` and plain text, so only the end counts.
    End(Vec<u8>),
    Other(CString),
}

impl Rule {
    fn new(text: &str) -> Option<Self> {
        Some(match text.strip_prefix('*') {
            Some(end) if !end.contains(['*', '?', '[', '\\']) => Self::End(end.into()),
            _ => Self::Other(CString::new(text).ok()?),
        })
    }

    /// Fits the path or its last part.
    fn fits(&self, path: &[u8], last: &[u8]) -> bool {
        let rule = match self {
            Self::End(end) => return path.ends_with(end) || last.ends_with(end),
            Self::Other(rule) => rule,
        };
        [path, last].into_iter().any(|text| {
            // SAFETY: both strings end with NUL and stay alive for the call.
            let fits = |text| unsafe { libc::fnmatch(rule.as_ptr(), text, 0) == 0 };
            CString::new(text).is_ok_and(|text| fits(text.as_ptr()))
        })
    }
}

/// What stands behind the last `/`.
fn last(path: &[u8]) -> &[u8] {
    &path[memrchr(b'/', path).map_or(0, |i| i + 1)..]
}

/// Option letters that take a value.
const VALUED: &str = "ABCDdefm";

/// The words of a grep command: option letters with their values, then the operands.
pub(crate) type Words<'a> = (Vec<(char, &'a str)>, Vec<&'a str>, Vec<&'a str>);
pub(crate) fn words<'a>(args: &[&'a str]) -> Option<Words<'a>> {
    let (mut short, mut long, mut plain) = (Vec::new(), Vec::new(), Vec::new());
    let mut rest = args.iter().copied();
    while let Some(word) = rest.next() {
        // With POSIXLY_CORRECT even "--" and long options after an operand are filenames.
        if !plain.is_empty()
            && word.starts_with('-')
            && word != "-"
            && std::env::var_os("POSIXLY_CORRECT").is_some()
        {
            return None;
        }
        if word == "--" {
            plain.extend(rest);
            break;
        }
        if word.starts_with("--") {
            long.push(word);
        } else if let Some(flags) = word.strip_prefix('-').filter(|f| !f.is_empty()) {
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
            || short
                .iter()
                .any(|(c, _)| !"rRnlhHEFGiIxseABCo".contains(*c))
            || given('o') && short.iter().any(|(c, _)| "xABC".contains(*c))
            || given('h') && given('H')
            || std::env::var_os("GREP_OPTIONS").is_some()
        {
            return None;
        }
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let mut colored = false;
        for word in &long {
            let (name, value) = word.split_once('=')?;
            // Without a locale of its own this process matches names byte by byte.
            if !value.is_ascii() || utf8 && value.contains(['?', '[']) {
                return None;
            }
            match name {
                "--include" | "--exclude" => {
                    files.push((Rule::new(value)?, name == "--include"));
                }
                "--exclude-dir" => folders.push(Rule::new(value)?),
                "--color" if value == "never" => colored = true,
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
        // The last part of a/ is empty in the rules for folders, as in macOS grep. That of / is not.
        if roots.iter().any(|&root| {
            root.is_empty() || root.starts_with('-') || root == "/" && !folders.is_empty()
        }) || patterns.iter().map(|p| p.len()).sum::<usize>() > 4096
        {
            return None;
        }
        let bounds = if given('x') {
            Bounds::Line
        } else if given('o') {
            Bounds::Parts
        } else {
            Bounds::Open
        };
        let (mut bytes, mut broken) = (None, None);
        let matcher = Self::matcher(
            &patterns,
            syntax,
            given('i'),
            bounds,
            utf8.then_some(colored),
        )?;
        if utf8 && matches!(matcher, Matcher::Lines(_)) {
            bytes = Some(Self::matcher(&patterns, syntax, given('i'), bounds, None)?);
        } else if utf8 {
            broken = Some(Lines::like_grep(&patterns, syntax, false, bounds, colored)?);
        }
        let (before, after) = (context(&short, 'B')?, context(&short, 'A')?);
        let mut single = vec![if given('h') { "-h" } else { "-H" }];
        for &(c, count) in short.iter().filter(|(c, _)| "ABC".contains(*c)) {
            single.extend([["-A", "-B", "-C"][c as usize - 'A' as usize], count]);
        }
        for (c, word) in [
            ('n', "-n"),
            ('l', "-l"),
            ('o', "-o"),
            ('i', "-i"),
            ('I', "-I"),
            ('x', "-x"),
            ('s', "-s"),
        ] {
            single.extend(given(c).then_some(word));
        }
        single.extend(colored.then_some("--color=never"));
        single.push(match syntax {
            Syntax::Extended | Syntax::Ripgrep => "-E",
            Syntax::Fixed => "-F",
            Syntax::Basic => "-G",
        });
        single.extend(patterns.iter().flat_map(|&p| ["-e", p]));
        single.push("--");
        let below = [&["-r"], &long[..], &single[..]].concat();
        Some(Self {
            matcher,
            utf8,
            bytes,
            broken,
            roots,
            list: given('l'),
            numbered: given('n'),
            names: !given('h'),
            before,
            after,
            text_only: given('I'),
            silent: given('s'),
            single,
            below,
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
        self.matcher.failed()
            || self.bytes.as_ref().is_some_and(Matcher::failed)
            || self.broken.as_ref().is_some_and(Lines::failed)
    }

    /// `utf8` is there in a UTF-8 locale and says whether the call has a `--color`.
    pub(crate) fn matcher(
        patterns: &[&'a str],
        syntax: Syntax,
        fold: bool,
        bounds: Bounds,
        utf8: Option<bool>,
    ) -> Option<Matcher<'a>> {
        if bounds == Bounds::Parts {
            let &[pattern] = patterns else {
                return None;
            };
            let lines = Lines::with_parts(pattern, syntax, fold, utf8.is_some());
            return lines.map(Matcher::Lines);
        }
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
                && pattern
                    .split('|')
                    .all(|s| !s.is_empty() && crate::records::literal(s))
            {
                let terms: Vec<_> = pattern.split('|').collect();
                return Some(Matcher::Choices(Texts::new(&terms, false)?));
            }
        }
        Some(Matcher::Lines(match utf8 {
            Some(color) => Lines::like_grep(patterns, syntax, fold, bounds, color)?,
            None => Lines::new(patterns, syntax, fold, bounds, false)?,
        }))
    }

    /// The last rule that fits decides, as in macOS grep. The last part of an operand such as
    /// `x/` is `x` when it is no folder.
    pub(crate) fn wants_file(&self, path: &[u8]) -> bool {
        let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
        let name = last(&path[..end]);
        self.files
            .iter()
            .rev()
            .find(|(rule, _)| rule.fits(path, name))
            .map_or(!self.files.iter().any(|&(_, include)| include), |r| r.1)
    }

    pub(crate) fn wants_folder(&self, path: &[u8]) -> bool {
        !self.folders.iter().any(|rule| rule.fits(path, last(path)))
    }
}

#[test]
fn plain_endings_fit_like_fnmatch() {
    for text in r" * ** *.ts *ts *.test.ts */x.ts *x a.* x.ts *.t? *\.ts *.[ct]s".split(' ') {
        for path in " src/a.ts a.ts .ts src/.ts x.ts src/x.ts a.tsx a.ts/b a.test.ts x".split(' ') {
            let slow = Rule::Other(CString::new(text).unwrap());
            let rule = Rule::new(text).unwrap();
            let path = path.as_bytes();
            let fits = |rule: &Rule| rule.fits(path, last(path));
            assert_eq!(fits(&rule), fits(&slow), "{text} {path:?}");
        }
    }
    assert!(matches!(Rule::new("*.ts"), Some(Rule::End(_))));
}

#[test]
fn a_path_that_goes_to_macos_grep_alone_keeps_its_options() {
    let args = ["-rniI", "--color=never", "-C2", "a|b", "t"];
    let request = Request::new(&args, false).unwrap();
    let want = "-H -C 2 -n -i -I --color=never -G -e a|b --";
    assert_eq!(request.single.join(" "), want);
    let args = [
        "-Rsh",
        "--include=*.c",
        "--exclude=a*",
        "a",
        "--exclude-dir=t",
    ];
    let request = Request::new(&args, false).unwrap();
    let want = "-r --include=*.c --exclude=a* --exclude-dir=t -h -s -G -e a --";
    assert_eq!(request.below.join(" "), want);
    let request = Request::new(&["-rhoE", ".{0,9}a", "t"], true).unwrap();
    assert_eq!(request.single.join(" "), "-h -o -E -e .{0,9}a --");
}
