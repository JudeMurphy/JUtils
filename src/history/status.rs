//! A single, read-only porcelain snapshot. Unsupported cases go to the selected Git.
use super::*;

use crate::folders::Folder;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::fs::OpenOptionsExt;

// Filter definitions are inert here: every source of attributes must be absent.
// Optional locks and filesystem monitors are off, so no index hook can run.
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

fn plain(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !crate::files::privacy::component(name.as_bytes())
}

fn word(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

type Files<'a> = HashMap<&'a str, (&'a str, &'a [u8])>;
type Dirs<'a> = HashMap<&'a str, Files<'a>>;

fn digest(body: &[u8]) -> Option<Id> {
    unsafe extern "C" {
        fn CC_SHA1(data: *const u8, length: u32, digest: *mut u8) -> *mut u8;
    }
    let mut digest = [0u8; 20];
    // SAFETY: the input and 20-byte result remain live for the entire call.
    if unsafe {
        CC_SHA1(
            body.as_ptr(),
            body.len().try_into().ok()?,
            digest.as_mut_ptr(),
        )
    }
    .is_null()
    {
        return None;
    }
    Some(digest)
}

/// A stage-zero v2 index and the root tree recorded by its sole extension.
fn index(data: &[u8]) -> Option<(Dirs<'_>, Id)> {
    let (body, signature) = data.split_at_checked(data.len().checked_sub(20)?)?;
    if digest(body)? != signature || !body.starts_with(b"DIRC\0\0\0\x02") {
        return None;
    }
    let count = word(body, 8)?;
    let mut dirs = Dirs::new();
    let mut rest = body.get(12..)?;
    let mut prev = "";
    for _ in 0..count {
        let size = u16::from_be_bytes(rest.get(60..62)?.try_into().ok()?) as usize;
        // Reject extended entries, conflicts, assume-valid and long paths.
        if size >= 4095 || !matches!(word(rest, 24)?, 0o100644 | 0o100755) {
            return None;
        }
        let (entry, next) = rest.split_at_checked((63 + size).next_multiple_of(8))?;
        rest = next;
        let path = std::str::from_utf8(&entry[62..62 + size]).ok()?;
        if path <= prev || entry[62 + size..].iter().any(|&b| b != 0) {
            return None;
        }
        prev = path;
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        if !plain(name)
            || path.starts_with('/')
            || (name.eq_ignore_ascii_case(".gitignore") && !dir.is_empty())
            || name.eq_ignore_ascii_case(".gitattributes")
        {
            return None;
        }
        if !dirs.contains_key(dir) {
            let mut parent = dir;
            while !parent.is_empty() && !dirs.contains_key(parent) {
                let (up, leaf) = parent.rsplit_once('/').unwrap_or(("", parent));
                if !plain(leaf) || dirs.len() >= 8192 {
                    return None;
                }
                dirs.entry(parent).or_default();
                parent = up;
            }
        }
        dirs.entry(dir).or_default().insert(name, (path, entry));
    }
    dirs.entry("").or_default();
    if !rest.starts_with(b"TREE") || word(rest, 4)? as usize != rest.len() - 8 {
        return None;
    }
    let root = rest[8..].strip_prefix(format!("\0{count} ").as_bytes())?;
    let nl = memchr::memchr(b'\n', root)?;
    Some((dirs, root.get(nl + 1..nl + 21)?.try_into().ok()?))
}

fn scan(
    root: &Path,
    dir: &str,
    files: &Files<'_>,
    dirs: &Dirs<'_>,
    ignored: Option<&Ignores>,
    stamp: (i64, i64),
    changes: &mut Vec<(bool, String)>,
) -> Option<()> {
    let path = CString::new(root.join(dir).as_os_str().as_bytes()).ok()?;
    let mut folder = Folder::open(&path, libc::O_NOFOLLOW_ANY, Vec::new(), 0)?;
    let fd = folder.fd();
    let mut seen = 0;
    while let Some((raw, kind)) = folder.next()? {
        if changes.len() >= 2048 {
            return None;
        }
        let name = raw.to_str().ok()?;
        if matches!(name, "." | "..") || (dir.is_empty() && name == ".git") {
            continue;
        }
        // Diff visits every indexed parent independently. Untracked entries
        // cannot affect it, except for attributes which may transform content.
        if ignored.is_none()
            && !files.contains_key(name)
            && !name.eq_ignore_ascii_case(".gitattributes")
        {
            continue;
        }
        if !plain(name)
            || name.eq_ignore_ascii_case(".gitattributes")
            || (name.eq_ignore_ascii_case(".gitignore")
                && (!dir.is_empty() || name != ".gitignore"))
        {
            return None;
        }
        let full = || {
            if dir.is_empty() {
                name.to_owned()
            } else {
                format!("{dir}/{name}")
            }
        };
        if kind == libc::DT_DIR {
            let path = full();
            let tracked = dirs.contains_key(path.as_str());
            let excluded = ignored?.matches(&path, true);
            if tracked == excluded {
                return None;
            }
            continue;
        }
        if kind != libc::DT_REG {
            return None;
        }
        let Some(&(path, entry)) = files.get(name) else {
            let path = full();
            if dirs.contains_key(path.as_str()) {
                return None;
            }
            if !ignored?.matches(&path, false) {
                changes.push((true, path));
            }
            continue;
        };
        seen += 1;
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: the directory owns fd, raw lives until the next entry, success initializes info.
        let st = unsafe {
            if libc::fstatat(
                fd,
                raw.as_ptr(),
                info.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            ) != 0
            {
                return None;
            }
            info.assume_init()
        };
        let old_size = word(entry, 36)?;
        if st.st_mode & libc::S_IFMT != libc::S_IFREG
            || st.st_size < 0
            || st.st_size > u32::MAX as i64
        {
            return None;
        }
        if st.st_size as u32 != old_size && old_size != 0 {
            changes.push((false, path.to_owned()));
        } else if st.st_size as u32 != old_size
            || (st.st_mtime, st.st_mtime_nsec) >= stamp
            || word(entry, 8)? != st.st_mtime as u32
            || word(entry, 12)? != st.st_mtime_nsec as u32
            || word(entry, 20)? != st.st_ino as u32
            || word(entry, 28)? != st.st_uid
            || word(entry, 32)? != st.st_gid
            || (word(entry, 24)? & 0o100) != u32::from(st.st_mode & 0o100)
        {
            return None;
        } else if word(entry, 0)? != st.st_ctime as u32
            || word(entry, 4)? != st.st_ctime_nsec as u32
        {
            // A metadata-only touch can leave the indexed bytes intact. No
            // attributes apply here, so the blob is the raw file with its header.
            if old_size > 256 << 10 {
                return None;
            }
            let data = local(&root.join(path))??;
            let mut blob = format!("blob {old_size}\0").into_bytes();
            blob.extend_from_slice(&data);
            if data.len() != old_size as usize || digest(&blob)? != entry[40..60] {
                return None;
            }
        }
    }
    (seen == files.len()).then_some(())
}

// With no shared lines, every line is either added or deleted. Leave hunk
// selection, binary data, path abbreviation and localized output to Git.
fn replacement_stat(
    repo: &Repository,
    root: &Path,
    dirs: &Dirs<'_>,
    changes: &[(bool, String)],
) -> Option<Vec<u8>> {
    let mut tracked = changes.iter().filter(|(untracked, _)| !untracked);
    let Some((_, path)) = tracked.next() else {
        return Some(Vec::new());
    };
    if tracked.next().is_some() || path.len() > 30 {
        return None;
    }
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let entry = dirs.get(dir)?.get(name)?.1;
    let file = root.join(path);
    let meta = fs::symlink_metadata(&file).ok()?;
    if !meta.is_file()
        || meta.len() > 256 << 10
        || word(entry, 36)? > 256 << 10
        || meta.mode() & 0o100 != word(entry, 24)? & 0o100
    {
        return None;
    }
    let (kind, old) = repo.objects()?.read(&entry[40..60].try_into().ok()?, 0)?;
    let new = local(&file)??;
    if kind != BLOB
        || [&old, &new]
            .iter()
            .any(|b| b.len() > 256 << 10 || !b.ends_with(b"\n") || b.contains(&0))
    {
        return None;
    }
    let removed = memchr::memchr_iter(b'\n', &old).count();
    let added = memchr::memchr_iter(b'\n', &new).count();
    let total = removed + added;
    if total > 8192 {
        return None;
    }
    let lines: std::collections::HashSet<_> = old.split_inclusive(|b| *b == b'\n').collect();
    if new
        .split_inclusive(|b| *b == b'\n')
        .any(|s| lines.contains(s))
    {
        return None;
    }
    // Git's default 80-column stat reserves six columns for spacing and
    // separators. Give the smaller side one sign, then its share of the rest.
    let width = (74 - path.len() - total.to_string().len()).min(total);
    let short = 1 + added.min(removed) * (width - 1) / total;
    let plus = if added < removed {
        short
    } else {
        width - short
    };
    let plural = |n| if n == 1 { "" } else { "s" };
    Some(format!(" {path} | {total} {}{}\n 1 file changed, {added} insertion{}(+), {removed} deletion{}(-)\n",
        "+".repeat(plus), "-".repeat(width - plus), plural(added), plural(removed)).into_bytes())
}

fn local(path: &Path) -> Option<Option<Vec<u8>>> {
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() >= LARGEST as u64 {
        return None;
    }
    let mut buf = vec![0; meta.len() as usize];
    file.read_exact_at(&mut buf, 0).ok()?;
    crate::diff::unchanged(&file, &meta).then_some(Some(buf))
}

struct Ignores {
    rules: crate::rules::Rules,
    fold: bool,
}

impl Ignores {
    // Only the ASCII syntax shared by Git and the search matcher. Later
    // sources override earlier ones, including negations. No nested rules.
    fn load(sources: &[PathBuf], fold: bool) -> Option<Self> {
        let mut rules = crate::rules::Rules::default();
        let mut left = 256usize;
        for source in sources {
            let mut bytes = local(source)?.unwrap_or_default();
            if bytes.len() > 16384 {
                return None;
            }
            if fold {
                bytes.make_ascii_lowercase();
            }
            for line in std::str::from_utf8(&bytes).ok()?.lines() {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                left = left.checked_sub(1)?;
                let pattern = line.strip_prefix('!').unwrap_or(line);
                if pattern.is_empty()
                    || pattern.contains("//")
                    || pattern
                        .strip_prefix("**/")
                        .unwrap_or(pattern)
                        .contains("**")
                    || !pattern
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-/*?".contains(&b))
                {
                    return None;
                }
                rules.add(line)?;
            }
        }
        Some(Self { rules, fold })
    }

    fn matches(&self, path: &str, folder: bool) -> bool {
        let lower;
        let bytes = if self.fold && path.bytes().any(|c| c.is_ascii_uppercase()) {
            lower = path.to_ascii_lowercase();
            lower.as_bytes()
        } else {
            path.as_bytes()
        };
        self.rules.judge(bytes, folder) == Some(true)
    }
}

pub(crate) fn read(args: &[&str], selected: &mut Option<&'static str>) -> Option<Vec<u8>> {
    let (args, no_locks) = match args {
        ["--no-optional-locks", tail @ ..] => (tail, true),
        _ => (
            args,
            std::env::var_os("GIT_OPTIONAL_LOCKS").as_deref() == Some(OsStr::new("0")),
        ),
    };
    let (folder, rest) = match args {
        ["-C", dir, tail @ ..] if !dir.is_empty() => (Path::new(dir), tail),
        _ => (Path::new("."), args),
    };
    let stat = rest == ["diff", "--stat"];
    if !no_locks
        || !(stat || matches!(rest, ["status", "--porcelain" | "--porcelain=v1"]))
        || std::env::vars_os().any(|(k, v)| {
            (k.as_bytes().starts_with(b"GIT_")
                && k != "GIT_OPTIONAL_LOCKS"
                && !(k == "GIT_CONFIG_GLOBAL" && v == "/dev/null"))
                || k == "XDG_CONFIG_HOME"
                || k == "DEVELOPER_DIR"
        })
    {
        return None;
    }
    let git = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|p| p.join("git"))
        .find(|p| p.is_file())?;
    if !matches!(git.to_str()?, "/usr/bin/git" | "/opt/homebrew/bin/git") {
        return None;
    }
    if stat && git != Path::new("/usr/bin/git") {
        return None;
    }
    let root = fs::canonicalize(folder).ok()?;
    if crate::files::privacy::private(root.to_str()?) {
        return None;
    }
    let own = root.join(".git");
    if !fs::symlink_metadata(&own).ok()?.is_dir() || !missing(&own.join("commondir")) {
        return None;
    }
    let repo = Repository::open(&root, false, true)?;
    let global = fs::canonicalize(PathBuf::from(std::env::var_os("HOME")?))
        .ok()?
        .join(".config/git");
    if !missing(&global.join("attributes"))
        || !missing(&own.join("info/attributes"))
        || !missing(&own.join("info/sparse-checkout"))
    {
        return None;
    }
    let apple = git == Path::new("/usr/bin/git");
    let program = apple.then(crate::git_config::apple_git);
    let system = if let Some(path) = program {
        Path::new(path)
            .parent()?
            .parent()?
            .join("etc/gitattributes")
    } else {
        PathBuf::from("/opt/homebrew/etc/gitattributes")
    };
    if !missing(&system) || !missing(Path::new("/etc/gitattributes")) {
        return None;
    }
    // Only bypass Apple's developer-tool launcher for the same selected Git.
    // Leave developer overrides, custom filters and submodule helpers to PATH.
    if apple
        && missing(&root.join(".gitmodules"))
        && missing(&own.join("modules"))
        && ["SDKROOT", "TOOLCHAINS", "XCODE_SELECT_PATH"]
            .iter()
            .all(|k| std::env::var_os(k).is_none())
    {
        *selected = program;
    }
    if stat
        && (selected.is_none()
            || std::env::vars_os().any(|(k, v)| {
                matches!(k.to_str(), Some("LANGUAGE" | "COLUMNS"))
                    || (matches!(k.to_str(), Some("LANG" | "LC_ALL" | "LC_MESSAGES"))
                        && !matches!(v.to_str(), Some("C" | "POSIX" | "en_US.UTF-8")))
            }))
    {
        return None;
    }
    let ignored = if stat {
        None
    } else {
        Some(Ignores::load(
            &[
                global.join("ignore"),
                own.join("info/exclude"),
                root.join(".gitignore"),
            ],
            repo.ignore_case,
        )?)
    };
    let file = own.join("index");
    let before = fs::symlink_metadata(&file).ok()?;
    let stamp = (before.mtime(), before.mtime_nsec());
    // Decline unsupported indexes before opening any object packs.
    let bytes = local(&file)??;
    let (dirs, tree) = index(&bytes)?;
    let head = repo.named("HEAD")?;
    let commit = repo.commit(head)?;
    if hex(commit.data.strip_prefix(b"tree ")?.get(..40)?)? != tree {
        return None;
    }
    // Reject unsupported root entries before dispatching subtree work.
    let mut changes = Vec::new();
    scan(
        &root,
        "",
        dirs.get("")?,
        &dirs,
        ignored.as_ref(),
        stamp,
        &mut changes,
    )?;
    let jobs: Vec<_> = dirs.iter().filter(|(dir, _)| !dir.is_empty()).collect();
    if !jobs.is_empty() {
        let workers = jobs.len().min((bytes.len() / 65536 + 1).min(6));
        changes.extend(std::thread::scope(|scope| {
            let mut tasks = Vec::new();
            for chunk in jobs.chunks(jobs.len().div_ceil(workers)) {
                let (root, dirs, ignored) = (&root, &dirs, ignored.as_ref());
                let work = move || {
                    let mut found = Vec::new();
                    for &(dir, files) in chunk {
                        scan(root, dir, files, dirs, ignored, stamp, &mut found)?;
                    }
                    Some(found)
                };
                if workers == 1 {
                    return work();
                }
                tasks.push(std::thread::Builder::new().spawn_scoped(scope, work).ok()?);
            }
            let mut all = Vec::new();
            for task in tasks {
                all.extend(task.join().ok()??);
            }
            Some(all)
        })?);
    }
    let summary = if stat {
        if repo.custom_hooks && !changes.is_empty() {
            return None;
        }
        Some(replacement_stat(&repo, &root, &dirs, &changes)?)
    } else {
        None
    };
    let after = fs::symlink_metadata(&file).ok()?;
    if before.ino() != after.ino()
        || (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec())
        || stamp != (after.mtime(), after.mtime_nsec())
        || repo.named("HEAD")? != head
    {
        return None;
    }
    if let Some(summary) = summary {
        return Some(summary);
    }
    changes.sort_unstable();
    let mut out = Vec::new();
    for (untracked, path) in changes {
        out.extend_from_slice(if untracked { b"?? " } else { b" M " });
        out.extend_from_slice(path.as_bytes());
        out.push(b'\n');
    }
    Some(out)
}

#[test]
fn porcelain_scans_each_directory_once_or_gives_the_whole_call_to_git() {
    use std::process::Command;
    const CHILD: &str = "JUTILS_PORCELAIN_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "history::status::porcelain_scans_each_directory_once_or_gives_the_whole_call_to_git", "--nocapture"])
            .env_clear().env(CHILD, "1").env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin").env("GIT_OPTIONAL_LOCKS", "0")
            .current_dir(home.path()).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        let result = Command::new("/usr/bin/git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        result.stdout
    };
    git(&["init", "-q"]);
    fs::create_dir_all(root.join("src/lib")).unwrap();
    fs::write(root.join("src/lib/a"), "tracked\n").unwrap();
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    fs::write(root.join("x"), "a\n".repeat(72)).unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=a",
        "-c",
        "user.email=a@local",
        "commit",
        "-qm",
        "base",
    ]);
    let args = &["-C", root.to_str().unwrap(), "status", "--porcelain"];
    let read = |args: &[&str]| read(args, &mut None);
    let compare = || assert_eq!(read(args), Some(git(args)));
    compare();
    let stat = &["-C", root.to_str().unwrap(), "diff", "--stat"];
    let untouched = root.join("src/KeYs");
    fs::create_dir(&untouched).unwrap();
    fs::write(untouched.join(".gitignore"), "*\n").unwrap();
    git(&["config", "core.hooksPath", ".hooks"]);
    assert_eq!(read(stat), Some(git(stat)));
    assert_eq!(read(args), None);
    git(&["config", "--unset", "core.hooksPath"]);
    fs::remove_dir_all(untouched).unwrap();
    fs::write(root.join("x"), "b\n".repeat(52)).unwrap();
    assert_eq!(read(stat), Some(git(stat)));
    git(&["checkout", "--", "x"]);
    // Simulate a ctime-only change without waiting for the filesystem clock.
    let file = root.join(".git/index");
    let mut bytes = fs::read(&file).unwrap();
    bytes[19] ^= 1;
    let end = bytes.len() - 20;
    let sum = digest(&bytes[..end]).unwrap();
    bytes[end..].copy_from_slice(&sum);
    fs::write(file, bytes).unwrap();
    compare();
    fs::create_dir(root.join("build")).unwrap();
    fs::write(root.join("build/out"), "ignored").unwrap();
    fs::write(root.join("src/lib/a"), "changed size").unwrap();
    fs::write(root.join("new"), "untracked").unwrap();
    fs::write(root.join("src/z"), "untracked").unwrap();
    compare();
    fs::remove_file(root.join("src/z")).unwrap();
    compare();
    let private = root.join("src/KeYs");
    fs::create_dir(&private).unwrap();
    assert_eq!(read(args), None);
    fs::remove_dir(private).unwrap();
    let mut launch = None;
    for count in [1, 2, 61, 72, 120, 1000] {
        fs::write(root.join("src/lib/a"), "replacement\n".repeat(count)).unwrap();
        assert_eq!(self::read(stat, &mut launch), Some(git(stat)));
    }
    fs::write(root.join("src/lib/a"), "tracked\nmore\n").unwrap();
    assert_eq!(self::read(stat, &mut launch), None);
    assert_eq!(launch, Some(crate::git_config::apple_git()));
    // A configured clean filter is dormant without any attributes.
    git(&["config", "filter.media.clean", "false"]);
    let mut selected = None;
    assert_eq!(self::read(args, &mut selected), None);
    assert_eq!(selected, None);
    git(&["config", "filter.media.clean", "git-lfs clean -- %f"]);
    git(&["config", "filter.media.required", "true"]);
    git(&["config", "remote.origin.url", "local"]);
    git(&["config", "branch.topic.remote", "origin"]);
    git(&["config", "core.hooksPath", ".hooks"]);
    fs::write(root.join("src/lib/a"), "new content\n").unwrap();
    assert_eq!(read(stat), None);
    git(&["config", "core.ignoreCase", "true"]);
    let global = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".config/git");
    fs::create_dir_all(&global).unwrap();
    fs::write(global.join("ignore"), "**/temp-*\n*.log\n").unwrap();
    fs::write(root.join(".git/info/exclude"), "/local.txt\n!keep.log\n").unwrap();
    fs::write(
        root.join(".gitignore"),
        "**/build/\n*.cache\n/src/debug/\n!public.cache\n",
    )
    .unwrap();
    fs::create_dir(root.join("src/debug")).unwrap();
    for name in [
        "src/debug/out",
        "src/lib/temp-a",
        "local.txt",
        "test.LOG",
        "keep.log",
        "test.cache",
        "public.cache",
    ] {
        fs::write(root.join(name), "text").unwrap();
    }
    compare();
    for path in [
        root.join(".gitattributes"),
        root.join(".git/info/attributes"),
        global.join("attributes"),
    ] {
        fs::write(&path, "* filter=media\n").unwrap();
        assert_eq!(read(args), None);
        fs::remove_file(path).unwrap();
    }
    fs::write(root.join(".gitignore"), "[ab]*/\n").unwrap();
    assert_eq!(read(args), None);
    fs::write(root.join(".gitignore"), "build/\n/src/debug/\n").unwrap();
    compare();
    fs::write(root.join("src/lib/a"), "same len").unwrap();
    assert_eq!(read(args), None);
    fs::write(root.join("src/lib/a"), "different").unwrap();
    for name in [
        "src/.gitignore",
        ".gitattributes",
        "name with spaces",
        "src/KeYs",
    ] {
        fs::write(root.join(name), "x").unwrap();
        assert_eq!(read(args), None, "{name}");
        fs::remove_file(root.join(name)).unwrap();
    }
    git(&["add", "-N", "new"]);
    assert_eq!(read(args), None);
    git(&["add", "new"]);
    assert_eq!(read(args), None);
}
