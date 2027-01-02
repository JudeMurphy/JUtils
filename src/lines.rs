//! Does a line match a grep pattern? Only yes or no, so one table answers exactly.
//! Every form this parser does not know, errors included, belongs to macOS grep.

use aho_corasick::{AhoCorasick, Input, MatchKind, packed};
use memchr::{memchr, memmem::Finder, memrchr};
use std::{
    collections::BTreeMap,
    ffi::CString,
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

/// Bytes of a class.
type Set = [u64; 4];
const HIT: u16 = 0;
const SKIP: u16 = u16::MAX;
const START: u16 = 1;
/// Larger patterns cost more to prepare than they save.
const NODES: usize = 4000;
const STATES: usize = 1000;
/// More texts cost more to list than they save.
const FEW: usize = 64;
/// A shell cannot be stopped while macOS looks for the matches in long lines. Behind so many bytes
/// it leaves that to a program.
const ASKED: usize = 16 << 20;

#[derive(Clone)]
enum Ast {
    Set(Set),
    Assert(Assert),
    Cat(Vec<Ast>),
    Any(Vec<Ast>),
    Repeat(Box<Ast>, usize, Option<usize>),
}
#[derive(Clone, Copy, PartialEq)]
enum Assert {
    Begin,
    End,
    /// The real end, where `-x` wants the match to stop.
    Last,
    Edge,
    Inside,
    WordStart,
    WordEnd,
    /// Only the outer side counts, for `rg -w`.
    OpenStart,
    OpenEnd,
}
/// Where a match may begin and end.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Bounds {
    Open,
    Word,
    Line,
    /// Anywhere, and `-o` prints every match.
    Parts,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Syntax {
    Fixed,
    Basic,
    Extended,
    /// The part of ripgrep's syntax that means the same here.
    Ripgrep,
}
enum Node {
    Set(Set, usize),
    Assert(Assert, usize),
    Split(usize, usize),
    Match,
}

/// A table with one row per state and 256 columns.
pub(crate) struct Lines {
    next: Vec<u16>,
    /// The line matches when it ends in this state.
    end: Vec<bool>,
    /// Finds texts of which every matching line has at least one.
    texts: Option<Texts>,
    /// Small sets of required literals for case-sensitive ripgrep block checks.
    pub(crate) required: Vec<Vec<u8>>,
    /// The locale or ripgrep can answer otherwise where a character has several bytes.
    pub(crate) only_ascii: bool,
    /// The lines are read in a UTF-8 locale.
    utf8: bool,
    /// Decides those lines like macOS grep, and lines that are no valid text. Few searches need it.
    system: Option<System>,
    /// That was needed and not possible.
    failed: AtomicBool,
    /// This is for `-o`, so `parts` knows the matches.
    pub(crate) parted: bool,
    /// Finds them without `system`.
    around: Option<Box<Around>>,
    /// The bytes of lines with matches that only `system` could find.
    asked: AtomicUsize,
}

type System = LazyLock<Option<Expressions>, Box<dyn FnOnce() -> Option<Expressions> + Send>>;

/// The regular expressions of macOS in its UTF-8 locale. macOS grep uses them for every line.
pub(crate) struct Expressions {
    all: Vec<libc::regex_t>,
    locale: libc::locale_t,
    whole: bool,
}

// SAFETY: they do not change once they are compiled, and any thread may call regexec.
unsafe impl Send for Expressions {}
// SAFETY: as above.
unsafe impl Sync for Expressions {}

/// The additions of macOS to the basic syntax. Its grep asks for them in the extended one too.
const ENHANCED: libc::c_int = 0o400;

impl Expressions {
    /// With `places` it looks for the end of a match too, and stops at a byte that is no text.
    fn new(
        patterns: &[CString],
        syntax: Syntax,
        fold: bool,
        whole: bool,
        places: bool,
        utf8: bool,
    ) -> Option<Self> {
        // The flags of macOS grep.
        let mut flags = libc::REG_NEWLINE
            | match syntax {
                Syntax::Fixed => libc::REG_NOSPEC,
                Syntax::Basic => ENHANCED,
                Syntax::Extended => ENHANCED | libc::REG_EXTENDED,
                Syntax::Ripgrep => return None,
            };
        flags |= if fold { libc::REG_ICASE } else { 0 };
        flags |= if whole || places { 0 } else { libc::REG_NOSUB };
        Self::compile(patterns, flags, utf8, whole)
    }

    /// The same calls as in Git.
    pub(crate) fn like_git(
        patterns: &[&str],
        extended: bool,
        fold: bool,
        utf8: bool,
    ) -> Option<Self> {
        let patterns: Result<Vec<_>, _> = patterns.iter().map(|&p| CString::new(p)).collect();
        let flags = libc::REG_NEWLINE
            | if extended {
                libc::REG_EXTENDED
            } else {
                ENHANCED
            }
            | if fold { libc::REG_ICASE } else { 0 };
        Self::compile(&patterns.ok()?, flags, utf8, false)
    }

    fn compile(patterns: &[CString], flags: libc::c_int, utf8: bool, whole: bool) -> Option<Self> {
        let locale = if utf8 { c"en_US.UTF-8" } else { c"C" };
        // SAFETY: the name is a string that ends with NUL.
        let locale =
            unsafe { libc::newlocale(libc::LC_CTYPE_MASK, locale.as_ptr(), std::ptr::null_mut()) };
        if locale.is_null() {
            return None;
        }
        let mut found = Self {
            all: Vec::with_capacity(patterns.len()),
            locale,
            whole,
        };
        for pattern in patterns {
            let mut one = std::mem::MaybeUninit::uninit();
            // SAFETY: regcomp fills the expression when it returns zero.
            let code = found
                .in_locale(|| unsafe { libc::regcomp(one.as_mut_ptr(), pattern.as_ptr(), flags) });
            if code != 0 {
                return None;
            }
            // SAFETY: as above.
            found.all.push(unsafe { one.assume_init() });
        }
        Some(found)
    }

    /// The classes of characters come from the locale of the thread, also in a search.
    fn in_locale<T>(&self, work: impl FnOnce() -> T) -> T {
        // SAFETY: the locale lives as long as `self`, and the thread gets its own back.
        unsafe {
            let before = libc::uselocale(self.locale);
            let found = work();
            libc::uselocale(before);
            found
        }
    }

    pub(crate) fn matches(&self, line: &[u8]) -> bool {
        let whole = (0, line.len() as libc::regoff_t);
        let matches = |one: &libc::regex_t| {
            let mut place = libc::regmatch_t {
                rm_so: whole.0,
                rm_eo: whole.1,
            };
            // SAFETY: with REG_STARTEND only these bytes of the line are read.
            let code = unsafe {
                let text = line.as_ptr().cast();
                libc::regexec(one, text, 1, &mut place, libc::REG_STARTEND)
            };
            code == 0 && (!self.whole || (place.rm_so, place.rm_eo) == whole)
        };
        self.in_locale(|| self.all.iter().any(matches))
    }

    /// The first match from `from` on, asked for as macOS grep does behind the match before.
    fn place(&self, line: &[u8], from: usize) -> Option<(usize, usize)> {
        let mut place = libc::regmatch_t {
            rm_so: from as libc::regoff_t,
            rm_eo: line.len() as libc::regoff_t,
        };
        let flags = libc::REG_STARTEND | if from > 0 { libc::REG_NOTBOL } else { 0 };
        let one = self.all.first()?;
        // SAFETY: with REG_STARTEND only these bytes of the line are read.
        let code = self.in_locale(|| unsafe {
            libc::regexec(one, line.as_ptr().cast(), 1, &mut place, flags)
        });
        // Nothing here can match no text, but a search that stays in its place would never end.
        (code == 0 && place.rm_eo > place.rm_so)
            .then_some((place.rm_so as usize, place.rm_eo as usize))
    }
}

impl Drop for Expressions {
    fn drop(&mut self) {
        // SAFETY: each was compiled once, and nothing uses them or the locale after this.
        unsafe {
            for one in &mut self.all {
                libc::regfree(one);
            }
            libc::freelocale(self.locale);
        }
    }
}

fn has(set: &Set, b: u8) -> bool {
    set[usize::from(b >> 6)] >> (b & 63) & 1 != 0
}
fn put(set: &mut Set, b: u8) {
    set[usize::from(b >> 6)] |= 1 << (b & 63);
}
fn matching(test: impl Fn(u8) -> bool) -> Set {
    let mut set = Set::default();
    (0..=255)
        .filter(|&b| test(b))
        .for_each(|b| put(&mut set, b));
    set
}
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
fn space(b: u8) -> bool {
    matches!(b, 9..=13 | b' ')
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    extended: bool,
    ripgrep: bool,
    utf8: bool,
    only_ascii: bool,
    fold: bool,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn eat(&mut self, word: &[u8]) -> bool {
        let found = self.text[self.at..].starts_with(word);
        self.at += if found { word.len() } else { 0 };
        found
    }
    /// An operator is bare in the extended syntax and has a backslash in the basic one.
    fn operator(&mut self, b: u8) -> bool {
        if self.extended {
            self.eat(&[b])
        } else {
            self.eat(&[b'\\', b])
        }
    }
    fn set(&self, test: impl Fn(u8) -> bool) -> Set {
        matching(|b| {
            test(b) || self.fold && (test(b.to_ascii_lowercase()) || test(b.to_ascii_uppercase()))
        })
    }

    fn alternatives(&mut self) -> Option<Ast> {
        let mut parts = vec![self.sequence()?];
        while self.operator(b'|') {
            parts.push(self.sequence()?);
        }
        Some(Ast::Any(parts))
    }

    /// Never empty: macOS grep reports an empty alternative as an error.
    fn sequence(&mut self) -> Option<Ast> {
        let mut parts = Vec::new();
        while let Some(b) = self.peek() {
            let rest = &self.text[self.at..];
            let closes = if self.extended {
                matches!(b, b'|' | b')')
            } else {
                rest.starts_with(b"\\|") || rest.starts_with(b"\\)")
            };
            if closes {
                break;
            }
            let atom = self.atom(parts.is_empty())?;
            let atom = if let Ast::Assert(_) = atom {
                atom
            } else {
                self.repeated(atom)?
            };
            parts.push(atom);
        }
        (!parts.is_empty()).then_some(Ast::Cat(parts))
    }

    fn repeated(&mut self, atom: Ast) -> Option<Ast> {
        let (min, max) = if self.eat(b"*") {
            (0, None)
        } else if self.operator(b'+') {
            (1, None)
        } else if self.operator(b'?') {
            (0, Some(1))
        } else if self.operator(b'{') {
            let min = self.number()?;
            let max = if self.eat(b",") {
                self.number()
            } else {
                Some(min)
            };
            if !self.operator(b'}') || max.is_some_and(|max| max < min) {
                return None;
            }
            (min, max)
        } else {
            return Some(atom);
        };
        // A second operator is an error, or `+?`, which only changes the length of a match.
        let again = match self.peek() {
            Some(b'*') => true,
            Some(b'+' | b'?' | b'{') => self.extended,
            Some(b'\\') => {
                !self.extended && matches!(self.text.get(self.at + 1), Some(b'+' | b'?' | b'{'))
            }
            _ => false,
        };
        (!again).then(|| Ast::Repeat(Box::new(atom), min, max))
    }

    fn number(&mut self) -> Option<usize> {
        let digits = self.text[self.at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let word = std::str::from_utf8(&self.text[self.at..self.at + digits]).ok()?;
        // Leave an invalid upper bound in place so {1,256} cannot become {1,}.
        let value = word.parse().ok().filter(|&n| n <= 255)?;
        self.at += digits;
        Some(value)
    }

    fn atom(&mut self, first: bool) -> Option<Ast> {
        let b = self.peek()?;
        self.at += 1;
        let rest = &self.text[self.at..];
        Some(match b {
            b'\\' => return self.escape(),
            b'.' => {
                let any = self.set(|_| true);
                return Some(self.character(any));
            }
            b'[' => {
                let negated = rest.starts_with(b"^");
                let set = self.class()?;
                self.only_ascii |= self.fold;
                if negated {
                    return Some(self.character(set));
                }
                if self.fold && self.utf8 {
                    // The locale folds the Kelvin sign to `[k]` too, so this is no fixed text.
                    return Some(Ast::Any(vec![Ast::Set(set)]));
                }
                Ast::Set(set)
            }
            b'(' if self.extended => return self.group(),
            b'^' if self.extended || first => {
                // `^*` is an error in one syntax and a plain star in the other.
                if matches!(rest.first(), Some(b'*')) {
                    return None;
                }
                Ast::Assert(Assert::Begin)
            }
            b'$' if self.extended
                || rest.is_empty()
                // Before a basic `\|` it is an ordinary character.
                || rest.starts_with(b"\\)") =>
            {
                Ast::Assert(Assert::End)
            }
            b'*' | b'+' | b'?' | b'{' if self.extended || b == b'*' && first => return None,
            _ => {
                // U+017F and U+212A fold to these letters.
                self.only_ascii |= self.fold && matches!(b, b'k' | b'K' | b's' | b'S');
                // A repetition would count only the last byte of the character.
                if self.ripgrep
                    && !b.is_ascii()
                    && matches!(rest.first(), Some(b'*' | b'+' | b'?' | b'{'))
                {
                    return None;
                }
                Ast::Set(self.set(|c| c == b))
            }
        })
    }

    /// One character of a set with all others. Any number of them needs no count of the bytes.
    fn character(&mut self, set: Set) -> Ast {
        if self.peek() == Some(b'*') {
            return Ast::Set(set);
        }
        if !self.utf8 {
            self.only_ascii = true;
            return Ast::Set(set);
        }
        // Valid text only, so the first byte alone tells the length.
        let next = || Ast::Set(matching(|b| (0x80..0xc0).contains(&b)));
        let long = |first: std::ops::Range<u8>, more: usize| {
            let mut parts = vec![Ast::Set(matching(|b| first.contains(&b)))];
            parts.extend((0..more).map(|_| next()));
            Ast::Cat(parts)
        };
        Ast::Any(vec![
            Ast::Set([set[0], set[1], 0, 0]),
            long(0xc0..0xe0, 1),
            long(0xe0..0xf0, 2),
            long(0xf0..0xf8, 3),
        ])
    }

    fn group(&mut self) -> Option<Ast> {
        self.depth += 1;
        if self.depth > 50 || self.extended && self.peek() == Some(b'?') {
            return None;
        }
        let inner = self.alternatives()?;
        self.depth -= 1;
        self.operator(b')').then_some(inner)
    }

    fn escape(&mut self) -> Option<Ast> {
        let b = self.peek()?;
        self.at += 1;
        self.only_ascii |= b.is_ascii_alphabetic() || matches!(b, b'<' | b'>');
        Some(match b {
            b'(' if !self.extended => return self.group(),
            b'<' => Ast::Assert(Assert::WordStart),
            b'>' => Ast::Assert(Assert::WordEnd),
            b'b' => Ast::Assert(Assert::Edge),
            b'B' => Ast::Assert(Assert::Inside),
            b'w' => Ast::Set(matching(word)),
            b'W' => Ast::Set(matching(|b| !word(b))),
            b's' => Ast::Set(matching(space)),
            b'S' => Ast::Set(matching(|b| !space(b))),
            b'd' => Ast::Set(matching(|b| b.is_ascii_digit())),
            b'D' => Ast::Set(matching(|b| !b.is_ascii_digit())),
            b')' | b'{' | b'}' | b'|' | b'+' | b'?' if !self.extended => return None,
            b if b.is_ascii_punctuation() => Ast::Set(self.set(|c| c == b)),
            _ => return None,
        })
    }

    /// The part after `[`. A backslash is an ordinary member.
    fn class(&mut self) -> Option<Set> {
        let negated = self.eat(b"^");
        let mut set = Set::default();
        let mut first = true;
        loop {
            let b = self.peek()?;
            self.at += 1;
            if b == b']' && !first {
                break;
            }
            first = false;
            // ripgrep has escapes, nested classes and set operators here.
            if self.ripgrep && matches!(b, b'\\' | b'[' | b'&' | b'~' | b'-') {
                return None;
            }
            if b == b'[' && matches!(self.peek(), Some(b'.' | b'=')) || !b.is_ascii() {
                return None;
            }
            if b == b'[' && self.eat(b":") {
                self.only_ascii = true;
                let test: fn(&u8) -> bool = if self.eat(b"space:]") {
                    |&b| space(b)
                } else if self.eat(b"alpha:]") {
                    u8::is_ascii_alphabetic
                } else if self.eat(b"digit:]") {
                    u8::is_ascii_digit
                } else if self.eat(b"alnum:]") {
                    u8::is_ascii_alphanumeric
                } else if self.eat(b"upper:]") {
                    u8::is_ascii_uppercase
                } else if self.eat(b"lower:]") {
                    u8::is_ascii_lowercase
                } else if self.eat(b"punct:]") {
                    u8::is_ascii_punctuation
                } else if self.eat(b"xdigit:]") {
                    u8::is_ascii_hexdigit
                } else if self.eat(b"blank:]") {
                    |b| matches!(b, b' ' | b'\t')
                } else {
                    return None;
                };
                (0..=255).filter(test).for_each(|b| put(&mut set, b));
                continue;
            }
            let mut last = b;
            if self.peek() == Some(b'-') && self.text.get(self.at + 1) != Some(&b']') {
                last = *self.text.get(self.at + 1)?;
                self.at += 2;
                // A second hyphen starts set subtraction in ripgrep, not a range endpoint.
                if last < b
                    || last == b'['
                    || self.ripgrep && matches!(last, b'\\' | b'-')
                    || !last.is_ascii()
                {
                    return None;
                }
                // `a-b-c` is an error.
                if self.peek() == Some(b'-') && self.text.get(self.at + 1) != Some(&b']') {
                    return None;
                }
            }
            (b..=last).for_each(|b| put(&mut set, b));
        }
        let set = self.set(|b| has(&set, b));
        Some(if negated { set.map(|bits| !bits) } else { set })
    }
}

/// The pattern, and whether its answers are sure only for ASCII.
fn parse(text: &str, syntax: Syntax, fold: bool, utf8: bool) -> Option<(Ast, bool)> {
    if text.is_empty() || text.contains(['\n', '\0']) || utf8 && !text.is_ascii() {
        return None;
    }
    let ripgrep = syntax == Syntax::Ripgrep;
    let mut p = Parser {
        text: text.as_bytes(),
        at: 0,
        extended: matches!(syntax, Syntax::Extended | Syntax::Ripgrep),
        ripgrep,
        utf8,
        only_ascii: false,
        fold,
        depth: 0,
    };
    let ast = if syntax == Syntax::Fixed {
        p.at = text.len();
        Ast::Cat(text.bytes().map(|b| Ast::Set(p.set(|c| c == b))).collect())
    } else {
        p.alternatives()?
    };
    if p.at != text.len() || !ripgrep && empty(&ast).is_err() {
        return None;
    }
    Some((ast, p.only_ascii || syntax == Syntax::Fixed && fold))
}

/// Can this match nothing at all, and does a mark such as `^` decide that? An error where
/// several ways lead there: macOS follows the first alone, so `(^|\b)foo` is only `^foo`.
fn empty(ast: &Ast) -> Result<Option<bool>, ()> {
    Ok(match ast {
        Ast::Set(_) => None,
        Ast::Assert(_) => Some(true),
        Ast::Cat(parts) => {
            let mut all = Some(false);
            for part in parts {
                all = all.zip(empty(part)?).map(|(a, b)| a || b);
            }
            all
        }
        Ast::Any(parts) => {
            let mut found = None;
            for part in parts {
                found = match (found, empty(part)?) {
                    (one, None) | (None, one) => one,
                    (Some(false), Some(false)) => Some(false),
                    _ => return Err(()),
                };
            }
            found
        }
        Ast::Repeat(part, min, _) => match empty(part)? {
            Some(true) => return Err(()),
            Some(false) => Some(false),
            None => (*min == 0).then_some(false),
        },
    })
}

/// Texts of which every match contains at least one, the longest there are.
fn texts(ast: &Ast, fold: bool) -> Option<Vec<Vec<u8>>> {
    match ast {
        Ast::Set(_) | Ast::Assert(_) => None,
        Ast::Any(parts) => {
            parts
                .iter()
                .map(|part| texts(part, fold))
                .try_fold(Vec::new(), |mut all, part| {
                    all.extend(part?);
                    Some(all)
                })
        }
        Ast::Repeat(part, min, _) => texts(part, fold).filter(|_| *min > 0),
        Ast::Cat(parts) => {
            let mut found = vec![vec![Vec::new()]];
            for part in parts {
                let byte = match part {
                    // One byte, or one letter in both cases.
                    Ast::Set(set) => (0..=255u8).find(|&b| has(set, b)).filter(|&b| {
                        let (low, count) = (
                            b.to_ascii_lowercase(),
                            set.iter().map(|bits| bits.count_ones()).sum::<u32>(),
                        );
                        count == 1 || fold && count == 2 && low != b && has(set, low)
                    }),
                    _ => None,
                };
                if let (Some(b), Some(run)) = (byte, found.last_mut()) {
                    run[0].push(b);
                } else {
                    let run = found.pop()?;
                    found.extend(texts(part, fold));
                    found.extend([run, vec![Vec::new()]]);
                }
            }
            let short = |all: &Vec<Vec<u8>>| all.iter().map(Vec::len).min();
            found.into_iter().max_by_key(short)
        }
    }
}

/// How many characters, at least and at most.
type Count = (usize, Option<usize>);

/// Only `.` takes NUL and all other ASCII characters.
fn dot(ast: &Ast) -> bool {
    let first = match ast {
        Ast::Any(ways) => ways.first(),
        one => Some(one),
    };
    matches!(first, Some(Ast::Set([u64::MAX, u64::MAX, ..])))
}

/// A pattern such as `.{0,60}word.*` without the dots at its ends, and what they stand for.
fn trimmed(ast: &Ast) -> (Ast, Count, Count) {
    let dots = |part: &Ast| match part {
        Ast::Repeat(one, min, max) if dot(one) => Some((*min, *max)),
        one => dot(one).then_some((1, Some(1))),
    };
    let none = (0, Some(0));
    if let Ast::Any(ways) = ast
        && let [Ast::Cat(parts)] = &ways[..]
    {
        let (before, behind) = (parts.first().and_then(dots), parts.last().and_then(dots));
        let middle = usize::from(before.is_some())..parts.len() - usize::from(behind.is_some());
        if let Some(middle @ [_, ..]) = parts.get(middle) {
            let (before, behind) = (before.unwrap_or(none), behind.unwrap_or(none));
            return (Ast::Cat(middle.to_vec()), before, behind);
        }
    }
    (ast.clone(), none, none)
}

/// All texts that this can match if they are few, with `fold` in small letters alone.
fn every(ast: &Ast, fold: bool) -> Option<Vec<Vec<u8>>> {
    let all: Vec<Vec<u8>> = match ast {
        Ast::Set(set) => (0..=255u8)
            .filter(|&b| has(set, b) && !(fold && b.is_ascii_uppercase()))
            .map(|b| vec![b])
            .collect(),
        Ast::Any(ways) => {
            let ways: Option<Vec<_>> = ways.iter().map(|way| every(way, fold)).collect();
            ways?.concat()
        }
        Ast::Cat(parts) => {
            let mut all = vec![Vec::new()];
            for part in parts {
                let next = every(part, fold)?;
                if all.len() * next.len() > FEW {
                    return None;
                }
                let longer = all.iter().flat_map(|text| {
                    let ends = next.iter();
                    ends.map(move |end| [&text[..], &end[..]].concat())
                });
                all = longer.collect();
            }
            all
        }
        Ast::Assert(_) | Ast::Repeat(..) => return None,
    };
    (all.len() <= FEW).then_some(all)
}

/// Texts with any characters around them, as in `.{0,60}(one|two).{0,60}`. Where the matches
/// begin and end follows from the places of the texts.
struct Around {
    /// Finds the first text, and of those that begin there the longest.
    texts: AhoCorasick,
    /// One of them begins with another one, or is there twice.
    alike: bool,
    before: Count,
    behind: Count,
}

impl Around {
    fn new(mut texts: Vec<Vec<u8>>, fold: bool, before: Count, behind: Count) -> Option<Self> {
        texts.sort_unstable();
        Some(Self {
            alike: texts.windows(2).any(|two| two[1].starts_with(&two[0])),
            texts: AhoCorasick::builder()
                .match_kind(MatchKind::LeftmostLongest)
                .ascii_case_insensitive(fold)
                .build(&texts)
                .ok()?,
            before,
            behind,
        })
    }

    /// A line with one of the texts can still be too short.
    fn needs_more(&self) -> bool {
        self.before.0 + self.behind.0 > 0
    }

    /// The first match from `from` on: the one that begins first, and of those the longest. An
    /// error where only macOS knows it. With `wide` a character can have several bytes.
    fn next(&self, line: &[u8], from: usize, wide: bool) -> Result<Option<(usize, usize)>, ()> {
        let ((least, most), (after, far)) = (self.before, self.behind);
        let ends = ahead(line, from, least, wide).zip(back(line, line.len(), after, wide));
        let Some((first, last)) = ends else {
            return Ok(None);
        };
        // The first text that begins at `at` or later, but not behind `until`.
        let text = |at: usize, until: usize| {
            let end = last.min(until + self.texts.max_pattern_len());
            let input = (at <= end).then(|| Input::new(line).range(at..end))?;
            self.texts.find(input).filter(|hit| hit.start() <= until)
        };
        let Some(hit) = text(first, last) else {
            return Ok(None);
        };
        let start = most.and_then(|most| back(line, hit.start(), most, wide));
        let start = start.map_or(from, |start| start.max(from));
        // Every other text that a match from there can hold.
        let until = most.and_then(|most| ahead(line, start, most, wide));
        let until = until.unwrap_or(last);
        let (mut at, mut end) = (hit.start(), hit.end());
        while let Some(more) = text(at + 1, until) {
            (at, end) = (more.start(), end.max(more.end()));
        }
        // Where two texts of one later match end alike, macOS can take that match for a longer one.
        if self.alike
            && let Some(most) = most
        {
            let late = ahead(line, hit.end(), after + most, wide).unwrap_or(last);
            if text(until + 1, late).is_some() {
                return Err(());
            }
        }
        let stop = far.and_then(|far| ahead(line, end, far, wide));
        Ok(Some((start, stop.unwrap_or(line.len()))))
    }
}

/// Does a character begin here, or the line end?
fn begins(line: &[u8], at: usize) -> bool {
    line.get(at).is_none_or(|b| b & 0xc0 != 0x80)
}

/// The place `count` characters behind `at`. None if the line has fewer.
fn ahead(line: &[u8], at: usize, count: usize, wide: bool) -> Option<usize> {
    if !wide {
        return Some(at + count).filter(|&end| end <= line.len());
    }
    (at..=line.len()).filter(|&at| begins(line, at)).nth(count)
}

/// The place `count` characters in front of `at`.
fn back(line: &[u8], at: usize, count: usize, wide: bool) -> Option<usize> {
    if !wide {
        return at.checked_sub(count);
    }
    (0..=at).rev().filter(|&at| begins(line, at)).nth(count)
}

/// Add `ast` in front of the node `next` and return its first node.
fn compile(ast: &Ast, next: usize, nodes: &mut Vec<Node>) -> Option<usize> {
    if nodes.len() > NODES {
        return None;
    }
    Some(match ast {
        Ast::Set(set) => {
            nodes.push(Node::Set(*set, next));
            nodes.len() - 1
        }
        Ast::Assert(kind) => {
            nodes.push(Node::Assert(*kind, next));
            nodes.len() - 1
        }
        Ast::Cat(parts) => parts
            .iter()
            .rev()
            .try_fold(next, |next, part| compile(part, next, nodes))?,
        Ast::Any(parts) => {
            let mut first = compile(parts.last()?, next, nodes)?;
            for part in parts.iter().rev().skip(1) {
                let other = compile(part, next, nodes)?;
                nodes.push(Node::Split(other, first));
                first = nodes.len() - 1;
            }
            first
        }
        // Nested repetitions of nothing, as in `((x{0}){255}){255}`, would take for ever.
        Ast::Repeat(_, _, Some(0)) => next,
        Ast::Repeat(part, min, max) => {
            let mut first = next;
            if let Some(max) = max {
                for _ in *min..*max {
                    let once = compile(part, first, nodes)?;
                    nodes.push(Node::Split(once, next));
                    first = nodes.len() - 1;
                }
            } else {
                first = nodes.len();
                nodes.push(Node::Split(next, next));
                let again = compile(part, first, nodes)?;
                nodes[first] = Node::Split(again, next);
            }
            for _ in 0..*min {
                let before = nodes.len();
                first = compile(part, first, nodes)?;
                if nodes.len() == before {
                    break;
                }
            }
            first
        }
    })
}

/// What stands before the next byte.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Before {
    Line,
    Word,
    Other,
}

/// Goes through a text that begins with a line. A search for all hits asks again behind each
/// one, so no question may look at the whole rest of a large file.
pub(crate) struct Look {
    /// Where the next piece starts.
    pub(crate) at: usize,
    ahead: usize,
}

impl Look {
    pub(crate) fn from(at: usize) -> Self {
        Self { at, ahead: 256 }
    }

    /// A few whole lines, and each time more than before.
    pub(crate) fn next<'a>(&mut self, data: &'a [u8]) -> Option<&'a [u8]> {
        let rest = data.get(self.at..).filter(|rest| !rest.is_empty())?;
        let far = rest.get(self.ahead..).and_then(|far| memchr(b'\n', far));
        let end = far.map_or(rest.len(), |i| self.ahead + i + 1);
        self.ahead = (2 * self.ahead).min(64 << 10);
        Some(&rest[..end])
    }
}

