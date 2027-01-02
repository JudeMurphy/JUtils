//! `git status --porcelain` and `git status --short` without starting Git.
//! One look at every tracked file and folder compares them with Git's index. Only folders that hold
//! more names than the index knows are listed. None leaves the whole call to the selected Git
//! before any output, also when Git would write its index or a private file has to be opened.
use super::difference::{Compare, List, moved};
use super::entries::{Entries, Entry, LINK, plain};
use super::ignored::Ignored;
use super::patterns::Rules;
use super::picture::{Attributes, Content, content};
use super::places::Places;
use super::state::{Kind, State, linked, list, state};
use super::*;
use crate::files::privacy::private;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::ops::Range;
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

// Filter definitions are inert here: a file with such an attribute goes to Git.
// Filesystem monitors are off, so no index hook can run.
pub(super) fn setting(key: &str, value: &str) -> bool {
    match key {
        "core.repositoryformatversion" => value == "0",
        "core.filemode"
        | "core.logallrefupdates"
        | "core.ignorecase"
        | "core.precomposeunicode" => value == "true",
        "core.bare" | "core.fsmonitor" | "maintenance.auto" => value == "false",
        "gc.auto" => value == "0",
        "filter.required" => matches!(value, "true" | "false"),
        "filter.clean" => value == "git-lfs clean -- %f",
        "filter.smudge" => value == "git-lfs smudge -- %f",
        "filter.process" => value == "git-lfs filter-process",
        "branch.remote"
        | "branch.merge"
        | "branch.vscode-merge-base"
        | "remote.fetch"
        | "remote.url"
        | "core.hookspath"
        | "user.name"
        | "user.email"
        | "credential.helper"
        | "init.defaultbranch" => !value.contains(['\\', '"']),
        _ => false,
    }
}

/// The blob of an empty file.
const EMPTY: Id = [
    0xe6, 0x9d, 0xe2, 0x9b, 0xb2, 0xd1, 0xd6, 0x43, 0x4b, 0x8b, 0x29, 0xae, 0x77, 0x5a, 0xd8, 0xc2,
    0xe4, 0x8c, 0x53, 0x91,
];

pub(super) fn digest(data: &[u8]) -> Option<Id> {
    unsafe extern "C" {
        fn CC_SHA1(data: *const u8, length: u32, digest: *mut u8) -> *mut u8;
    }
    let mut id = [0; 20];
    // SAFETY: the input and the 20 bytes for the result live through the call.
    let done = unsafe { CC_SHA1(data.as_ptr(), data.len().try_into().ok()?, id.as_mut_ptr()) };
    (!done.is_null()).then_some(id)
}

/// The name that Git gives to a file with these bytes.
pub(super) fn blob(data: &[u8]) -> Option<Id> {
    digest(&[format!("blob {}\0", data.len()).as_bytes(), data].concat())
}

/// A regular file without a link in its path. The inner None is a missing one.
pub(super) fn open(path: &Path) -> Option<Option<File>> {
    let flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY;
    match File::options().read(true).custom_flags(flags).open(path) {
        Ok(file) => file.metadata().ok()?.is_file().then_some(Some(file)),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

pub(super) fn whole(file: &File) -> Option<Vec<u8>> {
    let meta = file.metadata().ok()?;
    if meta.len() >= LARGEST as u64 {
        return None;
    }
    let mut data = vec![0; meta.len() as usize];
    file.read_exact_at(&mut data, 0).ok()?;
    crate::diff::unchanged(file, &meta).then_some(data)
}

pub(super) fn local(path: &Path) -> Option<Option<Vec<u8>>> {
    match open(path)? {
        Some(file) => whole(&file).map(Some),
        None => Some(None),
    }
}

/// The device and number of the file that takes the answer, when it is one.
pub(super) fn output() -> Option<Option<(u64, u64)>> {
    let file = File::from(std::io::stdout().as_fd().try_clone_to_owned().ok()?);
    let file = file.metadata().ok()?;
    Some(file.is_file().then(|| (file.dev(), file.ino())))
}

/// Splits the numbers below `total` between this thread, which runs `first` before, and others.
/// Each thread collects its own part of the result.
pub(super) fn shared<T: Default + Send>(
    total: usize,
    step: usize,
    threads: usize,
    first: impl FnOnce() -> Option<()>,
    each: impl Fn(Range<usize>, &mut T) -> Option<()> + Sync,
) -> Option<Vec<T>> {
    let next = AtomicUsize::new(0);
    let folder = FOLDER.get();
    let run = || {
        let mut found = T::default();
        loop {
            let start = next.fetch_add(step, Ordering::Relaxed);
            if start >= total {
                return Some(found);
            }
            if each(start..total.min(start + step), &mut found).is_none() {
                next.store(total, Ordering::Relaxed);
                return None;
            }
        }
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads)
            .map_while(|_| {
                let help = move || {
                    // SAFETY: the descriptor stays open, this thread ends before the call does.
                    let there = folder < 0 || unsafe { pthread_fchdir_np(folder) } == 0;
                    if there { run() } else { None }
                };
                std::thread::Builder::new().spawn_scoped(scope, help).ok()
            })
            .collect();
        let done = first();
        if done.is_none() {
            next.store(total, Ordering::Relaxed);
        }
        let mut all = vec![run()];
        all.extend(others.into_iter().map(|other| other.join().ok().flatten()));
        done?;
        all.into_iter().collect()
    })
}

