//! Git's index: the tracked files in the order of their paths, grouped by folder.
//! None for every form that needs Git itself.
use super::Id;
use super::status::digest;
use std::cmp::Ordering;
use std::ffi::CStr;
use std::ops::Range;

pub(super) const LINK: u32 = 0o120000;

/// A tracked file and its state when Git last looked at it.
#[derive(Clone, Copy)]
pub(super) struct Entry<'a>(&'a [u8]);

impl<'a> Entry<'a> {
    /// The path as the system takes it. The index has a NUL behind it, checked while reading.
    pub(super) fn name(&self) -> &'a CStr {
        let size = usize::from(u16::from_be_bytes([self.0[60], self.0[61]]));
        CStr::from_bytes_with_nul(&self.0[62..63 + size]).unwrap_or_default()
    }
    pub(super) fn path(&self) -> &'a str {
        self.name().to_str().unwrap_or_default()
    }
    fn word(&self, at: usize) -> u32 {
        u32::from_be_bytes(self.0[at..at + 4].try_into().unwrap())
    }
    /// The second of the last change of the file.
    pub(super) fn written(&self) -> u32 {
        self.word(8)
    }
    pub(super) fn mode(&self) -> u32 {
        self.word(24)
    }
    pub(super) fn size(&self) -> u32 {
        self.word(36)
    }
    /// Seconds of both times, inode, user and group. The usual Git compares no nanoseconds.
    pub(super) fn state(&self) -> [u32; 5] {
        [0, 8, 20, 28, 32].map(|at| self.word(at))
    }
    /// The nanoseconds of both times. Git notes them and does not compare them.
    pub(super) fn fine(&self) -> [u32; 2] {
        [4, 12].map(|at| self.word(at))
    }
    pub(super) fn id(&self) -> Id {
        self.0[40..60].try_into().unwrap()
    }
}

pub(super) struct Folder<'a> {
    /// Without a slash at the end, empty for the top.
    pub(super) path: &'a str,
    pub(super) above: usize,
    files: Range<usize>,
    below: Range<usize>,
}

impl Folder<'_> {
    /// Where the names of its files start in their paths.
    pub(super) fn names(&self) -> usize {
        self.path.len() + usize::from(!self.path.is_empty())
    }
}

pub(super) struct Entries<'a> {
    data: &'a [u8],
    /// Start of each record and length of its path.
    rows: Vec<(u32, u16)>,
    /// A folder comes after the one above it. The first is the top.
    pub(super) folders: Vec<Folder<'a>>,
    /// Rows of the files and numbers of the folders, one range for each folder.
    files: Vec<u32>,
    below: Vec<u32>,
    /// The tree that a commit of this index would have, when Git noted it.
    pub(super) tree: Option<Id>,
}

/// Folders are sorted as if their names ended with a slash.
fn order(a: &str, b: &str) -> Ordering {
    let bytes = |name: &str| [name.as_bytes(), b"/"].concat();
    match a.as_bytes().iter().zip(b.as_bytes()).find(|(a, b)| a != b) {
        Some((a, b)) => a.cmp(b),
        None => bytes(a).cmp(&bytes(b)),
    }
}

/// Printable, and written by Git without quotes, apart from spaces.
pub(super) fn plain(name: &[u8]) -> bool {
    name.iter().fold(true, |ok, &b| {
        ok & matches!(b, b' '..=b'~') & (b != b'"') & (b != b'\\')
    })
}

/// A name that Git accepts in a path.
fn usual(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.eq_ignore_ascii_case(".git")
}

/// The ranges of equal owners, and all items sorted by owner in their old order.
fn grouped(owners: &[u32], groups: usize) -> (Vec<Range<usize>>, Vec<u32>) {
    let mut counts = vec![0usize; groups];
    for &owner in owners {
        counts[owner as usize] += 1;
    }
    let mut end = 0;
    let mut ranges: Vec<_> = counts
        .iter()
        .map(|count| {
            end += count;
            end - count..end - count
        })
        .collect();
    let mut items = vec![0; owners.len()];
    for (item, &owner) in owners.iter().enumerate() {
        let range = &mut ranges[owner as usize];
        items[range.end] = item as u32;
        range.end += 1;
    }
    (ranges, items)
}