/// Finds the first line that has one of these texts.
pub(crate) struct Texts {
    pub(crate) all: AhoCorasick,
    one: Option<Finder<'static>>,
    /// Finds how the texts start, 16 bytes at a time where the automaton takes one after the other.
    fast: Option<packed::Searcher>,
    /// The texts with each of these starts.
    texts: Vec<Vec<Vec<u8>>>,
    fold: bool,
}

impl Texts {
    /// No text may be empty or have a newline.
    pub(crate) fn new<T: AsRef<[u8]>>(texts: &[T], fold: bool) -> Option<Self> {
        let mut found = Self {
            all: AhoCorasick::builder()
                .ascii_case_insensitive(fold)
                .build(texts)
                .ok()?,
            one: None,
            fast: None,
            texts: Vec::new(),
            fold,
        };
        let texts: Vec<_> = texts.iter().map(AsRef::as_ref).collect();
        if let ([text], false) = (&texts[..], fold) {
            found.one = Some(Finder::new(text).into_owned());
        } else if rare(&texts, fold) {
            // The automaton jumps from one such byte to the next. No look at every place
            // is as fast.
        } else {
            let mut starts = BTreeMap::<_, Vec<_>>::new();
            for text in &texts {
                for start in spellings(text, fold) {
                    starts.entry(start).or_default().push(text.to_vec());
                }
            }
            // It names the first start in this order that is at a place. A start with another one
            // in front of it is longer, so that other one is a whole text.
            found.fast = packed::Searcher::new(starts.keys());
            found.texts = starts.into_values().collect();
        }
        Some(found)
    }

