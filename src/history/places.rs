//! The paths behind a Git command, as Git reads them. None for every form that is not known here.
use super::entries::{Entries, plain};
use super::status::open;
use std::path::Path;

/// One path, as seen from the top of the files.
struct Place {
    path: String,
    /// Up to here it stands for itself.
    plain: usize,
    /// It says what to leave out.
    out: bool,
}

pub(super) struct Places(Vec<Place>);

/// Git's `*` and `?` stand for a slash too.
fn fits(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                p += 1;
                star = Some((p, t));
            }
            Some(&b) if b == b'?' || b == text[t] => {
                p += 1;
                t += 1;
            }
            _ => {
                let Some((after, from)) = star else {
                    return false;
                };
                (p, t) = (after, from + 1);
                star = Some((after, t));
            }
        }
    }
    pattern[p..].iter().all(|&b| b == b'*')
}

impl Place {
    fn new(word: &str, from: &str, top: &Path) -> Option<Self> {
        let left = word.strip_prefix(':').map(|rest| {
            let rest = rest
                .strip_prefix("(exclude)")
                .or(rest.strip_prefix(['!', '^']))?;
            // Other signs have a meaning of their own.
            let usual = |c: char| c.is_ascii_alphanumeric() || "*?.".contains(c);
            rest.starts_with(usual).then_some(rest)
        });
        let (word, out) = match left {
            Some(rest) => (rest?, true),
            None => (word, false),
        };
        if word.is_empty() || !plain(word.as_bytes()) || word.contains('[') {
            return None;
        }
        let (word, from) = match word.starts_with('/') {
            true => (Path::new(word).strip_prefix(top).ok()?.to_str()?, ""),
            false => (word, from),
        };
        let mut parts: Vec<_> = from.split_terminator('/').collect();
        for part in word.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(parts.pop()?),
                part => parts.push(part),
            }
        }
        let mut path = parts.join("/");
        if !path.is_empty() && matches!(word.rsplit('/').next(), Some("" | "." | "..")) {
            path.push('/');
        }
        let plain = path.find(['*', '?']).unwrap_or(path.len());
        Some(Self { path, plain, out })
    }

    fn holds(&self, path: &str) -> bool {
        let (own, path) = (self.path.as_bytes(), path.as_bytes());
        if path.starts_with(own) && matches!(path.get(own.len()), None | Some(b'/')) {
            return true;
        }
        own.is_empty()
            || own.ends_with(b"/") && path.starts_with(own)
            || self.plain < own.len()
                && path.starts_with(&own[..self.plain])
                && fits(&own[self.plain..], &path[self.plain..])
    }
}

impl Places {
    /// `from` is the current folder below `top`, empty or with a slash at its end. Without a word
    /// that names something all files below `usual` count.
    pub(super) fn new(words: &[&str], from: &str, top: &Path, usual: &str) -> Option<Self> {
        // A star in the name of a folder would be one in the path.
        if !plain(from.as_bytes()) || from.contains(['*', '?', '[']) {
            return None;
        }
        let places = words.iter().map(|word| Place::new(word, from, top));
        let mut places: Vec<_> = places.collect::<Option<_>>()?;
        if places.iter().all(|place| place.out) {
            places.push(Place {
                path: usual.to_owned(),
                plain: usual.len(),
                out: false,
            });
        }
        Some(Self(places))
    }

    pub(super) fn hold(&self, path: &str) -> bool {
        let holds = |out| {
            let mut places = self.0.iter().filter(|place| place.out == out);
            places.any(|place| place.holds(path))
        };
        holds(false) && !holds(true)
    }

    /// Whether each one is a tracked file or a folder with one, and none says what to leave out.
    /// Git complains about a folder in front of them that is gone, and about an ignore file there
    /// that is a link.
    pub(super) fn tracked(&self, entries: &Entries<'_>, top: &Path) -> bool {
        let clear = |folder: &Path| open(&top.join(folder).join(".gitignore")).is_some();
        self.0.iter().all(|place| {
            let path = place.path.trim_end_matches('/');
            let whole = !place.out && place.plain == place.path.len();
            let front = &place.path[..place.path.rfind('/').unwrap_or(0)];
            let known = path.is_empty()
                || entries.knows(path) && Path::new(front).ancestors().all(clear);
            whole && known && top.join(front).is_dir()
        })
    }

    /// Whether something in this folder can count.
    pub(super) fn lead(&self, folder: &str) -> bool {
        self.0.iter().filter(|place| !place.out).any(|place| {
            let mut both = place.path[..place.plain].bytes().zip(folder.bytes());
            both.all(|(a, b)| a == b)
        })
    }
}