unsafe extern "C" {
    /// Gives this thread a folder of its own, and with -1 the one of the process again.
    fn pthread_fchdir_np(folder: RawFd) -> libc::c_int;
}

thread_local! {
    /// The folder that only this thread has, for those that help it.
    static FOLDER: Cell<RawFd> = const { Cell::new(-1) };
}

/// Paths below the current folder are short to look up, so the work is done from the top of the
/// files. In the end everybody is back in the old folder.
pub(super) enum Inside {
    /// The process goes there. This is its folder.
    All(File),
    /// Only this thread goes there. This is the top.
    Alone { _top: File },
}

impl Inside {
    pub(super) fn new(call: &Call) -> Option<Self> {
        // Only a place to go to, which costs less than a folder to read.
        let open = |path: &Path| {
            let mut options = File::options();
            let options = options.read(true).custom_flags(libc::O_SEARCH);
            options.open(path).ok()
        };
        let top = &call.repo.tree;
        if call.shell {
            let top = open(top)?;
            // SAFETY: the descriptor is open.
            if unsafe { pthread_fchdir_np(top.as_raw_fd()) } != 0 {
                return None;
            }
            FOLDER.set(top.as_raw_fd());
            return Some(Self::Alone { _top: top });
        }
        let back = open(Path::new("."))?;
        std::env::set_current_dir(top).ok()?;
        Some(Self::All(back))
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        let done = match self {
            // SAFETY: the descriptor is open.
            Self::All(back) => unsafe { libc::fchdir(back.as_raw_fd()) },
            Self::Alone { .. } => {
                FOLDER.set(-1);
                // SAFETY: this only takes the thread back to the folder of the process.
                unsafe { pthread_fchdir_np(-1) }
            }
        };
        if done != 0 {
            // Git would start in the wrong folder.
            eprintln!(
                "fatal: cannot return to the current folder: {}",
                std::io::Error::last_os_error()
            );
            std::process::exit(128);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Change {
    Modified,
    Deleted,
    /// Only the content can tell. Git writes its index when it is the same.
    Touched,
    /// As old as the index, so the content counts. Here only `status` writes the index.
    Recent,
}

/// What a thread finds.
#[derive(Default)]
struct Found {
    changes: Vec<(usize, Change)>,
    /// Names that are not in the index: the folder, the name and whether it is a folder itself.
    others: Vec<(usize, String, bool)>,
    room: Vec<u64>,
}

/// A look at the tracked files and their folders.
pub(super) struct Tree<'a> {
    entries: &'a Entries<'a>,
    /// The second in which the index was written.
    stamp: u32,
    /// Names that are not in the index count too.
    others: bool,
    /// The nanoseconds of the times count too.
    fine: bool,
    /// From this number of files on, a list of the whole folder is faster than a look at each.
    many: usize,
    pub(super) threads: usize,
    /// How many tracked names each folder holds, and how many names there are.
    tracked: Vec<AtomicU64>,
    all: Vec<AtomicU64>,
}

impl<'a> Tree<'a> {
    pub(super) fn new(
        entries: &'a Entries<'a>,
        index: &File,
        others: bool,
        fine: bool,
    ) -> Option<Self> {
        let count = || entries.folders.iter().map(|_| AtomicU64::new(0)).collect();
        // SAFETY: the descriptor is open. The lock ends with it, and Git does not use this kind.
        let alone = unsafe { libc::flock(index.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        Some(Self {
            entries,
            stamp: index.metadata().ok()?.mtime() as u32,
            others,
            fine,
            // Only one process at a time opens a folder, so in a crowd that has to be worth more.
            many: if alone { 32 } else { 200 },
            // More threads help one call, but several calls for the same files only wait for each
            // other.
            threads: if alone {
                6.min(1 + (entries.len() + entries.folders.len()) / 128)
            } else {
                1
            },
            tracked: count(),
            all: count(),
        })
    }

    /// The folders of the wanted files and all above them.
    pub(super) fn folders(&self, wanted: impl Fn(usize) -> bool) -> Vec<usize> {
        let folders = &self.entries.folders;
        let mut chosen = vec![false; folders.len()];
        // Without any tracked file there can still be new names at the top.
        chosen[0] = self.others;
        for folder in (0..folders.len()).rev() {
            let mut files = self.entries.files(folder).iter();
            chosen[folder] |= files.any(|&row| wanted(row as usize));
            chosen[folders[folder].above] |= chosen[folder];
        }
        (0..folders.len())
            .filter(|&folder| chosen[folder])
            .collect()
    }

    /// Looks at these folders while this thread runs `first`.
    fn run(
        &self,
        mut folders: Vec<usize>,
        first: impl FnOnce() -> Option<()>,
    ) -> Option<Vec<Found>> {
        // The largest folders first, so that no thread is left with one at the end.
        folders.sort_by_key(|&folder| std::cmp::Reverse(self.entries.files(folder).len()));
        let look = |at: Range<usize>, found: &mut _| {
            folders[at]
                .iter()
                .try_for_each(|&folder| self.look(folder, found))
        };
        shared(folders.len(), 2, self.threads, first, look)
    }

    /// The files in these folders that are not as the index has them, in its order.
    pub(super) fn changes(
        &self,
        folders: Vec<usize>,
        first: impl FnOnce() -> Option<()>,
    ) -> Option<Vec<(usize, Change)>> {
        let found = self.run(folders, first)?;
        let mut changes: Vec<_> = found.into_iter().flat_map(|part| part.changes).collect();
        changes.sort_unstable_by_key(|change| change.0);
        Some(changes)
    }

    /// Git's own comparison of a file with its entry. The inner None is an unchanged file.
    fn compare(&self, entry: Entry<'_>, now: &State) -> Option<Option<Change>> {
        let link = entry.mode() == LINK;
        let size = u32::try_from(now.size).ok()?;
        if now.kind != if link { Kind::Link } else { Kind::File } {
            return None;
        }
        let mode = !link && (entry.mode() ^ now.mode) & 0o100 != 0;
        if mode || entry.size() != 0 && entry.size() != size {
            return Some(Some(Change::Modified));
        }
        // Git writes a size of zero when it could not be sure of a file.
        let known = size == entry.size() && (size != 0 || entry.id() == EMPTY);
        // Some file systems have none.
        let fine = !self.fine || now.fine[0] != 0 && entry.fine() == now.fine;
        Some(if !known || !fine || entry.state() != now.rest {
            Some(Change::Touched)
        } else {
            (entry.written() >= self.stamp).then_some(Change::Recent)
        })
    }

    /// Notes a change, after a second look with the call that Git uses.
    fn note(&self, row: usize, now: &State, found: &mut Found) -> Option<()> {
        let entry = self.entries.entry(row);
        let mut change = Some(Change::Touched);
        if now.kind != Kind::Link {
            change = self.compare(entry, now)?;
        }
        if change.is_some_and(|change| change != Change::Recent) {
            change = self.compare(entry, &linked(entry.name())??)?;
        }
        found.changes.extend(change.map(|change| (row, change)));
        Some(())
    }

    /// Compares the files of a folder and counts its names.
    fn look(&self, folder: usize, found: &mut Found) -> Option<()> {
        let place = &self.entries.folders[folder];
        let files = self.entries.files(folder);
        let count =
            |folder: usize, more: u64| self.tracked[folder].fetch_add(more, Ordering::Relaxed);
        let path = if folder == 0 { "." } else { place.path };
        if let Some(now) = state(&CString::new(path).ok()?)? {
            if now.kind != Kind::Folder {
                return None;
            }
            if folder == 0 || now.exact {
                // The top holds the repository itself.
                count(place.above, 1);
            }
            self.all[folder].store(now.size, Ordering::Relaxed);
        }
        if files.len() >= self.many {
            return self.list(folder, true, found);
        }
        for &row in files {
            match state(self.entries.entry(row as usize).name())? {
                None => found.changes.push((row as usize, Change::Deleted)),
                Some(now) => {
                    count(folder, now.exact.into());
                    self.note(row as usize, &now, found)?;
                }
            }
        }
        Some(())
    }

    /// After a look at all folders: whether this one holds other names than the index.
    fn open(&self, folder: usize) -> bool {
        let count = |all: &[AtomicU64]| all[folder].load(Ordering::Relaxed);
        self.entries.files(folder).len() < self.many && count(&self.tracked) != count(&self.all)
    }

    /// Finds the names in a folder that are not in the index, and can compare its files too.
    fn list(&self, folder: usize, compare: bool, found: &mut Found) -> Option<()> {
        let entries = self.entries;
        let (files, below) = (entries.files(folder), entries.below(folder));
        let path = entries.folders[folder].path;
        if private(path) {
            return None;
        }
        let path = CString::new(if folder == 0 { "." } else { path }).ok()?;
        let mut seen = vec![false; files.len() + below.len()];
        let mut room = std::mem::take(&mut found.room);
        list(&path, &mut room, |name, now| {
            let known = match now.kind {
                Kind::Folder => entries.folder(folder, name).map(|at| files.len() + at),
                _ => entries.file(folder, name),
            };
            if let Some(at) = known {
                seen[at] = true;
                if compare && let Some(&row) = files.get(at) {
                    self.note(row as usize, &now, found)?;
                }
            } else if self.others && !name.eq_ignore_ascii_case(b".git") {
                if !plain(name) {
                    return None;
                }
                if now.kind != Kind::Other {
                    let name = std::str::from_utf8(name).ok()?.to_owned();
                    found.others.push((folder, name, now.kind == Kind::Folder));
                }
            }
            Some(())
        })?;
        found.room = room;
        for (at, _) in seen.iter().enumerate().filter(|(_, seen)| !**seen) {
            // Still there: under a name that the file system takes for the same, or of another kind.
            let there = match files.get(at) {
                Some(&row) => state(entries.entry(row as usize).name())?,
                None => {
                    let below = below[at - files.len()] as usize;
                    state(&CString::new(entries.folders[below].path).ok()?)?
                }
            };
            if there.is_some() {
                return None;
            }
            if compare && let Some(&row) = files.get(at) {
                found.changes.push((row as usize, Change::Deleted));
            }
        }
        Some(())
    }
}

/// Which files in these folders are as Git left them: by its own comparison, and to the nanosecond.
/// On APFS every write gives a file a new time of change, and no program can set that one back.
pub(super) fn untouched(
    entries: &Entries<'_>,
    index: &File,
    folders: Vec<usize>,
    first: impl FnOnce() -> Option<()>,
) -> Option<Vec<bool>> {
    let mut top = File::options();
    let top = top.read(true).custom_flags(libc::O_SEARCH).open(".").ok()?;
    // SAFETY: success fills the structure, and the name of the file system is terminated.
    let known = unsafe {
        let mut disk: libc::statfs = std::mem::zeroed();
        libc::fstatfs(top.as_raw_fd(), &mut disk) == 0
            && CStr::from_ptr(disk.f_fstypename.as_ptr()) == c"apfs"
    };
    if !known {
        return None;
    }
    let mut same = vec![true; entries.len()];
    for (row, _) in Tree::new(entries, index, false, true)?.changes(folders, first)? {
        same[row] = false;
    }
    Some(same)
}

/// A path as `status` writes it, which puts one with a space in quotes.
fn shown(out: &mut Vec<u8>, letters: &str, path: &str) {
    let quote = if path.contains(' ') { "\"" } else { "" };
    out.extend_from_slice(format!("{letters} {quote}{path}{quote}\n").as_bytes());
}

/// The folder of a call, whether Git may write its index, and the words from the command on.
pub(super) fn front<'a, 'b>(args: &'b [&'a str]) -> (PathBuf, bool, &'b [&'a str]) {
    let (mut folder, mut rest, mut locks) = (PathBuf::from("."), args, true);
    loop {
        rest = match rest {
            ["--no-optional-locks", tail @ ..] => {
                locks = false;
                tail
            }
            ["--no-pager" | "--no-lazy-fetch", tail @ ..] => tail,
            ["-C", dir, tail @ ..] if !dir.is_empty() => {
                folder.push(dir);
                tail
            }
            _ => return (folder, locks, rest),
        };
    }
}

/// What the arguments after `git` ask for.
pub(crate) struct Form<'a> {
    folder: PathBuf,
    /// Git may write its index.
    locks: bool,
    /// Paths as seen from the folder.
    relative: bool,
    /// The branch in a line of its own.
    branch: bool,
    paths: Vec<&'a str>,
}

/// None for everything else than the forms known here.
pub(crate) fn form<'a>(args: &[&'a str]) -> Option<Form<'a>> {
    let (folder, locks, rest) = front(args);
    let ["status", words @ ..] = rest else {
        return None;
    };
    let (mut short, mut porcelain, mut branch) = (false, false, false);
    let (mut paths, mut words) = (Vec::new(), words.iter());
    while let Some(&word) = words.next() {
        match word {
            "--" => paths.extend(words.by_ref()),
            "--short" | "-s" => short = true,
            "--porcelain" | "--porcelain=v1" => porcelain = true,
            "--branch" | "-b" => branch = true,
            "-sb" | "-bs" => (short, branch) = (true, true),
            _ if word.starts_with('-') => return None,
            _ => paths.push(word),
        }
    }
    (short != porcelain).then_some(Form {
        folder,
        locks,
        relative: short,
        branch,
        paths,
    })
}