    /// A place in the first line with one of the texts.
    pub(crate) fn find(&self, data: &[u8]) -> Option<usize> {
        if let Some(one) = &self.one {
            return one.find(data);
        }
        let Some(fast) = &self.fast else {
            return self.all.find(data).map(|hit| hit.start());
        };
        let mut span = aho_corasick::Span::from(0..data.len());
        let (mut cost, mut since, mut stretch) = (0, 0, 1024);
        loop {
            let start = fast.find_in(data, span)?;
            let at = start.start();
            let here = |text: &Vec<u8>| {
                data[at..].get(..text.len()).is_some_and(|part| {
                    part == &text[..] || self.fold && part.eq_ignore_ascii_case(text)
                })
            };
            let texts = &self.texts[start.pattern().as_usize()];
            if texts.iter().any(here) {
                return Some(at);
            }
            span.start = at + 1;
            // The bytes that the automaton reads while this looks for a start and compares the texts.
            cost += 32 + if self.fold { 12 } else { 4 } * texts.len();
            if cost >= 256 {
                // In rows of spaces nearly every place looks like a start, and a log can have the
                // start of a hundred texts in each line. The automaton is faster there, so it takes
                // the next stretch and all texts that start in it.
                if at - since < cost {
                    span.start = data.len().min(at + stretch);
                    let end = data.len().min(span.start + self.all.max_pattern_len());
                    if let Some(hit) = self.all.find(&data[at..end]) {
                        return Some(at + hit.start());
                    }
                    stretch = (2 * stretch).min(1 << 16);
                } else {
                    stretch = 1024;
                }
                (cost, since) = (0, span.start);
            }
        }
    }