impl<'a> Entries<'a> {
    /// Version 2 without conflicts and marked files.
    pub(super) fn read(data: &'a [u8]) -> Option<Self> {
        let word = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let body = data.len().checked_sub(20)?;
        // Git does not compare the checksum and shows what a damaged index says.
        if !data.starts_with(b"DIRC\0\0\0\x02") || digest(&data[..body])? != data[body..] {
            return None;
        }
        let count = word(8)? as usize;
        if count > body / 64 {
            return None;
        }
        let mut rows = Vec::with_capacity(count);
        let mut owners = Vec::with_capacity(count);
        let mut folders = vec![("", 0)];
        let (mut at, mut last, mut owner) = (12, "", 0);
        for _ in 0..count {
            let size = usize::from(u16::from_be_bytes(
                data.get(at + 60..at + 62)?.try_into().ok()?,
            ));
            // Only plain names have no flag here, and the length of a long one is not known.
            if size >= 4095 || !matches!(word(at + 24)?, 0o100644 | 0o100755 | LINK) {
                return None;
            }
            let end = at + (63 + size).next_multiple_of(8);
            if end > body {
                return None;
            }
            let path = &data[at + 62..at + 62 + size];
            if !plain(path) || data[at + 62 + size..end].iter().any(|&b| b != 0) {
                return None;
            }
            let path = std::str::from_utf8(path).ok()?;
            if path <= last {
                return None;
            }
            last = path;
            let cut = memchr::memrchr(b'/', path.as_bytes());
            let (folder, name) = cut.map_or(("", path), |cut| (&path[..cut], &path[cut + 1..]));
            if !usual(name) {
                return None;
            }
            if folders[owner].0 != folder {
                // Back to the folder that both have in common, then down again.
                let holds = |top: &str| {
                    top.is_empty()
                        || folder
                            .strip_prefix(top)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                };
                while !holds(folders[owner].0) {
                    owner = folders[owner].1;
                }
                while folders[owner].0.len() < folder.len() {
                    let top = folders[owner].0.len();
                    let start = top + usize::from(top > 0);
                    let end = folder[start..]
                        .find('/')
                        .map_or(folder.len(), |cut| start + cut);
                    if !usual(&folder[start..end]) {
                        return None;
                    }
                    folders.push((&folder[..end], owner));
                    owner = folders.len() - 1;
                }
            }
            rows.push((at as u32, size as u16));
            owners.push(owner as u32);
            at = end;
        }
        let mut tree = None;
        while at < body {
            let size = word(at + 4)? as usize;
            let part = data[..body].get(at + 8..(at + 8).checked_add(size)?)?;
            match &data[at..at + 4] {
                b"TREE" => {
                    let text = format!("\0{count} ");
                    tree = part.strip_prefix(text.as_bytes()).and_then(|rest| {
                        let line = memchr::memchr(b'\n', rest)?;
                        rest.get(line + 1..line + 21)?.try_into().ok()
                    });
                }
                // Conflicts that are resolved, and places for reading with several threads.
                b"REUC" | b"EOIE" | b"IEOT" => {}
                _ => return None,
            }
            at += 8 + size;
        }
        let above: Vec<_> = folders[1..].iter().map(|folder| folder.1 as u32).collect();
        let (below_ranges, mut below) = grouped(&above, folders.len());
        // The top is above nothing, so the numbers start with the second folder.
        below.iter_mut().for_each(|folder| *folder += 1);
        let (file_ranges, files) = grouped(&owners, folders.len());
        let folders = folders
            .into_iter()
            .zip(file_ranges.into_iter().zip(below_ranges))
            .map(|((path, above), (files, below))| Folder {
                path,
                above,
                files,
                below,
            })
            .collect();
        Some(Self {
            data,
            rows,
            folders,
            files,
            below,
            tree,
        })
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn entry(&self, row: usize) -> Entry<'a> {
        Entry(&self.data[self.rows[row].0 as usize..])
    }

    /// The rows of the files directly in a folder.
    pub(super) fn files(&self, folder: usize) -> &[u32] {
        &self.files[self.folders[folder].files.clone()]
    }

    /// The folders directly in a folder.
    pub(super) fn below(&self, folder: usize) -> &[u32] {
        &self.below[self.folders[folder].below.clone()]
    }

    /// The folder of a tracked file.
    pub(super) fn home(&self, path: &str) -> Option<usize> {
        let mut folder = 0;
        for (cut, _) in path.match_indices('/') {
            let at = self.folder(folder, &path.as_bytes()[self.folders[folder].names()..cut])?;
            folder = self.below(folder)[at] as usize;
        }
        Some(folder)
    }

    /// The place of a name in `files`.
    pub(super) fn file(&self, folder: usize, name: &[u8]) -> Option<usize> {
        let start = 62 + self.folders[folder].names();
        self.files(folder)
            .binary_search_by(|&row| {
                let (at, size) = self.rows[row as usize];
                self.data[at as usize + start..at as usize + 62 + usize::from(size)].cmp(name)
            })
            .ok()
    }

    /// The place of a name in `below`.
    pub(super) fn folder(&self, folder: usize, name: &[u8]) -> Option<usize> {
        let name = std::str::from_utf8(name).ok()?;
        let start = self.folders[folder].names();
        self.below(folder)
            .binary_search_by(|&below| order(&self.folders[below as usize].path[start..], name))
            .ok()
    }
}