/// Who asks: this program, or a shell with another folder and other variables than its process.
pub(crate) struct Caller<'a> {
    pub(crate) folder: &'a Path,
    pub(crate) vars: Variables,
    /// The Git that it would start.
    pub(crate) git: PathBuf,
    /// The device and number of the file that takes the answer.
    pub(crate) output: Option<(u64, u64)>,
    /// Then the process has to stay in its folder.
    pub(crate) shell: bool,
}

impl Caller<'_> {
    pub(super) fn new() -> Option<Self> {
        let vars = Variables::new(std::env::vars_os());
        Some(Self {
            folder: Path::new("."),
            git: vars.git()?,
            vars,
            output: output()?,
            shell: false,
        })
    }
}

/// The repository of a call, and the Git that would answer it.
pub(super) struct Call {
    pub(super) vars: Variables,
    pub(super) git: PathBuf,
    /// The program behind Apple's launcher.
    pub(super) program: Option<&'static str>,
    pub(super) folder: PathBuf,
    pub(super) repo: Repository,
    pub(super) output: Option<(u64, u64)>,
    shell: bool,
}

impl Call {
    /// `folder` is seen from the one of the caller.
    pub(super) fn new(caller: Caller<'_>, folder: &Path) -> Option<Self> {
        let Caller {
            folder: start,
            vars,
            git,
            output,
            shell,
        } = caller;
        if !vars.usual() || vars.get("DEVELOPER_DIR").is_some() {
            return None;
        }
        let apple = git == Path::new("/usr/bin/git");
        if !apple && git != Path::new("/opt/homebrew/bin/git") {
            return None;
        }
        let folder = fs::canonicalize(start.join(folder)).ok()?;
        let repo = Repository::open(&folder, &git, &vars, true)?;
        let program = apple.then(crate::git_config::apple_git);
        Some(Self {
            vars,
            git,
            program,
            folder,
            repo,
            output,
            shell,
        })
    }