    pub(crate) fn is_match(&self, data: &[u8]) -> bool {
        self.find(data).is_some()
    }
}

/// Hardly found in most files, the rarest first.
const RARE: &[u8] = b"Q^@+X?~ZY*j$K\\qVJW][!#H`z<&UB%G";

/// Has every text such a byte, and are these three at most?
fn rare(texts: &[&[u8]], fold: bool) -> bool {
    let mut found = Vec::new();
    for text in texts {
        let ways = |b: u8| match fold {
            true => vec![b.to_ascii_lowercase(), b.to_ascii_uppercase()],
            false => vec![b],
        };
        let here = |b: &u8| {
            let ways = ways(*b);
            // A small x is rare enough where the capital one counts too.
            ways.iter().all(|b| RARE.contains(b) || *b == b'x')
                && ways.iter().any(|b| text.contains(b))
        };
        let Some(b) = RARE.iter().copied().find(here) else {
            return false;
        };
        found.extend(ways(b));
    }
    found.sort_unstable();
    found.dedup();
    found.len() <= 3
}

/// The first four bytes, or with `fold` the first three in every mix of small and capital letters.
fn spellings(text: &[u8], fold: bool) -> Vec<Vec<u8>> {
    let first = text.iter().take(if fold { 3 } else { 4 });
    first.fold(vec![Vec::new()], |all, &b| {
        let both = [b.to_ascii_lowercase(), b.to_ascii_uppercase()];
        let ways = if fold && both[0] != both[1] {
            &both[..]
        } else {
            &[b]
        };
        let longer = |start: &Vec<u8>| {
            ways.iter()
                .map(|&b| [&start[..], &[b]].concat())
                .collect::<Vec<_>>()
        };
        all.iter().flat_map(longer).collect()
    })
}

