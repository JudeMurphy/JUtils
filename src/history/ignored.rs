//! Which untracked paths `git status` names. All paths start at the current folder.
use super::entries::{Entries, plain};
use super::patterns::Rules;
use super::state::{Kind, list};
use super::status::local;
use super::*;
use std::collections::HashMap;
use std::ffi::CString;

/// The ignore files of the folders, of the repository and of the user.
pub(super) struct Ignored<'a> {
    entries: &'a Entries<'a>,
    fold: bool,
    /// The one of the repository and the one of the user. Those of the folders count more.
    everywhere: [Rules; 2],
    folders: HashMap<usize, Rules>,
    /// Whether everything new below a folder is ignored, although it holds tracked files.
    out: HashMap<usize, bool>,
}

impl<'a> Ignored<'a> {
    pub(super) fn new(entries: &'a Entries<'a>, fold: bool, everywhere: [Rules; 2]) -> Self {
        Self {
            entries,
            fold,
            everywhere,
            folders: HashMap::new(),
            out: HashMap::new(),
        }
    }

    /// `own` are the rules of untracked folders on the way, each with the length of its path. The
    /// tracked folder above them and those above that one are loaded.
    fn judge(
        &self,
        own: &[(usize, Rules)],
        mut folder: usize,
        path: &str,
        is_folder: bool,
    ) -> bool {
        let path = if self.fold {
            path.to_ascii_lowercase()
        } else {
            path.to_owned()
        };
        let judge = |rules: &Rules, start: usize| rules.judge(&path.as_bytes()[start..], is_folder);
        let mut found = own
            .iter()
            .rev()
            .find_map(|(start, rules)| judge(rules, *start));
        while found.is_none() {
            let place = &self.entries.folders[folder];
            found = self
                .folders
                .get(&folder)
                .and_then(|rules| judge(rules, place.names()));
            if folder == 0 {
                break;
            }
            folder = place.above;
        }
        let everywhere = || self.everywhere.iter().find_map(|rules| judge(rules, 0));
        found.or_else(everywhere).unwrap_or(false)
    }

    /// Loads the rules on the way to a folder. True when nothing new below it counts.
    fn left_out(&mut self, folder: usize) -> Option<bool> {
        if let Some(&out) = self.out.get(&folder) {
            return Some(out);
        }
        let entries = self.entries;
        let place = &entries.folders[folder];
        let out = folder != 0
            && (self.left_out(place.above)? || self.judge(&[], place.above, place.path, true));
        if !out && let Some(data) = local(&Path::new(place.path).join(".gitignore"))? {
            self.folders.insert(folder, Rules::read(&data, self.fold)?);
        }
        self.out.insert(folder, out);
        Some(out)
    }

    /// Whether an untracked folder holds a file that is not ignored, or a repository.
    /// None for a private one, which is not opened here.
    fn holds(
        &self,
        own: &mut Vec<(usize, Rules)>,
        folder: usize,
        path: &str,
        room: &mut Vec<u64>,
    ) -> Option<bool> {
        // The system has a limit for paths, and this one keeps the way down short too.
        if path.len() > 900 || crate::files::privacy::private(path) {
            return None;
        }
        let (mut found, mut repository) = (Vec::new(), false);
        list(&CString::new(path).ok()?, room, |name, now| {
            if name.eq_ignore_ascii_case(b".git") {
                repository = true;
            } else if !plain(name) {
                return None;
            } else if now.kind != Kind::Other {
                let name = std::str::from_utf8(name).ok()?.to_owned();
                found.push((now.kind == Kind::Folder, name));
            }
            Some(())
        })??;
        if repository {
            return nested(Path::new(path));
        }
        let known = own.len();
        if let Some(data) = local(&Path::new(path).join(".gitignore"))? {
            own.push((path.len() + 1, Rules::read(&data, self.fold)?));
        }
        // Files first, they need no further look.
        found.sort_unstable();
        let mut holds = false;
        for (is_folder, name) in found {
            let path = format!("{path}/{name}");
            if !self.judge(own, folder, &path, is_folder) {
                holds = !is_folder || self.holds(own, folder, &path, room)?;
            }
            if holds {
                break;
            }
        }
        own.truncate(known);
        Some(holds)
    }

    /// The untracked paths out of the names that are not in the index, folders with a slash at the
    /// end. Each comes with its folder and says whether it is one.
    pub(super) fn untracked(&mut self, others: Vec<(usize, String, bool)>) -> Option<Vec<String>> {
        let (mut paths, mut room) = (Vec::new(), Vec::new());
        for (folder, name, is_folder) in others {
            if self.left_out(folder)? {
                continue;
            }
            let mut path = join(self.entries.folders[folder].path, &name);
            if self.judge(&[], folder, &path, is_folder) {
                continue;
            }
            if is_folder {
                if !self.holds(&mut Vec::new(), folder, &path, &mut room)? {
                    continue;
                }
                path.push('/');
            }
            paths.push(path);
        }
        paths.sort_unstable();
        Some(paths)
    }
}

pub(super) fn join(folder: &str, name: &str) -> String {
    match folder {
        "" => name.to_owned(),
        _ => format!("{folder}/{name}"),
    }
}

/// True for a folder with a repository of its own, which Git names without looking inside.
/// None when that is not clear.
fn nested(folder: &Path) -> Option<bool> {
    let git = folder.join(".git");
    let own = if fs::symlink_metadata(&git).ok()?.is_dir() {
        git
    } else {
        let line = small(&git)??;
        folder.join(OsStr::from_bytes(
            line.strip_prefix(b"gitdir: ")?.trim_ascii_end(),
        ))
    };
    let head = small(&own.join("HEAD"))??;
    let head = head.trim_ascii_end();
    let common = match small(&own.join("commondir"))? {
        None => own,
        Some(line) => own.join(OsStr::from_bytes(line.trim_ascii_end())),
    };
    let clear = head.starts_with(b"ref: refs/") || hex(head).is_some();
    (clear && common.join("objects").is_dir() && common.join("refs").is_dir()).then_some(true)
}