    /// The same Git without Apple's launcher. Developer overrides, custom filters and submodule
    /// helpers stay with PATH.
    pub(super) fn direct(&self) -> Option<&'static str> {
        let usual = missing(&self.repo.tree.join(".gitmodules"))
            && missing(&self.repo.common.join("modules"))
            && ["SDKROOT", "TOOLCHAINS", "XCODE_SELECT_PATH"]
                .iter()
                .all(|k| std::env::var_os(k).is_none());
        self.program.filter(|_| usual)
    }

    /// The current folder as seen from the top, empty or with a slash at its end.
    pub(super) fn from(&self) -> Option<String> {
        let from = self.folder.strip_prefix(&self.repo.tree).ok()?.to_str()?;
        let end = if from.is_empty() { "" } else { "/" };
        Some(format!("{from}{end}"))
    }

    pub(super) fn attributes<'a>(&self, entries: &'a Entries<'a>) -> Option<Attributes<'a>> {
        let machine = match self.program {
            Some(git) => vec![
                "/etc/gitattributes".into(),
                Path::new(git).parent()?.with_file_name("etc/gitattributes"),
            ],
            None => vec!["/opt/homebrew/etc/gitattributes".into()],
        };
        let own = personal(&self.vars)?;
        Attributes::new(entries, &self.repo, &own, &machine, PathBuf::new())
    }
}