impl Lines {
    /// A line matches when one of the patterns does.
    /// With `utf8` the answer holds for valid text, and with `only_ascii` for ASCII alone.
    pub(crate) fn new(
        patterns: &[&str],
        syntax: Syntax,
        fold: bool,
        bounds: Bounds,
        utf8: bool,
    ) -> Option<Self> {
        let mut only_ascii = bounds == Bounds::Word;
        let mut parts = Vec::new();
        for text in patterns {
            let (ast, ascii) = parse(text, syntax, fold, utf8)?;
            only_ascii |= ascii;
            parts.push(ast);
        }
        let mut ast = Ast::Any(parts);
        let sides = match bounds {
            Bounds::Open | Bounds::Parts => None,
            Bounds::Word => Some((Assert::OpenStart, Assert::OpenEnd)),
            Bounds::Line => Some((Assert::Begin, Assert::Last)),
        };
        if let Some((begin, end)) = sides {
            ast = Ast::Cat(vec![Ast::Assert(begin), ast, Ast::Assert(end)]);
        }
        Self::build(&ast, fold, syntax == Syntax::Ripgrep, only_ascii)
    }

    fn build(ast: &Ast, fold: bool, ripgrep: bool, only_ascii: bool) -> Option<Self> {
        let mut nodes = vec![Node::Match];
        let first = compile(ast, 0, &mut nodes)?;
        let mut required = Vec::new();
        let texts = texts(ast, fold)
            .filter(|all| all.len() <= 64 && all.iter().all(|text| text.len() > 2))
            .and_then(|all| {
                let ac = Texts::new(&all, fold)?;
                if ripgrep && !fold && (2..=4).contains(&all.len()) {
                    required = all;
                }
                Some(ac)
            });
        Some(Self {
            texts,
            required,
            only_ascii,
            ..Self::table(&nodes, first, ripgrep)?
        })
    }

    /// Decides every line as macOS grep does in a UTF-8 locale, unless it has `failed`.
    /// `color` says that there was a `--color`, whatever its value.
    pub(crate) fn like_grep(
        patterns: &[&str],
        syntax: Syntax,
        fold: bool,
        bounds: Bounds,
        color: bool,
    ) -> Option<Self> {
        let mut lines = Self::new(patterns, syntax, fold, bounds, true)?;
        let patterns: Result<Vec<_>, _> = patterns.iter().map(|&p| CString::new(p)).collect();
        let (patterns, whole) = (patterns.ok()?, bounds == Bounds::Line);
        lines.utf8 = true;
        lines.system = Some(LazyLock::new(Box::new(move || {
            Expressions::new(&patterns, syntax, fold, whole, color, true)
        })));
        Some(lines)
    }

    /// The same for `-o` and one pattern, in the C locale too. `parts` gives the matches in a line.
    pub(crate) fn with_parts(
        pattern: &str,
        syntax: Syntax,
        fold: bool,
        utf8: bool,
    ) -> Option<Self> {
        let (ast, only_ascii) = parse(pattern, syntax, fold, utf8)?;
        // Behind a match without any text macOS grep goes on in a way of its own.
        if empty(&ast) != Ok(None) {
            return None;
        }
        let (middle, before, behind) = trimmed(&ast);
        let texts = every(&middle, fold);
        // A table for `.{0,60}word.{0,60}` would need a state for each of the characters in front of
        // the word. Without them the word alone decides, and `find` looks at the least count.
        let ast = match texts.is_some() || before.0 + behind.0 == 0 {
            true => middle,
            false => ast,
        };
        let around = match texts {
            Some(texts) => Some(Box::new(Around::new(texts, fold, before, behind)?)),
            None => None,
        };
        let pattern = [CString::new(pattern).ok()?];
        Some(Self {
            utf8,
            parted: true,
            around,
            system: Some(LazyLock::new(Box::new(move || {
                Expressions::new(&pattern, syntax, fold, false, true, utf8)
            }))),
            ..Self::build(&ast, fold, false, only_ascii)?
        })
    }

    fn system(&self) -> Option<&Expressions> {
        self.system.as_ref().and_then(|system| system.as_ref())
    }

    /// Whether the matches follow from the places of the texts, however long a line is.
    pub(crate) fn quick(&self) -> bool {
        self.around.is_some()
    }

