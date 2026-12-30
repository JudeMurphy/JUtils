//! Does a line match a grep pattern? Only yes or no, so one table answers exactly.
//! Every form this parser does not know, errors included, belongs to macOS grep.

use aho_corasick::AhoCorasick;
use memchr::{memchr, memrchr};
use std::{
    ffi::CString,
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering::Relaxed},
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
    texts: Option<AhoCorasick>,
    /// Small sets of required literals for case-sensitive ripgrep block checks.
    pub(crate) required: Vec<Vec<u8>>,
    /// The locale or ripgrep can answer otherwise where a character has several bytes.
    pub(crate) only_ascii: bool,
    /// Decides those lines like macOS grep, and lines that are no valid text. Few searches need it.
    system: Option<System>,
    /// That was needed and not possible.
    failed: AtomicBool,
}

type System = LazyLock<Option<Expressions>, Box<dyn FnOnce() -> Option<Expressions> + Send>>;

/// The regular expressions of macOS in its UTF-8 locale. macOS grep uses them for every line.
struct Expressions {
    all: Vec<libc::regex_t>,
    locale: libc::locale_t,
    whole: bool,
}

// SAFETY: they do not change once they are compiled, and any thread may call regexec.
unsafe impl Send for Expressions {}
// SAFETY: as above.
unsafe impl Sync for Expressions {}

impl Expressions {
    /// With `places` it looks for the end of a match too, and stops at a byte that is no text.
    fn new(
        patterns: &[CString],
        syntax: Syntax,
        fold: bool,
        whole: bool,
        places: bool,
    ) -> Option<Self> {
        // The flags of macOS grep.
        const ENHANCED: libc::c_int = 0o400;
        let mut flags = libc::REG_NEWLINE
            | match syntax {
                Syntax::Fixed => libc::REG_NOSPEC,
                Syntax::Basic => ENHANCED,
                Syntax::Extended => ENHANCED | libc::REG_EXTENDED,
                Syntax::Ripgrep => return None,
            };
        flags |= if fold { libc::REG_ICASE } else { 0 };
        flags |= if whole || places { 0 } else { libc::REG_NOSUB };
        // SAFETY: the name is a string that ends with NUL.
        let locale = unsafe {
            libc::newlocale(
                libc::LC_CTYPE_MASK,
                c"en_US.UTF-8".as_ptr(),
                std::ptr::null_mut(),
            )
        };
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

    fn matches(&self, line: &[u8]) -> bool {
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
        let ripgrep = syntax == Syntax::Ripgrep;
        let mut only_ascii = false;
        let mut parts = Vec::new();
        for text in patterns {
            if text.is_empty() || text.contains(['\n', '\0']) || utf8 && !text.is_ascii() {
                return None;
            }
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
            only_ascii |= p.only_ascii || syntax == Syntax::Fixed && fold;
            parts.push(ast);
        }
        let mut ast = Ast::Any(parts);
        let sides = match bounds {
            Bounds::Open => None,
            Bounds::Word => Some((Assert::OpenStart, Assert::OpenEnd)),
            Bounds::Line => Some((Assert::Begin, Assert::Last)),
        };
        if let Some((begin, end)) = sides {
            ast = Ast::Cat(vec![Ast::Assert(begin), ast, Ast::Assert(end)]);
        }
        only_ascii |= bounds == Bounds::Word;
        let mut nodes = vec![Node::Match];
        let first = compile(&ast, 0, &mut nodes)?;
        let mut required = Vec::new();
        let texts = texts(&ast, fold)
            .filter(|all| all.len() <= 64 && all.iter().all(|text| text.len() > 2))
            .and_then(|all| {
                let ac = AhoCorasick::builder()
                    .ascii_case_insensitive(fold)
                    .build(&all)
                    .ok()?;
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
        lines.system = Some(LazyLock::new(Box::new(move || {
            Expressions::new(&patterns, syntax, fold, whole, color)
        })));
        Some(lines)
    }

    fn system(&self) -> Option<&Expressions> {
        self.system.as_ref().and_then(|system| system.as_ref())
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
            system: None,
            failed: AtomicBool::new(false),
        })
    }

    /// The table can skip the rest of a failed line.
    pub(crate) fn skips_rows(&self) -> bool {
        self.next.contains(&SKIP)
    }

    /// Texts of which every match contains one.
    pub(crate) fn texts(&self) -> Option<&AhoCorasick> {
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
            let hit = at + hit.start();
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

    /// A place inside or at the end of the first matching line. `data` starts with a line.
    pub(crate) fn find(&self, data: &[u8]) -> Option<usize> {
        let Some(texts) = &self.texts else {
            return self.rows(data);
        };
        let mut at = 0;
        loop {
            let hit = at + texts.find(&data[at..])?.start();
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
        if self.system.is_none() {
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
