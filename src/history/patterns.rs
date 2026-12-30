//! The patterns of `.gitignore` and `.gitattributes`, as Git reads them.
//! None for the rare forms that need Git itself.

#[derive(Debug)]
enum Token {
    Byte(u8),
    /// `?`, and no slash.
    Any,
    Star,
    /// `**/` at the start of a name: any folders, also none.
    Folders,
    /// `**` at the end after a slash.
    Rest,
    Class(bool, Vec<(u8, u8)>),
}

#[derive(Debug)]
enum Shape {
    Plain(Vec<u8>),
    /// `*` and a plain text.
    End(Vec<u8>),
    Glob(Vec<Token>),
}

#[derive(Debug)]
pub(super) struct Pattern {
    shape: Shape,
    /// Meant for the name alone, in every folder.
    name: bool,
    /// Meant for folders alone.
    folder: bool,
}

fn special(b: u8) -> bool {
    matches!(b, b'*' | b'?' | b'[' | b'\\')
}

/// A class, from behind its bracket. With `fold` the text is in small letters, and Git then
/// finds a capital letter in a range but not one that stands alone.
fn class(text: &[u8], at: &mut usize, fold: bool) -> Option<Token> {
    let not = matches!(text.get(*at), Some(b'!' | b'^'));
    *at += usize::from(not);
    let start = *at;
    let mut ranges = Vec::new();
    loop {
        let low = *text.get(*at)?;
        *at += 1;
        if low == b']' && *at > start + 1 {
            return Some(Token::Class(not, ranges));
        }
        // Escapes, named classes and letters of several bytes.
        if low == b'\\' || !low.is_ascii() || low == b'[' && text.get(*at) == Some(&b':') {
            return None;
        }
        // Git takes the start of a range for itself too, so `[9-0]` still finds a nine.
        if !(fold && low.is_ascii_uppercase()) {
            ranges.push((low, low));
        }
        let high = match text.get(*at..*at + 2) {
            Some(&[b'-', high]) if high != b']' => high,
            _ => continue,
        };
        if high == b'\\' || !high.is_ascii() {
            return None;
        }
        *at += 2;
        ranges.push((low, high));
        let (low, high) = (low.max(b'A'), high.min(b'Z'));
        if fold && low <= high {
            ranges.push((low.to_ascii_lowercase(), high.to_ascii_lowercase()));
        }
    }
}

fn tokens(text: &[u8], name: bool, fold: bool) -> Option<Vec<Token>> {
    let mut all = Vec::new();
    let mut at = 0;
    while let Some(&b) = text.get(at) {
        at += 1;
        all.push(match b {
            b'?' => Token::Any,
            b'[' => class(text, &mut at, fold)?,
            b'\\' => {
                at += 1;
                Token::Byte(*text.get(at - 1).filter(|b| **b != b'/')?)
            }
            b'*' => {
                let first = at - 1;
                while text.get(at) == Some(&b'*') {
                    at += 1;
                }
                if name || at == first + 1 {
                    Token::Star
                } else if first > 0 && text[first - 1] != b'/' {
                    // Two stars next to a letter. Versions of Git differ here.
                    return None;
                } else {
                    match text.get(at) {
                        None => Token::Rest,
                        Some(b'/') => {
                            at += 1;
                            Token::Folders
                        }
                        Some(_) => return None,
                    }
                }
            }
            b if fold => Token::Byte(b.to_ascii_lowercase()),
            b => Token::Byte(b),
        });
    }
    // One bit for each token and one for the end.
    (all.len() < 128).then_some(all)
}