    /// The matches in a line, one behind the other, as macOS grep finds them.
    pub(crate) fn parts<'a>(&'a self, line: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
        let ascii = !self.utf8 || line.is_ascii();
        let known = ascii || !self.only_ascii && std::str::from_utf8(line).is_ok();
        let around = self.around.as_deref().filter(|_| known);
        let (mut from, mut asked) = (0, false);
        std::iter::from_fn(move || {
            let quick = around.and_then(|around| around.next(line, from, !ascii).ok());
            let (start, end) = match quick {
                Some(place) => place?,
                None => {
                    if !std::mem::replace(&mut asked, true) {
                        self.asked.fetch_add(line.len(), Relaxed);
                    }
                    let few = !crate::EMBEDDED || self.asked.load(Relaxed) <= ASKED;
                    let Some(system) = self.system().filter(|_| few) else {
                        self.failed.store(true, Relaxed);
                        return None;
                    };
                    system.place(line, from)?
                }
            };
            from = end;
            Some(&line[start..end])
        })
    }

    /// So much went to macOS that it takes longer than to open the files.
    pub(crate) fn hard(&self) -> bool {
        self.asked.load(Relaxed) > 256 << 10
    }

    /// The lines come from a file. Another program reads them again as fast and has the first
    /// matches sooner, so a shell leaves them to it behind `most` bytes.
    pub(crate) fn leave_after(&self, most: usize) {
        self.asked.store(ASKED - most, Relaxed);
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }

    fn table(nodes: &[Node], first: usize, ripgrep: bool) -> Option<Self> {
        let edges = nodes
            .iter()
            .any(|n| matches!(n, Node::Assert(kind, _) if !matches!(kind, Assert::Begin | Assert::End | Assert::Last)));
        let asserts = nodes.iter().any(|n| matches!(n, Node::Assert(..)));
        // Follow all steps that read no byte. Returns true for a match.
        let mut mark = vec![0u32; nodes.len()];
        let mut round = 0;
        let mut close =
            |from: &[usize], before: Before, after: Option<u8>, sets: &mut Vec<usize>| {
                round += 1;
                sets.clear();
                let mut stack = vec![first];
                stack.extend(from);
                let (left, right) = (before == Before::Word, after.is_some_and(word));
                // macOS takes a NUL for the end, and both ends of a line for a word edge.
                let last = after.is_none_or(|b| b == 0);
                let edge = !ripgrep && (before == Before::Line || last) || left != right;
                let mut hit = false;
                while let Some(n) = stack.pop() {
                    if std::mem::replace(&mut mark[n], round) == round {
                        continue;
                    }
                    match nodes[n] {
                        Node::Match => hit = true,
                        Node::Set(..) => sets.push(n),
                        Node::Split(a, b) => stack.extend([a, b]),
                        Node::Assert(kind, next) => {
                            if match kind {
                                Assert::Begin => before == Before::Line,
                                Assert::End => last,
                                Assert::Last => after.is_none(),
                                Assert::Edge => edge,
                                Assert::Inside => !edge,
                                Assert::WordStart => !left && right,
                                Assert::WordEnd => left && !right,
                                Assert::OpenStart => !left,
                                Assert::OpenEnd => !right,
                            } {
                                stack.push(next);
                            }
                        }
                    }
                }
                hit
            };
        // Bytes that no class tells apart share a column.
        let mut column = [0usize; 256];
        let mut samples: Vec<u8> = Vec::new();
        let mut keys = std::collections::HashMap::new();
        for b in 0..=255u8 {
            let key: Vec<bool> = nodes
                .iter()
                .filter_map(|n| match n {
                    Node::Set(set, _) => Some(has(set, b)),
                    _ => None,
                })
                .chain([edges && word(b), asserts && b == 0])
                .collect();
            column[usize::from(b)] = *keys.entry(key).or_insert_with(|| {
                samples.push(b);
                samples.len() - 1
            });
        }
        let mut states = vec![(Vec::new(), Before::Other), (Vec::new(), Before::Line)];
        let mut ids = std::collections::HashMap::from([(states[1].clone(), START)]);
        let mut next = vec![HIT; 256];
        let mut end = vec![true];
        let mut at = 1;
        let mut sets = Vec::new();
        while at < states.len() {
            let (from, before) = states[at].clone();
            let at_end = close(&from, before, None, &mut sets);
            end.push(at_end);
            let mut row = Vec::with_capacity(samples.len());
            let mut kind = None;
            let mut hit = false;
            for &b in &samples {
                // Only an assertion looks ahead, and only at these two properties.
                let ahead = Some((edges && word(b), asserts && b == 0));
                if kind != ahead {
                    kind = ahead;
                    hit = close(&from, before, Some(b), &mut sets);
                }
                if hit {
                    row.push(HIT);
                    continue;
                }
                let mut to: Vec<usize> = sets
                    .iter()
                    .filter_map(|&n| match &nodes[n] {
                        Node::Set(set, next) if has(set, b) => Some(*next),
                        _ => None,
                    })
                    .collect();
                to.sort_unstable();
                to.dedup();
                // This is known before the next byte unless an assertion looks at it.
                if to.contains(&0) {
                    row.push(HIT);
                    continue;
                }
                let before = if edges && word(b) {
                    Before::Word
                } else {
                    Before::Other
                };
                let key = (to, before);
                let id = *ids.entry(key.clone()).or_insert_with(|| {
                    states.push(key);
                    (states.len() - 1) as u16
                });
                row.push(id);
            }
            if states.len() > STATES {
                return None;
            }
            // Once an anchored match has failed, only a newline can restart it.
            if !at_end && row.iter().all(|&target| target as usize == at) {
                row.fill(SKIP);
            }
            next.extend(column.iter().map(|&c| row[c]));
            next[at * 256 + usize::from(b'\n')] = if at_end { HIT } else { START };
            at += 1;
        }
        Some(Self {
            next,
            end,
            texts: None,
            required: Vec::new(),
            only_ascii: false,
            utf8: false,
            system: None,
            failed: AtomicBool::new(false),
            parted: false,
            around: None,
            asked: AtomicUsize::new(0),
        })
    }

    /// The table can skip the rest of a failed line.
    pub(crate) fn skips_rows(&self) -> bool {
        self.next.contains(&SKIP)
    }

    /// Texts of which every match contains one.
    pub(crate) fn texts(&self) -> Option<&Texts> {
        self.texts.as_ref()
    }

    /// Can a line with characters of several bytes match otherwise in the locale?
    pub(crate) fn doubtful(&self, data: &[u8]) -> bool {
        if !self.only_ascii || data.is_ascii() {
            return false;
        }
        let Some(texts) = &self.texts else {
            return self.system().is_none();
        };
        let mut at = 0;
        while let Some(hit) = texts.find(&data[at..]) {
            let hit = at + hit;
            let start = memrchr(b'\n', &data[at..hit]).map_or(at, |i| at + i + 1);
            let end = memchr(b'\n', &data[hit..]).map_or(data.len(), |i| hit + i + 1);
            if !data[start..end].is_ascii() {
                return self.system().is_none();
            }
            at = end;
        }
        false
    }

    /// False if no line can match, also not one that is judged elsewhere.
    pub(crate) fn possible(&self, data: &[u8], fold: bool) -> bool {
        let texts = self.texts.as_ref();
        texts.is_none_or(|texts| fold && !data.is_ascii() || texts.is_match(data))
    }

    /// An inverted search often rejects many lines by their first few bytes.
    /// The caller checked the chunk for valid text already. Try the table
    /// directly before finding literals and validating each line again.
    pub(crate) fn find_inverted(&self, data: &[u8]) -> Option<usize> {
        if !self.only_ascii && !self.parted {
            let prefix = &data[..data.len().min(16)];
            // The end of the probe is not necessarily the end of a line.
            if let Some(hit) = self.scan(prefix)
                && hit < prefix.len()
            {
                return Some(hit);
            }
        }
        self.find(data)
    }

    /// A place inside or at the end of the first matching line. `data` starts with a line.
    pub(crate) fn find(&self, data: &[u8]) -> Option<usize> {
        let mut at = 0;
        loop {
            let hit = at + self.candidate(data.get(at..)?)?;
            // The table knows only the middle of `.{2,9}word.{2,9}`.
            if !self.around.as_deref().is_some_and(Around::needs_more) {
                return Some(hit);
            }
            let start = memrchr(b'\n', &data[at..hit]).map_or(at, |i| at + i + 1);
            let end = memchr(b'\n', &data[hit..]).map_or(data.len(), |i| hit + i);
            if self.parts(&data[start..end]).next().is_some() {
                return Some(hit);
            }
            at = end + 1;
        }
    }

    fn candidate(&self, data: &[u8]) -> Option<usize> {
        let Some(texts) = &self.texts else {
            return self.rows(data);
        };
        let mut at = 0;
        loop {
            let hit = at + texts.find(&data[at..])?;
            let start = memrchr(b'\n', &data[at..hit]).map_or(at, |i| at + i + 1);
            let end = memchr(b'\n', &data[hit..]).map_or(data.len(), |i| hit + i + 1);
            if let Some(i) = self.rows(&data[start..end]) {
                return Some(start + i);
            }
            at = end;
        }
    }

    /// The table decides, except for lines that only macOS can judge in a UTF-8 locale.
    fn rows(&self, data: &[u8]) -> Option<usize> {
        if !self.utf8 {
            return self.scan(data);
        }
        let mut look = Look::from(0);
        while let Some(piece) = look.next(data) {
            let odd = if self.only_ascii {
                piece.iter().position(|b| !b.is_ascii())
            } else {
                std::str::from_utf8(piece).err().map(|e| e.valid_up_to())
            };
            let start = odd.map_or(piece.len(), |odd| {
                memrchr(b'\n', &piece[..odd]).map_or(0, |i| i + 1)
            });
            if let Some(i) = self.scan(&piece[..start]) {
                return Some(look.at + i);
            }
            let Some(odd) = odd else {
                look.at += start;
                continue;
            };
            let Some(system) = self.system() else {
                self.failed.store(true, Relaxed);
                return None;
            };
            let end = memchr(b'\n', &piece[odd..]).map_or(piece.len(), |i| odd + i);
            if system.matches(&piece[start..end]) {
                return Some(look.at + start);
            }
            look.at += end + 1;
        }
        None
    }

    fn scan(&self, data: &[u8]) -> Option<usize> {
        let mut start = 0;
        'line: loop {
            let mut state = START;
            for (i, &b) in data[start..].iter().enumerate() {
                state = self.next[usize::from(state) * 256 + usize::from(b)];
                match state {
                    HIT => return Some(start + i),
                    SKIP => {
                        start += i + 1;
                        start += memchr(b'\n', &data[start..])? + 1;
                        continue 'line;
                    }
                    _ => {}
                }
            }
            let open = data.last().is_some_and(|&b| b != b'\n');
            return (open && self.end[usize::from(state)]).then_some(data.len());
        }
    }
}

#[test]
fn inverted_prefix_probe_respects_real_line_boundaries() {
    let pattern = "^(info|warning):|done$";
    let lines = Lines::like_grep(&[pattern], Syntax::Extended, false, Bounds::Open, false).unwrap();
    assert!(!lines.only_ascii && !lines.parted);
    // At 12 leading bytes, "done" ends exactly at the probe boundary.
    for suffix in ["", "\n", "X", "X\nwarning: next", "\ninfo: ok", "東京"] {
        for n in 0..=18 {
            let rows = format!("{}done{suffix}", "x".repeat(n));
            let data = rows.as_bytes();
            assert_eq!(lines.find_inverted(data), lines.find(data), "{rows:?}");
        }
    }
}

/// macOS follows only the first of several ways to match nothing, so it finds no `x foo` with
/// `(^|\b)foo`.
#[test]
fn several_ways_to_match_nothing_are_left_to_macos() {
    let new = |pattern, syntax| Lines::new(&[pattern], syntax, false, Bounds::Open, false);
    for pattern in [
        r"(^|\b)foo",
        r"(\<)?foo",
        r"\<|[ab]?",
        r"$\B|^",
        r"(a*|$)b",
        r"x(\b)*",
    ] {
        assert!(new(pattern, Syntax::Extended).is_none(), "{pattern}");
        assert!(new(pattern, Syntax::Ripgrep).is_some(), "{pattern}");
    }
    for pattern in [
        r"(^|[^a-z])foo",
        r"foo($|\()",
        r"^ *$",
        r"a*|b?",
        r"(\ba|b\b)c",
        r"^(a|b*)$",
    ] {
        assert!(new(pattern, Syntax::Extended).is_some(), "{pattern}");
    }
}

/// Each hit looked through the whole rest of the file. 12,000 of them took 1.4 s, not 0.03.
#[test]
fn a_hit_does_not_look_at_the_rest_of_a_large_file() {
    let mut text = b"id\n".to_vec();
    text.extend("\u{e9}\n".repeat(8 << 20).bytes());
    let lines = Lines::like_grep(&["i[d]"], Syntax::Basic, false, Bounds::Open, false).unwrap();
    let time = || {
        let start = std::time::Instant::now();
        assert_eq!(lines.find(&text), Some(1));
        start.elapsed()
    };
    let best = (0..5).map(|_| time()).min().unwrap();
    assert!(best < std::time::Duration::from_millis(1), "{best:?}");
}

