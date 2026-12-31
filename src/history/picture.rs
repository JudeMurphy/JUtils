//! `git diff --stat`: the changed files with their numbers of lines, as Git draws them.
use super::entries::{Entries, Entry, LINK};
use super::ignored::join;
use super::patterns::Pattern;
use super::status::{Change, local, shared};
use super::*;
use std::collections::HashMap;
use std::os::unix::ffi::OsStringExt;

/// The files with attributes, read when a change needs them.
pub(super) struct Attributes<'a> {
    entries: &'a Entries<'a>,
    fold: bool,
    /// Those of the repository, then those of the user and of the machine.
    first: Vec<Line>,
    last: Vec<Line>,
    folders: HashMap<usize, Vec<Line>>,
}

/// What a line says about the content of its files.
#[derive(Clone, Copy, Default)]
pub(super) struct Content {
    /// Git takes it for text (true) or not. The inner None: it looks at the bytes.
    text: Option<Option<bool>>,
    /// Git can change the ends of lines, but only those with a carriage return.
    ends: bool,
}

impl Content {
    /// What the attributes say. None when the bytes decide.
    pub(super) fn text(self) -> Option<bool> {
        self.text.flatten()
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
            fold: repo.ignore_case,
            first,
            last,
            folders: HashMap::new(),
        })
    }

    /// Later lines count more, and each word for itself.
    pub(super) fn of(&mut self, path: &str) -> Option<Content> {
        let entries = self.entries;
        let folder = entries.home(path)?;
        let path = if self.fold {
            path.to_ascii_lowercase()
        } else {
            path.to_owned()
        };
        let mut found = Content::default();
        let mut search = |lines: &[Line], start: usize| {
            let fitting = lines
                .iter()
                .rev()
                .filter(|line| line.0.fits(&path.as_bytes()[start..], false));
            for (_, content) in fitting {
                found.text = found.text.or(content.text);
                found.ends |= content.ends;
            }
        };
        search(&self.first, 0);
        let mut next = Some(folder);
        while let Some(folder) = next {
            let place = &entries.folders[folder];
            if !self.folders.contains_key(&folder) {
                let data = local(Path::new(&join(place.path, ".gitattributes")))?;
                // Without the file Git takes the one in its index.
                if data.is_none() && entries.file(folder, b".gitattributes").is_some() {
                    return None;
                }
                let lines = attributes(&data.unwrap_or_default(), self.fold)?;
                self.folders.insert(folder, lines);
            }
            search(&self.folders[&folder], place.names());
            next = (folder != 0).then_some(place.above);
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

/// The bytes of a changed file, when its attributes change nothing in them. For a link its target.
pub(super) fn content(entry: Entry<'_>, content: Content) -> Option<Vec<u8>> {
    let path = Path::new(entry.path());
    if entry.mode() == LINK {
        return Some(fs::read_link(path).ok()?.into_os_string().into_vec());
    }
    let data = local(path)??;
    (!content.ends || memchr::memchr(b'\r', &data).is_none()).then_some(data)
}

/// The inner None is a file with the bytes that the index names.
fn row<'a>(objects: &Objects, &(entry, change, attributes): &Work<'a>) -> Option<Option<Row<'a>>> {
    let new = match change {
        Change::Deleted => None,
        _ => Some(content(entry, attributes)?),
    };
    let (kind, old) = objects.read(&entry.id())?;
    if kind != BLOB {
        return None;
    }
    let same = new.as_ref() == Some(&old);
    match change {
        Change::Recent if same => return Some(None),
        // Git writes its index for a file that was only touched.
        Change::Touched if same => return None,
        // Its line ends were converted, so the size alone is another one. Git knows its mode.
        Change::Modified if same && old.len() != entry.size() as usize => return None,
        _ => {}
    }
    let path = entry.path();
    // Like Git, look for a NUL at the start.
    let binary = |data: &[u8]| memchr::memchr(0, &data[..data.len().min(8000)]).is_some();
    let data = new.as_deref().unwrap_or_default();
    let text = attributes
        .text()
        .unwrap_or_else(|| !binary(&old) && !binary(data));
    let (new, old) = match (text, new.is_some()) {
        (false, _) => (data.len(), old.len()),
        // Only the right to run the file is another one.
        _ if same => (0, 0),
        (true, false) => (0, edits::all(&old)),
        (true, true) => edits::count(&old, data),
    };
    Some(Some(Row {
        path,
        text,
        new,
        old,
    }))
}

pub(super) type Work<'a> = (Entry<'a>, Change, Content);

/// Every change with its content, on several threads when there are many.
pub(super) fn rows<'a>(
    objects: &Objects,
    work: &[Work<'a>],
    threads: usize,
) -> Option<Vec<Row<'a>>> {
    let each = |at: std::ops::Range<usize>, rows: &mut Vec<Row<'a>>| {
        rows.extend(row(objects, &work[at.start])?);
        Some(())
    };
    let rows = shared(work.len(), 1, threads.min(work.len()), || Some(()), each)?;
    let mut rows: Vec<_> = rows.into_iter().flatten().collect();
    rows.sort_unstable_by_key(|row| row.path);
    Some(rows)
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
