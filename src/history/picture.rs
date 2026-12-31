//! `git diff --stat`: the changed files with their numbers of lines, as Git draws them.
use super::entries::{Entries, Entry, LINK};
use super::patterns::Pattern;
use super::status::{local, open, whole};
use super::*;
use std::collections::HashMap;
use std::os::unix::ffi::OsStringExt;

/// The files with attributes, read when a change needs them.
pub(super) struct Attributes<'a> {
    entries: &'a Entries<'a>,
    /// The folder with the files, as seen from the current one.
    top: PathBuf,
    fold: bool,
    /// Those of the repository, then those of the user and of the machine.
    first: Vec<Line>,
    last: Vec<Line>,
    folders: HashMap<String, Vec<Line>>,
}

/// What a line says about the content of its files.
#[derive(Clone, Copy, Default)]
pub(super) struct Content {
    /// Git takes it for text (true) or not. The inner None: it looks at the bytes.
    text: Option<Option<bool>>,
    /// Git can change the ends of lines, but only those with a carriage return.
    pub(super) ends: bool,
}

impl Content {
    /// What the attributes say. None when the bytes decide.
    pub(super) fn text(self) -> Option<bool> {
        self.text.flatten()
    }

    /// They name a way to compare the file.
    pub(super) fn driver(self) -> bool {
        self.text == Some(None)
    }
}

type Line = (Pattern, Content);

/// The lines of one file. None for an attribute that can change in another way what Git reads.
fn attributes(data: &[u8], fold: bool) -> Option<Vec<Line>> {
    let mut lines = Vec::new();
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if memchr::memchr(0, data).is_some() {
        return None;
    }
    for whole in std::str::from_utf8(data).ok()?.lines() {
        let line = whole.trim_matches([' ', '\t']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Git leaves out a longer line with a warning.
        if whole.len() >= 2048 {
            return None;
        }
        let mut words = line
            .split([' ', '\t', '\r'])
            .filter(|word| !word.is_empty());
        let pattern = words.next()?;
        // Quotes, macros and patterns that Git warns about.
        if pattern.starts_with(['"', '[', '!']) || pattern.ends_with('/') {
            return None;
        }
        let mut content = Content::default();
        for word in words {
            // Behind a sign Git takes no notice of a value.
            let name = word.split('=').next()?;
            let off = name.starts_with('-');
            let name = name.strip_prefix(['-', '!']).unwrap_or(name);
            let usual = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
            match (word, name) {
                ("diff", _) => content.text = Some(Some(true)),
                ("binary", _) => content.text = Some(Some(false)),
                ("-text", _) => {}
                ("text" | "text=auto" | "eol=lf", _) => content.ends = true,
                (_, "diff") if off => content.text = Some(Some(false)),
                // Another driver has other words for functions, nothing more.
                (_, "diff") => content.text = Some(None),
                (_, "merge" | "export-ignore") => {}
                (_, name) if name.starts_with("linguist-") && name.bytes().all(usual) => {}
                _ => return None,
            }
        }
        if let Some(pattern) = Pattern::read(pattern.as_bytes(), fold)? {
            lines.push((pattern, content));
        }
    }
    Some(lines)
}

impl<'a> Attributes<'a> {
    /// `own` is the folder with the settings of the user, `machine` the files for everybody.
    pub(super) fn new(
        entries: &'a Entries<'a>,
        repo: &Repository,
        own: &Path,
        machine: &[PathBuf],
        top: PathBuf,
    ) -> Option<Self> {
        let read = |path: &Path| attributes(&small(path)?.unwrap_or_default(), repo.ignore_case);
        let mut last = Vec::new();
        for path in machine {
            last.extend(read(path)?);
        }
        last.extend(read(&own.join("attributes"))?);
        let first = read(&repo.common.join("info/attributes"))?;
        Some(Self {
            entries,
            top,
            fold: repo.ignore_case,
            first,
            last,
            folders: HashMap::new(),
        })
    }

    /// Later lines count more, and each word for itself.
    pub(super) fn of(&mut self, path: &str) -> Option<Content> {
        let entries = self.entries;
        let folded = if self.fold {
            path.to_ascii_lowercase()
        } else {
            path.to_owned()
        };
        let mut found = Content::default();
        let mut search = |lines: &[Line], start: usize| {
            let fitting = lines
                .iter()
                .rev()
                .filter(|line| line.0.fits(&folded.as_bytes()[start..], false));
            for (_, content) in fitting {
                found.text = found.text.or(content.text);
                found.ends |= content.ends;
            }
        };
        search(&self.first, 0);
        // From the folder of the file up to the top.
        let mut start = path.rfind('/').map_or(0, |cut| cut + 1);
        loop {
            let folder = &path[..start];
            if !self.folders.contains_key(folder) {
                let file = format!("{folder}.gitattributes");
                let data = local(&self.top.join(&file))?;
                // Without the file Git takes the one in its index.
                let tracked = |at| entries.file(at, b".gitattributes").is_some();
                if data.is_none() && entries.home(&file).is_some_and(tracked) {
                    return None;
                }
                let lines = attributes(&data.unwrap_or_default(), self.fold)?;
                self.folders.insert(folder.to_owned(), lines);
            }
            search(&self.folders[folder], start);
            if start == 0 {
                break;
            }
            start = path[..start - 1].rfind('/').map_or(0, |cut| cut + 1);
        }
        search(&self.last, 0);
        Some(found)
    }
}

/// One line of `git diff --stat`: added and removed lines, or the new and the old size.
pub(super) struct Row<'a> {
    path: &'a str,
    text: bool,
    new: usize,
    old: usize,
}