#[test]
fn lines_match_like_macos_grep() {
    use std::io::Write;
    // The first letter of a class alone must not pick the lines to look at.
    let lines = Lines::new(&["[Aa]foo"], Syntax::Extended, false, Bounds::Open, false).unwrap();
    assert_eq!(lines.find(b"x\nafoo\n"), Some(5));
    let anchor = Lines::new(
        &["^n[ae]x$|^q."],
        Syntax::Ripgrep,
        false,
        Bounds::Open,
        false,
    )
    .unwrap();
    assert_eq!(anchor.find(b"none qx\n\nno\nnex"), Some(15));
    assert_eq!(anchor.find(b"nexx\nq!\n"), Some(6));
    assert_eq!(anchor.find(b"other\nno nex"), None);
    // JUTILS_CASES=20000 for the long comparison.
    let cases: usize = std::env::var("JUTILS_CASES").map_or(150, |v| v.parse().unwrap());
    let mut seed = std::env::var("JUTILS_SEED").map_or(7u64, |v| v.parse().unwrap());
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    const ATOMS: &[&str] = &[
        "a",
        "b",
        "ab",
        "foo",
        "_",
        "9",
        " ",
        ".",
        "\\.",
        "[ab]",
        "[Aa]foo",
        "[^a]",
        "[a-c9]",
        "[]b]",
        "[[:space:]]",
        "[^[:alnum:]_]",
        "[\\w]",
        "\\w",
        "\\W",
        "\\s",
        "\\S",
        "\\d",
        "\\D",
        "\\b",
        "\\B",
        "\\<",
        "\\>",
        "^",
        "$",
        "(",
        ")",
        "|",
        "\\(",
        "\\)",
        "\\|",
        "*",
        "+",
        "?",
        "\\+",
        "\\?",
        "{2}",
        "{1,}",
        "{0,2}",
        "\\{1,2\\}",
        ".*",
        "A",
        "-",
        "\"",
        "/",
        "\u{e9}",
        "\\{",
        "}",
        "]",
        "[a-]",
        "[b-a]",
        "\\/",
        ",",
        "k",
        "s",
        "i",
        "[a-z]",
        "[^k]",
        "[k]",
        "[I]",
        "[[:alpha:]]",
        "[[:punct:]]",
        "\\bfoo\\b",
        "\\<ab",
    ];
    const TEXT: &[&str] = &[
        "a",
        "b",
        "ab",
        "foo",
        "_",
        "9",
        " ",
        ".",
        "\t",
        "A",
        "B",
        "-",
        "\"",
        "/",
        "\u{e9}",
        "{",
        "}",
        "]",
        "(",
        ")",
        "|",
        "*",
        "+",
        "?",
        "\\",
        "^",
        "$",
        "\n",
        "\n",
        "\n",
        ",",
        "w",
        "\0",
        // The locale without letters of several bytes stops before these.
        "\u{20ac}",
        "\u{1f600}",
        "\u{17f}",
        "\u{212a}",
        "\u{130}",
        "k",
        "s",
        "\u{2028}",
        "i",
        "\u{2019}",
        "\u{2014}",
        "\u{4e2d}",
        "\u{a0}",
        "\u{ff11}",
        "\u{301}",
    ];
    let (mut known, mut asked) = (0, 0);
    for case in 0..cases {
        let pattern: String = (0..1 + pick(6)).map(|_| ATOMS[pick(ATOMS.len())]).collect();
        let utf8 = pick(2) == 0;
        let known_text = if utf8 { TEXT.len() } else { TEXT.len() - 15 };
        let text: String = (0..pick(60)).map(|_| TEXT[pick(known_text)]).collect();
        let (flag, syntax) = [
            ("-E", Syntax::Extended),
            ("-G", Syntax::Basic),
            ("-F", Syntax::Fixed),
        ][pick(8).min(4) % 3];
        let (fold, whole, color) = (pick(4) == 0, pick(8) == 0, pick(4) == 0);
        let bounds = if whole { Bounds::Line } else { Bounds::Open };
        let lines = if utf8 {
            Lines::like_grep(&[&pattern], syntax, fold, bounds, color)
        } else {
            Lines::new(&[&pattern], syntax, fold, bounds, false)
        };
        let Some(lines) = lines else {
            continue;
        };
        let mut text = text.into_bytes();
        if utf8 && pick(3) == 0 {
            // Bytes that are no character, and the start of one.
            for b in &mut text {
                *b = match b {
                    b'{' => 0xff,
                    b'}' => 0xc3,
                    _ => *b,
                };
            }
        }
        // With a NUL in the first 32 KB macOS grep would read all of it byte by byte.
        if utf8 && text.contains(&0) {
            text.splice(..0, [&[b'~'; 32768][..], b"\n"].concat());
        }
        assert!(!utf8 || !lines.doubtful(&text));
        asked += usize::from(utf8 && lines.only_ascii && !text.is_ascii());
        known += 1;
        let mut got = Vec::new();
        let mut at = 0;
        while let Some(hit) = lines.find(&text[at..]) {
            let hit = at + hit;
            let start = memrchr(b'\n', &text[..hit]).map_or(0, |i| i + 1);
            let end = memchr(b'\n', &text[hit..]).map_or(text.len(), |i| hit + i);
            let number = 1 + text[..start].iter().filter(|&&b| b == b'\n').count();
            got.extend(format!("{number}:").bytes());
            got.extend(&text[start..end]);
            got.push(b'\n');
            at = (end + 1).min(text.len());
        }
        assert!(!lines.failed());
        let mut cmd = std::process::Command::new("/usr/bin/grep");
        cmd.env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" });
        cmd.args([flag, "-an"]);
        cmd.args(fold.then_some("-i")).args(whole.then_some("-x"));
        cmd.args(color.then_some("--color=never"));
        let mut child = cmd
            .args(["-e", &pattern])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(&text);
        let want = child.wait_with_output().unwrap();
        assert!(
            want.stderr.is_empty() && got == want.stdout,
            "case {case} {flag} {pattern:?} fold {fold} whole {whole} utf8 {utf8} text {:?}\ngot {:?}\nwant {want:?}",
            text.escape_ascii().to_string(),
            got.escape_ascii().to_string()
        );
    }
    assert!(known > cases / 5, "{known}");
    // Lines that only the locale can decide.
    assert!(asked > cases / 20, "{asked}");
}

