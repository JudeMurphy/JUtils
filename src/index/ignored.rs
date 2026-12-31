//! The files that `.gitignore` rules leave over, without starting Git.
//! None means that only Git can tell: a rare rule, another repository or an unreadable folder.
use crate::crowd::{Files, List, Turns};
use std::{
    ffi::CString,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Debug)]
enum Form {
    Exact(String),
    /// `*.log` and other rules with one star at the start.
    Suffix(String),
    /// Byte length of the literal prefix lets most entries skip fnmatch.
    Glob(CString, usize),
}
#[derive(Debug)]
struct Rule {
    form: Form,
    /// False for a rule that starts with `!`.
    skip: bool,
    folder: bool,
    /// Compare the name, not the path below the rule file.
    name: bool,
}

fn rule(line: &str) -> Option<Rule> {
    let (skip, line) = match line.strip_prefix('!') {
        Some(rest) => (false, rest),
        None => (true, line),
    };
    let folder = line.ends_with('/');
    let line = line.strip_suffix('/').unwrap_or(line);
    let line = line
        .strip_prefix("**/")
        .filter(|rest| !rest.contains('/'))
        .unwrap_or(line);
    let name = !line.contains('/');
    let line = line.strip_prefix('/').unwrap_or(line);
    if line.is_empty() || line.contains("**") || line.ends_with('/') || line.contains("//") {
        return None;
    }
    let wild = |text: &str| text.contains(['*', '?', '[']);
    let form = if !wild(line) {
        Form::Exact(line.to_owned())
    } else if let Some(end) = line.strip_prefix('*').filter(|end| name && !wild(end)) {
        Form::Suffix(end.to_owned())
    } else {
        let mut rest = line;
        while let Some((_, class)) = rest.split_once('[') {
            // Git and fnmatch differ on negated, open and nested classes.
            let (members, after) = class.split_once(']')?;
            if members.is_empty() || members.contains(['!', '^', '/', '[']) {
                return None;
            }
            rest = after;
        }
        Form::Glob(CString::new(line).ok()?, line.find(['*', '?', '['])?)
    };
    Some(Rule {
        form,
        skip,
        folder,
        name,
    })
}

/// The rules of one folder. None if they need Git, an empty list without a rule file.
fn rules(folder: &Path) -> Option<Vec<Rule>> {
    let path = folder.join(".gitignore");
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return Some(Vec::new());
    };
    if !meta.is_file() || meta.len() > 1 << 20 {
        return None;
    }
    use std::io::Read;
    let mut text = String::new();
    super::open(&path, false)
        .ok()?
        .take((1 << 20) + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > 1 << 20 {
        return None;
    }
    if text.contains(['\\', '\0', '\u{feff}']) {
        return None;
    }
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.trim_end_matches(' '))
        .filter(|line| !line.is_empty())
        .map(rule)
        .collect()
}

/// The rules of a folder and of those above it.
#[derive(Clone, Default)]
struct Rules(Option<Arc<(Vec<Rule>, Rules)>>, usize);

impl Rules {
    /// The rules in `folder` compare paths from the length `start` on.
    fn below(self, folder: &Path, start: usize) -> Option<Self> {
        let rules = rules(folder)?;
        Some(if rules.is_empty() {
            self
        } else {
            Self(Some(Arc::new((rules, self))), start)
        })
    }

    fn ignored(&self, path: &str, name: &str, folder: bool) -> Option<bool> {
        let mut level = self;
        while let Self(Some(next), start) = level {
            let (rules, above) = &**next;
            for rule in rules.iter().rev().filter(|rule| folder || !rule.folder) {
                let text = if rule.name { name } else { &path[*start..] };
                let fits = match &rule.form {
                    Form::Exact(rule) => rule == text,
                    Form::Suffix(end) => text.ends_with(end),
                    Form::Glob(glob, prefix) => {
                        if !text.as_bytes().starts_with(&glob.as_bytes()[..*prefix]) {
                            continue;
                        }
                        let text = CString::new(text).ok()?;
                        // SAFETY: both strings end with NUL and stay alive for the call.
                        unsafe {
                            libc::fnmatch(glob.as_ptr(), text.as_ptr(), libc::FNM_PATHNAME) == 0
                        }
                    }
                };
                if fits {
                    return Some(rule.skip);
                }
            }
            level = above;
        }
        Some(false)
    }
}

struct Walk<'a> {
    base: &'a Path,
    proof: &'a super::Proof,
    names: &'a [&'a str],
    /// Folders that only their name leaves out, not a rule of the project.
    cut: Mutex<Vec<String>>,
}

impl Walk<'_> {
    /// `path` is empty for the base and ends with a slash otherwise.
    fn folder(&self, (path, mut rules): (String, Rules)) -> Option<List<(String, Rules), String>> {
        let folder = self.base.join(&path);
        self.proof.note(folder.clone());
        let mut entries = Vec::new();
        let mut own = false;
        for entry in fs::read_dir(&folder).ok()? {
            let entry = entry.ok()?;
            // Git judges a name that is no text by its bytes.
            let mut name = entry.file_name().into_string().ok()?;
            if name == ".git" {
                if path.is_empty() {
                    continue;
                }
                return None;
            }
            own |= name.eq_ignore_ascii_case(".gitignore");
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                name.push('/');
            } else if !kind.is_file() && !kind.is_symlink() {
                continue;
            }
            entries.push(name);
        }
        if own {
            self.proof.note(folder.join(".gitignore"));
            rules = rules.below(&folder, path.len())?;
        }
        // With the slash the names sort as the whole paths do.
        entries.sort_unstable();
        let mut list = List::default();
        for entry in entries {
            let name = entry.trim_end_matches('/');
            if crate::files::privacy::component(name.as_bytes()) {
                continue;
            }
            let inner = name.len() < entry.len();
            let whole = [&path, &*entry].concat();
            let place = &whole[..path.len() + name.len()];
            let ignored = rules.ignored(place, name, inner);
            if inner && self.names.contains(&name) {
                if ignored == Some(false) {
                    self.cut.lock().unwrap().push(place.to_owned());
                }
            } else if !ignored? {
                if inner {
                    list.folders
                        .push((list.files.len(), (whole, rules.clone())));
                } else {
                    list.files.push(whole);
                }
            }
        }
        Some(list)
    }
}

/// Files and links below `root`, a path below `base`, that no rule and none of the
/// folder `names` leaves out, and the folders that only `names` leaves out.
/// Git's own settings do not count.
pub(super) fn files(
    base: &str,
    root: &str,
    names: &[&str],
    turns: &Turns,
    proof: &super::Proof,
) -> Option<(Vec<String>, Vec<String>)> {
    if super::private(root) {
        return None;
    }
    let walk = Walk {
        base: Path::new(base),
        proof,
        names,
        cut: Mutex::default(),
    };
    let mut path = String::new();
    let mut rules = Rules::default();
    if root != "." {
        for part in root.split('/') {
            let folder = walk.base.join(&path);
            proof.note(folder.join(".gitignore"));
            rules = rules.below(&folder, path.len())?;
            path.push_str(part);
            // Git also reads the rules of a folder that holds the root.
            if names.contains(&part)
                || rules.ignored(&path, part, true)?
                || fs::symlink_metadata(walk.base.join(&path).join(".git")).is_ok()
            {
                return None;
            }
            path.push('/');
        }
    }
    let mut found = Files::new();
    found.walk((path, rules), turns, usize::MAX, |folder| {
        walk.folder(folder)
    })?;
    let mut cut = walk.cut.into_inner().unwrap();
    cut.sort_unstable();
    Some((found.all, cut))
}