/// Follows every way through the pattern at once, so many stars cost no more time than one.
fn fits(tokens: &[Token], text: &[u8]) -> bool {
    let mut now = 1u128;
    for at in 0..=text.len() {
        let byte = text.get(at).copied();
        let starts = at == 0 || text[at - 1] == b'/';
        let mut next = 0;
        while now != 0 {
            let place = now.trailing_zeros() as usize;
            now &= now - 1;
            let Some(token) = tokens.get(place) else {
                if byte.is_none() {
                    return true;
                }
                continue;
            };
            let (here, after) = (1 << place, 2 << place);
            if matches!(token, Token::Star) || matches!(token, Token::Folders) && starts {
                now |= after;
            }
            next |= match (token, byte) {
                (Token::Rest, _) => return true,
                (_, None) => 0,
                (Token::Folders, _) => here,
                (_, Some(b'/')) => match token {
                    Token::Byte(b'/') => after,
                    _ => 0,
                },
                (Token::Star, _) => here,
                (Token::Any, _) => after,
                (Token::Byte(want), Some(b)) if *want == b => after,
                (Token::Class(not, set), Some(b)) => {
                    let within = set.iter().any(|&(low, high)| (low..=high).contains(&b));
                    if within == *not { 0 } else { after }
                }
                _ => 0,
            };
        }
        now = next;
    }
    false
}

impl Pattern {
    /// The inner None is a pattern that fits nothing. `!` is not part of the text.
    pub(super) fn read(text: &[u8], fold: bool) -> Option<Option<Self>> {
        let folder = text.ends_with(b"/");
        let text = text.strip_suffix(b"/").unwrap_or(text);
        let name = !text.contains(&b'/');
        let text = text.strip_prefix(b"/").unwrap_or(text);
        if text.is_empty() {
            return Some(None);
        }
        let plain = |text: &[u8]| !text.iter().any(|&b| special(b));
        let small = |text: &[u8]| match fold {
            true => text.to_ascii_lowercase(),
            false => text.to_vec(),
        };
        let shape = match text {
            text if plain(text) => Shape::Plain(small(text)),
            [b'*', rest @ ..] if name && plain(rest) => Shape::End(small(rest)),
            text => Shape::Glob(tokens(text, name, fold)?),
        };
        Some(Some(Self {
            shape,
            name,
            folder,
        }))
    }

    /// The path starts at the folder of the pattern. Both texts are in small letters if the
    /// pattern was read that way.
    pub(super) fn fits(&self, path: &[u8], folder: bool) -> bool {
        if self.folder && !folder {
            return false;
        }
        let text = match memchr::memrchr(b'/', path) {
            Some(cut) if self.name => &path[cut + 1..],
            _ => path,
        };
        match &self.shape {
            Shape::Plain(plain) => plain == text,
            Shape::End(end) => text.ends_with(end),
            Shape::Glob(tokens) => fits(tokens, text),
        }
    }
}

/// One ignore file. The last line that fits decides.
#[derive(Debug, Default)]
pub(super) struct Rules(Vec<(bool, Pattern)>);

impl Rules {
    pub(super) fn read(data: &[u8], fold: bool) -> Option<Self> {
        if data.contains(&0) || data.len() > 1 << 20 {
            return None;
        }
        let mut rules = Vec::new();
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
        for line in data.split(|&b| b == b'\n') {
            if line.starts_with(b"#") {
                continue;
            }
            let mut line = line.strip_suffix(b"\r").unwrap_or(line);
            // Spaces at the end count after a backslash alone.
            while let Some(rest) = line.strip_suffix(b" ") {
                let slashes = rest.iter().rev().take_while(|b| **b == b'\\').count();
                if slashes % 2 == 1 {
                    break;
                }
                line = rest;
            }
            let (takes, line) = line
                .strip_prefix(b"!")
                .map_or((false, line), |line| (true, line));
            if let Some(pattern) = Pattern::read(line, fold)? {
                rules.push((!takes, pattern));
            }
        }
        Some(Self(rules))
    }

    /// True leaves the path out, false takes it back.
    pub(super) fn judge(&self, path: &[u8], folder: bool) -> Option<bool> {
        let mut rules = self.0.iter().rev();
        rules
            .find(|(_, pattern)| pattern.fits(path, folder))
            .map(|rule| rule.0)
    }
}