/// `-o` prints every match of a line. The ones between any characters come without regexec.
#[test]
fn parts_are_the_matches_that_macos_grep_prints() {
    use std::io::Write;
    // JUTILS_CASES=20000 for the long comparison.
    let cases: usize = std::env::var("JUTILS_CASES").map_or(150, |v| v.parse().unwrap());
    let mut seed = std::env::var("JUTILS_SEED").map_or(9u64, |v| v.parse().unwrap());
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    const DOTS: &[&str] = &[
        "", "", ".", ".*", ".+", "..", ".?", ".{0,2}", ".{1,3}", ".{2}", ".{0,9}", ".{3,}",
        ".{0,40}", ".{0,255}", ".{60}",
    ];
    const WORDS: &[&str] = &[
        "a", "b", "ab", "ba", "aab", "aba", "abab", "foo", "fo", "ofo", "k", "Sa", "foo", "ab",
    ];
    const OTHER: &[&str] = &[
        "\\.",
        "[ab]",
        "[^a]",
        "[a-b]o",
        "a.",
        "a+",
        "ab?",
        "\\bab",
        "ab\\b",
        "^a",
        "b$",
        "\\wo",
        "[[:alpha:]]b",
        "oo*",
        "a.*b",
        "(ab)+",
        "\\<a",
        "[k]",
        "(a|^b)o",
        "a{2}",
    ];
    const TEXT: &[&str] = &[
        "a",
        "a",
        "a",
        "b",
        "b",
        "b",
        "f",
        "o",
        "o",
        "ab",
        "foo",
        "k",
        "K",
        "s",
        "A",
        "B",
        "F",
        " ",
        ".",
        "_",
        "x",
        "\r",
        "\u{e9}",
        "\u{20ac}",
        "\u{1f600}",
        "\u{212a}",
        "\u{17f}",
        "\u{ffff}",
        "\u{301}",
    ];
    let (mut known, mut quick) = (0, 0);
    for case in 0..cases {
        let mut words: Vec<_> = (0..1 + pick(4)).map(|_| WORDS[pick(WORDS.len())]).collect();
        if pick(3) == 0 {
            words[0] = OTHER[pick(OTHER.len())];
        }
        let middle = match pick(4) {
            0 => words.concat(),
            1 => words[0].to_owned(),
            _ => format!("({})", words.join("|")),
        };
        let [before, behind] = [0; 2].map(|_| DOTS[pick(DOTS.len())]);
        let mut pattern = format!("{before}{middle}{behind}");
        let (flag, syntax) = [
            ("-E", Syntax::Extended),
            ("-G", Syntax::Basic),
            ("-F", Syntax::Fixed),
        ][pick(6).min(3) % 3];
        if syntax == Syntax::Basic {
            let special = |c: char| {
                if "(){}|+?".contains(c) {
                    format!("\\{c}")
                } else {
                    c.into()
                }
            };
            pattern = pattern.chars().map(special).collect();
        } else if syntax == Syntax::Fixed {
            pattern = words[0].to_owned();
        }
        let (fold, utf8) = (pick(3) == 0, pick(2) == 0);
        let Some(lines) = Lines::with_parts(&pattern, syntax, fold, utf8) else {
            continue;
        };
        known += 1;
        quick += usize::from(lines.around.is_some());
        let letters = if pick(2) == 0 {
            TEXT.len()
        } else {
            TEXT.len() - 7
        };
        let row = |pick: &mut dyn FnMut(usize) -> usize| {
            let long = [4, 12, 12, 12, 40, 40, 40, 700][pick(8)];
            let row: Vec<_> = (0..pick(long)).map(|_| TEXT[pick(letters)]).collect();
            row.concat()
        };
        let rows: Vec<_> = (0..30).map(|_| row(&mut pick)).collect();
        let mut text = rows.join("\n").into_bytes();
        if utf8 && pick(3) == 0 {
            // Bytes that are no character, and the start of one.
            for b in &mut text {
                *b = match b {
                    b'_' => 0xff,
                    b'x' => 0xc3,
                    _ => *b,
                };
            }
        }
        if pick(8) == 0 {
            // With a NUL in the first 32 KB macOS grep would read all of it byte by byte.
            text.splice(..0, [&[b'~'; 32768][..], b"\nab\0ab\n"].concat());
        }
        let mut got = Vec::new();
        let (mut at, mut number) = (0, 1);
        while let Some(hit) = lines.find(&text[at..]) {
            let start = memrchr(b'\n', &text[..at + hit]).map_or(0, |i| i + 1);
            let end = memchr(b'\n', &text[at + hit..]).map_or(text.len(), |i| at + hit + i);
            number += text[at..start].iter().filter(|&&b| b == b'\n').count();
            let before = got.len();
            for part in lines.parts(&text[start..end]) {
                got.extend(format!("{number}:").bytes());
                got.extend(part);
                got.push(b'\n');
            }
            assert!(
                got.len() > before,
                "case {case} {pattern:?} chose a line without a match"
            );
            number += 1;
            at = (end + 1).min(text.len());
        }
        assert!(!lines.failed());
        let mut cmd = std::process::Command::new("/usr/bin/grep");
        cmd.env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" });
        cmd.args([flag, "-aon"]).args(fold.then_some("-i"));
        let mut child = cmd
            .args(["-e", &pattern])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let want = std::thread::scope(|scope| {
            // Its answer can be longer than a pipe holds.
            scope.spawn(move || input.write_all(&text));
            child.wait_with_output().unwrap()
        });
        let rows = |out: &[u8]| -> Vec<_> {
            let rows = out.split(|&b| b == b'\n');
            rows.map(|row| row.escape_ascii().to_string()).collect()
        };
        let (got, said) = (rows(&got), rows(&want.stdout));
        let other = got.iter().zip(&said).find(|(got, want)| got != want);
        assert!(
            want.stderr.is_empty() && got == said,
            "case {case} {flag} {pattern:?} fold {fold} utf8 {utf8} {other:?}"
        );
    }
    assert!(
        known > cases * 2 / 3 && quick > cases / 4,
        "{known} {quick}"
    );
}

/// The packed search takes blocks of 16 bytes, so 16 places to start are all there are.
#[test]
fn packed_texts_name_the_same_line_at_every_place_and_length() {
    let mut seed = 5u64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    let long: Vec<String> = (0..70).map(|i| format!("{:b}", i + 8)).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    let sets: [&[&str]; 9] = [
        &["abc"],
        // In `aaaab` the word starts right behind a place that only looks like its start.
        &["aaab", "bbba"],
        &["abc", "cab"],
        &["a", "bc"],
        &["abca", "abcb", "ABab"],
        &["aab", "aba", "abb", "baa", "bab", "bba", "bbb", "aaaa"],
        &[
            "abc", "acb", "bac", "bca", "cab", "cba", "aabb", "bbcc", "ccaa",
        ],
        &long[..40],
        &long,
    ];
    let inputs = [
        &b"abcABC\n"[..],
        b"abcdefgh \n",
        b"ab\n\0\xc3\xa9",
        b"aabb\n",
        b"01\n",
    ];
    for letters in inputs {
        let data: Vec<u8> = (0..272).map(|_| letters[random(letters.len())]).collect();
        let line = |at: usize| data[..at].iter().filter(|&&b| b == b'\n').count();
        for (texts, fold) in sets
            .iter()
            .flat_map(|texts| [(texts, false), (texts, true)])
        {
            let same = |part: &[u8], text: &str| {
                part == text.as_bytes() || fold && part.eq_ignore_ascii_case(text.as_bytes())
            };
            let hits: Vec<_> = (0..data.len())
                .flat_map(|at| texts.iter().map(move |text| (at, at + text.len(), *text)))
                .filter(|&(at, end, text)| data.get(at..end).is_some_and(|part| same(part, text)))
                .map(|(at, end, _)| (at, end, line(at)))
                .collect();
            let found = Texts::new(texts, fold).unwrap();
            for from in 0..16 {
                for end in from..=from + 256 {
                    let inside = hits.iter().filter(|hit| hit.0 >= from && hit.1 <= end);
                    let want = inside.map(|hit| hit.2).min();
                    let got = found.find(&data[from..end]).map(|at| line(from + at));
                    assert_eq!(got, want, "{texts:?} {fold} {from} {end}");
                }
            }
        }
    }
}

/// Nearly every place looks like a start, so the automaton takes stretches of 1 KiB.
#[test]
fn texts_behind_rows_of_one_letter_are_found_at_every_distance() {
    let found = Texts::new(&["aaab", "aaaaacd"], false).unwrap();
    for len in (0..2600).chain(3000..3300).chain(7100..7400) {
        let mut text = vec![b'a'; len];
        for (end, least) in [(&b"\n"[..], usize::MAX), (b"b", 3), (b"cd", 5)] {
            text.truncate(len);
            text.extend(end);
            let start = (len >= least).then(|| len - least);
            assert_eq!(found.find(&text), start, "{len} {end:?}");
        }
    }
}

/// `workerz|timeoutz` took twice the time while every "wor" and "tim" was looked at.
#[test]
fn texts_with_rare_bytes_stay_with_the_automaton() {
    let fast = |texts: &[&str], fold| Texts::new(texts, fold).unwrap().fast.is_some();
    assert!(!fast(&["workerz", "timeoutz"], false));
    assert!(!fast(&["quiet"], true));
    assert!(fast(&["worker", "timeout"], false));
    assert!(fast(&["workerz", "timeout"], false));
    assert!(fast(&["Kernel"], true));
    assert!(fast(&["aq", "bz", "cj", "dX"], false));
    assert!(fast(&["index", "maximum"], false));
    assert!(!fast(&["index", "context", "max"], true));
}

/// Twelve words behind eight spaces took ten times the time in rows of 70 spaces: every place was
/// compared with all of them. A hundred names of tests took six times the time in a log with another
/// such name in each row. Now the automaton takes most of such rows.
#[test]
fn many_texts_that_start_alike_are_left_to_the_automaton_where_nothing_else_is() {
    let words: Vec<_> = (0..12).map(|i| format!("        word{i}")).collect();
    let names: Vec<_> = (1000..1100).map(|i| format!("test_order{i}")).collect();
    let spaces = format!("{}}}\n", " ".repeat(70));
    let row = "2026-12-30 12:00:01 info ok   test_basket_123456\n";
    for (texts, row) in [(words, &spaces[..]), (names, row)] {
        let found = Texts::new(&texts, false).unwrap();
        assert!(found.fast.is_some());
        let mut data = row.repeat(20_000).into_bytes();
        let time = |find: &dyn Fn(&[u8]) -> Option<usize>| {
            let start = std::time::Instant::now();
            assert_eq!(find(&data), None);
            start.elapsed()
        };
        let mut rounds = Vec::new();
        // The best of five rounds, or of more next to other programs.
        let fast = (1..=30).any(|round| {
            let own = time(&|data| found.find(data));
            let automaton = time(&|data| found.all.find(data).map(|hit| hit.start()));
            rounds.push((own, automaton));
            let own = rounds.iter().map(|round| round.0).min().unwrap();
            let automaton = rounds.iter().map(|round| round.1).min().unwrap();
            // On Intel it finds a letter that no row has, and skips all of them in 20 µs.
            round >= 5 && own < 3 * automaton.max(std::time::Duration::from_micros(100))
        });
        assert!(fast, "{rounds:?}");
        let end = data.len();
        data.extend(texts[7].as_bytes());
        assert_eq!(found.find(&data), Some(end));
    }
}