/// The folder with the settings of the user.
pub(super) fn personal(vars: &Variables) -> Option<PathBuf> {
    let set = vars.get("XDG_CONFIG_HOME");
    Some(match set.filter(|dir| !dir.is_empty()) {
        Some(dir) => Path::new(dir).join("git"),
        None => Path::new(vars.get("HOME")?).join(".config/git"),
    })
}

/// Only the validated, sorted, unquoted stage-zero names in a plain index.
/// Leave pathspec magic, subdirectory prefixes and other index formats to Git.
fn tracked(caller: Caller<'_>, folder: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let (end, args) = match args {
        ["-z", rest @ ..] => (0, rest),
        _ => (b'\n', args),
    };
    let suffix = match args.strip_prefix(&["--"]).unwrap_or(args) {
        [] => "",
        [pattern] => {
            let ext = pattern.strip_prefix("*.")?;
            if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            &pattern[1..]
        }
        _ => return None,
    };
    let call = Call::new(caller, folder)?;
    if call.folder != call.repo.tree || call.output.is_some() {
        return None;
    }
    let data = local(&call.repo.own.join("index"))??;
    let entries = Entries::read(&data)?;
    let mut out = Vec::new();
    for row in 0..entries.len() {
        let path = entries.entry(row).path();
        // A literal directory named like the glob also selects its children.
        if !suffix.is_empty() && path.starts_with('*') {
            return None;
        }
        if path.ends_with(suffix) {
            out.extend_from_slice(path.as_bytes());
            out.push(end);
        }
    }
    Some(out)
}