impl<'a> Row<'a> {
    /// `sides` are the old and the new bytes, `said` is what the attributes say about them. With
    /// `same` Git knows without them that they are equal.
    pub(super) fn new(path: &'a str, said: Content, sides: [Option<&[u8]>; 2], same: bool) -> Self {
        let text = text(said, sides);
        let size = |side: Option<&[u8]>| side.map_or(0, <[u8]>::len);
        let (new, old) = match sides {
            // Only the right to run the file is another one.
            _ if same => (0, 0),
            [old, new] if !text => (size(new), size(old)),
            [Some(old), Some(new)] => edits::count(old, new),
            [old, new] => (new.map_or(0, edits::all), old.map_or(0, edits::all)),
        };
        Self {
            path,
            text,
            new,
            old,
        }
    }
}

/// Whether Git takes a file for text. Without a word about it Git looks for a NUL at the start.
pub(super) fn text(said: Content, sides: [Option<&[u8]>; 2]) -> bool {
    said.text().unwrap_or_else(|| {
        let mut sides = sides.into_iter().flatten();
        sides.all(|data| memchr::memchr(0, &data[..data.len().min(8000)]).is_none())
    })
}

/// The mode and the bytes of a file as it is now, when its attributes change nothing in them. For a
/// link its target.
pub(super) fn content(entry: Entry<'_>, said: Content) -> Option<(u32, Vec<u8>)> {
    let path = Path::new(entry.path());
    if entry.mode() == LINK {
        return Some((LINK, fs::read_link(path).ok()?.into_os_string().into_vec()));
    }
    let file = open(path)??;
    let run = file.metadata().ok()?.mode() & 0o100 != 0;
    let data = whole(&file)?;
    let mode = if run { 0o100755 } else { 0o100644 };
    (!said.ends || memchr::memchr(b'\r', &data).is_none()).then_some((mode, data))
}

/// The width for the picture.
pub(super) fn columns(vars: &Variables) -> Option<usize> {
    match vars.get("COLUMNS") {
        Some(text) => (text.to_str()?.parse().ok()).filter(|n| (1..10_000).contains(n)),
        None => Some(80),
    }
}

/// Git's picture of the changes.
pub(super) fn picture(rows: &[Row<'_>], columns: usize) -> String {
    use std::fmt::Write;
    let digits = |n: usize| n.to_string().len();
    if rows.is_empty() {
        return String::new();
    }
    let longest = rows.iter().map(|row| row.path.len()).max().unwrap_or(0);
    let texts = || rows.iter().filter(|row| row.text);
    let most = texts().map(|row| row.new + row.old).max().unwrap_or(0);
    // "Bin OLD -> NEW bytes"
    let sizes = rows
        .iter()
        .filter(|row| !row.text)
        .map(|row| 14 + digits(row.new) + digits(row.old));
    let sizes = sizes.max().unwrap_or(0);
    let number = digits(most).max(if sizes > 0 { 3 } else { 0 });
    let width = columns.max(22 + number);
    let mut graph = if most + 4 > sizes { most } else { sizes - 4 };
    let mut name = longest;
    if name + number + 6 + graph > width {
        // This can also make the graph wider than it has to be.
        let room = (width * 3 / 8) as isize - (number + 6) as isize;
        if graph as isize > room {
            graph = room.max(6) as usize;
        }
        if name > width - number - 6 - graph {
            name = width - number - 6 - graph;
        } else {
            graph = width - number - 6 - name;
        }
    }
    let mut out = String::new();
    for row in rows {
        let mut shown = row.path;
        let mut start = "";
        if row.path.len() > name {
            start = "...";
            shown = &row.path[row.path.len() + 3 - name..];
            shown = shown.find('/').map_or(shown, |cut| &shown[cut..]);
        }
        let room = name - start.len();
        let _ = write!(out, " {start}{shown:room$} | ");
        if !row.text {
            let _ = write!(out, "{:>number$}", "Bin");
            if row.new + row.old > 0 {
                let _ = write!(out, " {} -> {} bytes", row.old, row.new);
            }
            out.push('\n');
            continue;
        }
        let total = row.new + row.old;
        let _ = write!(out, "{total:>number$}{}", if total > 0 { " " } else { "" });
        let (mut plus, mut minus) = (row.new, row.old);
        if graph <= most {
            // Every change has at least one sign, and the longer part takes the rest.
            let scale = |n: usize| {
                if n == 0 {
                    0
                } else {
                    1 + n * (graph - 1) / most
                }
            };
            let mut signs = scale(total);
            if signs < 2 && plus > 0 && minus > 0 {
                signs = 2;
            }
            if plus < minus {
                plus = scale(plus);
                minus = signs - plus;
            } else {
                minus = scale(minus);
                plus = signs - minus;
            }
        }
        let _ = writeln!(out, "{}{}", "+".repeat(plus), "-".repeat(minus));
    }
    let sum = |side: fn(&Row<'_>) -> usize| texts().map(side).sum::<usize>();
    let (added, removed) = (sum(|row| row.new), sum(|row| row.old));
    let many = |n: usize| if n == 1 { "" } else { "s" };
    let _ = write!(out, " {} file{} changed", rows.len(), many(rows.len()));
    if added > 0 || removed == 0 {
        let _ = write!(out, ", {added} insertion{}(+)", many(added));
    }
    if removed > 0 || added == 0 {
        let _ = write!(out, ", {removed} deletion{}(-)", many(removed));
    }
    out.push('\n');
    out
}