/// `selected` is the program for a call that goes to Git.
pub(crate) fn read(args: &[&str], selected: &mut Option<&'static str>) -> Option<Vec<u8>> {
    read_for(Caller::new()?, args, selected)
}

pub(crate) fn read_for(
    caller: Caller<'_>,
    args: &[&str],
    selected: &mut Option<&'static str>,
) -> Option<Vec<u8>> {
    match args {
        ["ls-files", rest @ ..] => return tracked(caller, Path::new("."), rest),
        ["-C", dir, "ls-files", rest @ ..] if !dir.is_empty() => {
            return tracked(caller, Path::new(dir), rest);
        }
        _ => {}
    }
    let Form {
        folder,
        mut locks,
        relative,
        branch,
        paths,
    } = form(args)?;
    // Git has this line in other languages. Without a variable it asks the Mac for one.
    let language = |key| caller.vars.get(key).filter(|value| !value.is_empty());
    let english = |value: &OsStr| {
        matches!(value.as_bytes(), b"C" | b"POSIX") || value.as_bytes().starts_with(b"en_US")
    };
    let mut set = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(language)
        .peekable();
    if branch && (language("LANGUAGE").is_some() || set.peek().is_none() || !set.all(english)) {
        return None;
    }
    match caller.vars.get("GIT_OPTIONAL_LOCKS").map(OsStr::as_bytes) {
        None | Some(b"1" | b"true") => {}
        Some(b"0" | b"false") => locks = false,
        _ => return None,
    }
    let call = Call::new(caller, &folder)?;
    let (repo, top) = (&call.repo, &call.repo.tree);
    *selected = call.direct();
    // This form shows paths as seen from the current folder.
    if relative && call.folder != *top {
        return None;
    }
    let index = open(&repo.own.join("index"))??;
    let stamp = index.metadata().ok()?.mtime() as u32;
    let data = whole(&index)?;
    let entries = &Entries::read(&data)?;
    // Git compares such files by content, and then writes its index with a later time.
    if locks && (0..entries.len()).any(|row| entries.entry(row).written() >= stamp) {
        return None;
    }
    // It complains about an ignore file that is a link.
    let mut rows = (0..entries.len()).map(|row| entries.entry(row));
    if rows.any(|entry| entry.mode() == LINK && entry.path().ends_with(".gitignore")) {
        return None;
    }
    let places = Places::new(&paths, &call.from()?, top, "")?;
    // Any other place could be a part of something new that Git shows as a whole.
    if !places.tracked(entries, top) {
        return None;
    }
    let wanted = |row: usize| places.hold(entries.entry(row).path());
    let inside = |folder: usize| places.hold(&format!("{}/", entries.folders[folder].path));
    let tree = Tree::new(entries, &index, true, false)?;
    let _inside = Inside::new(&call)?;
    // Git has to answer when this line is not clear, so it comes before all work on the files.
    let mut out = match branch {
        true => repo.heading()?.into_bytes(),
        false => Vec::new(),
    };
    let mut staged = BTreeMap::new();
    let head = || {
        // The other threads look at the files while this one opens the objects.
        let mut compare = Compare::new(repo, entries, &places)?;
        let commit = repo.commit(repo.reference("HEAD", 0)??)?;
        let tree = commit.tree()?;
        compare.run(Some(List::Commit(tree)), Some(List::Index(0)), "")?;
        staged = compare.files;
        // Known early, this ends the look at the files too.
        if moved(staged.values()) {
            return None;
        }
        // Git reads that tree also when the index holds the same one, and ends when it cannot.
        (repo.objects()?.read(&tree)?.0 == TREE).then_some(())
    };
    let mut found = tree.run(tree.folders(wanted), head)?;
    // For each path what is staged, and what the working tree has instead.
    let mut lines = BTreeMap::new();
    for (path, pair) in &staged {
        lines.insert(&path[..], [pair.kind()?, ' ']);
    }
    let changes = found.iter_mut().flat_map(|part| part.changes.drain(..));
    let changes: Vec<_> = changes.filter(|change| wanted(change.0)).collect();
    let mut attributes = None;
    let mut content_of = |entry: Entry<'_>| {
        if private(entry.path()) {
            return None;
        }
        if attributes.is_none() {
            attributes = Some(call.attributes(entries)?);
        }
        let found = attributes.as_mut()?.of(entry.path())?;
        // They are for files, but Git reads them for a link too and can complain.
        Some(if entry.mode() == LINK {
            Content::default()
        } else {
            found
        })
    };
    for (row, change) in changes {
        let entry = entries.entry(row);
        let letter = match change {
            Change::Modified => 'M',
            Change::Deleted => 'D',
            Change::Touched | Change::Recent => {
                let attributes = content_of(entry)?;
                if blob(&content(entry, attributes)?.1)? != entry.id() {
                    'M'
                } else if locks {
                    return None;
                } else {
                    continue;
                }
            }
        };
        lines.entry(entry.path()).or_insert([' '; 2])[1] = letter;
    }
    for (path, letters) in lines {
        shown(&mut out, &String::from_iter(letters), path);
    }
    let open: Vec<_> = (0..entries.folders.len())
        .filter(|&folder| inside(folder) && tree.open(folder))
        .collect();
    let list = |at: Range<usize>, found: &mut _| {
        open[at]
            .iter()
            .try_for_each(|&folder| tree.list(folder, false, found))
    };
    let threads = tree.threads.min(1 + open.len() / 16);
    found.extend(shared(open.len(), 4, threads, || Some(()), list)?);
    let others = found.into_iter().flat_map(|part| part.others);
    let others: Vec<_> = others.filter(|other| inside(other.0)).collect();
    if !others.is_empty() {
        let fold = repo.ignore_case;
        // SAFETY: the path ends with NUL.
        if fold && unsafe { libc::pathconf(c".".as_ptr(), libc::_PC_CASE_SENSITIVE) } != 0 {
            return None;
        }
        let read = |path: PathBuf| Rules::read(&small(&path)?.unwrap_or_default(), fold);
        let everywhere = [
            read(repo.common.join("info/exclude"))?,
            read(personal(&call.vars)?.join("ignore"))?,
        ];
        for path in Ignored::new(entries, fold, everywhere).untracked(others)? {
            shown(&mut out, "??", &path);
        }
    }
    Some(out)
}
