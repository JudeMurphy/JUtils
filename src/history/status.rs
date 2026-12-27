//! A single, read-only porcelain snapshot. Unsupported cases go to the selected Git.
use super::*;

use crate::folders::Folder;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::fs::OpenOptionsExt;

// Configurations affecting filters, ignores, sparse checkouts, monitors and presentation
// stay entirely with Git. Only literal values with known behavior are admitted.
pub(super) fn setting(key: &str, value: &str) -> bool {
    match key {
        "core.repositoryformatversion" => value == "0",
        "core.filemode"
        | "core.logallrefupdates"
        | "core.ignorecase"
        | "core.precomposeunicode" => value == "true",
        "core.bare" | "core.fsmonitor" | "maintenance.auto" => value == "false",
        "gc.auto" => value == "0",
        "user.name" | "user.email" | "credential.helper" | "init.defaultbranch" => {
            !value.contains(['\\', '"'])
        }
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

/// Only a stage-zero v2 index whose sole extension proves it has HEAD's tree.
fn index<'a>(data: &'a [u8], tree: &Id) -> Option<Dirs<'a>> {
    unsafe extern "C" {
        fn CC_SHA1(data: *const u8, length: u32, digest: *mut u8) -> *mut u8;
    }
    let (body, signature) = data.split_at_checked(data.len().checked_sub(20)?)?;
    let mut digest = [0u8; 20];
    // SAFETY: the bounded index and 20-byte result remain live for the entire call.
    if unsafe {
        CC_SHA1(
            body.as_ptr(),
            body.len().try_into().ok()?,
            digest.as_mut_ptr(),
        )
    }
    .is_null()
        || digest != signature
        || !body.starts_with(b"DIRC\0\0\0\x02")
    {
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
    (root.get(nl + 1..nl + 21)? == tree).then_some(dirs)
}

fn scan(
    root: &Path,
    dir: &str,
    files: &Files<'_>,
    dirs: &Dirs<'_>,
    ignored: &[&str],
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
        // The validated index has no private paths. Never descend into an
        // untracked private directory, even to decide whether it is empty.
        if kind == libc::DT_DIR && crate::files::privacy::component(raw.to_bytes()) {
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
            let tracked = dirs.contains_key(full().as_str());
            // Any untracked directory we would have to descend into, or an
            // excluded directory containing tracked files, needs Git's walker.
            let excluded = ignored.contains(&name);
            if (tracked && excluded)
                || (!tracked && !excluded)
                || ignored
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(name) && *s != name)
            {
                return None;
            }
            continue;
        }
        if kind != libc::DT_REG {
            return None;
        }
        let Some(&(path, entry)) = files.get(name) else {
            if dirs.contains_key(full().as_str()) {
                return None;
            }
            changes.push((true, full()));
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
            || word(entry, 0)? != st.st_ctime as u32
            || word(entry, 4)? != st.st_ctime_nsec as u32
            || word(entry, 8)? != st.st_mtime as u32
            || word(entry, 12)? != st.st_mtime_nsec as u32
            || word(entry, 20)? != st.st_ino as u32
            || word(entry, 28)? != st.st_uid
            || word(entry, 32)? != st.st_gid
            || (word(entry, 24)? & 0o100) != u32::from(st.st_mode & 0o100)
        {
            // Git must compare the blob for racy timestamps and ambiguous same-size changes.
            return None;
        }
    }
    (seen == files.len()).then_some(())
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

// A delegated status can read per-directory ignore rules even for paths
// omitted from its output. Check names before opening any child directory.
fn public_tree(root: &Path, depth: usize) -> Option<()> {
    if depth > 128 {
        return None;
    }
    let path = CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut folder = Folder::open(&path, libc::O_NOFOLLOW_ANY, Vec::new(), 0)?;
    while let Some((entry, kind)) = folder.next()? {
        let name = entry.to_bytes();
        if matches!(name, b"." | b".." | b".git") {
            continue;
        }
        if kind == libc::DT_UNKNOWN || crate::files::privacy::component(name) {
            return None;
        }
        if kind == libc::DT_DIR {
            public_tree(&root.join(OsStr::from_bytes(name)), depth + 1)?;
        }
    }
    Some(())
}

pub(crate) fn can_delegate(args: &[std::ffi::OsString]) -> bool {
    let Some(words) = args.iter().map(|a| a.to_str()).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let Some(folder) = request(&words) else {
        return true;
    };
    if std::env::var_os("GIT_DIR").is_some() || std::env::var_os("GIT_WORK_TREE").is_some() {
        return false;
    }
    let Ok(start) = fs::canonicalize(folder) else {
        return false;
    };
    if start
        .components()
        .any(|p| crate::files::privacy::component(p.as_os_str().as_bytes()))
    {
        return false;
    }
    let Some(root) = start.ancestors().find(|p| !missing(&p.join(".git"))) else {
        // No working tree. Leave the diagnostic to Git.
        return true;
    };
    public_tree(root, 0).is_some()
}

fn request<'a>(args: &[&'a str]) -> Option<&'a Path> {
    let (args, no_locks) = match args {
        ["--no-optional-locks", tail @ ..] => (tail, true),
        _ => (
            args,
            std::env::var_os("GIT_OPTIONAL_LOCKS").as_deref() == Some(OsStr::new("0")),
        ),
    };
    let (folder, rest) = match args {
        ["-C", dir, tail @ ..] if !dir.is_empty() => (Path::new(*dir), tail),
        _ => (Path::new("."), args),
    };
    (no_locks && matches!(rest, ["status", "--porcelain" | "--porcelain=v1"])).then_some(folder)
}

pub(crate) fn read(args: &[&str]) -> Option<Vec<u8>> {
    let folder = request(args)?;
    if std::env::vars_os().any(|(k, v)| {
        (k.as_bytes().starts_with(b"GIT_")
            && k != "GIT_OPTIONAL_LOCKS"
            && !(k == "GIT_CONFIG_GLOBAL" && v == "/dev/null"))
            || k == "XDG_CONFIG_HOME"
            || k == "DEVELOPER_DIR"
    }) {
        return None;
    }
    let git = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|p| p.join("git"))
        .find(|p| p.is_file())?;
    if !matches!(git.to_str()?, "/usr/bin/git" | "/opt/homebrew/bin/git") {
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
    let global = PathBuf::from(std::env::var_os("HOME")?).join(".config/git");
    if !missing(&global.join("ignore"))
        || !missing(&global.join("attributes"))
        || !missing(&own.join("info/attributes"))
        || !missing(&own.join("info/sparse-checkout"))
    {
        return None;
    }
    let system = if git == Path::new("/usr/bin/git") {
        Path::new(crate::git_config::apple_git())
            .parent()?
            .parent()?
            .join("etc/gitattributes")
    } else {
        PathBuf::from("/opt/homebrew/etc/gitattributes")
    };
    if !missing(&system) || !missing(Path::new("/etc/gitattributes")) {
        return None;
    }
    let comments = local(&own.join("info/exclude"))?.unwrap_or_default();
    if !comments
        .split(|&b| b == b'\n')
        .all(|line| line.is_empty() || line.starts_with(b"#"))
    {
        return None;
    }
    let rules = local(&root.join(".gitignore"))?.unwrap_or_default();
    if rules.len() > 16384 {
        return None;
    }
    let ignored: Vec<_> = std::str::from_utf8(&rules)
        .ok()?
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.strip_suffix('/').filter(|s| plain(s)))
        .collect::<Option<_>>()?;
    if ignored.len() > 128 {
        return None;
    }
    let file = own.join("index");
    let before = fs::symlink_metadata(&file).ok()?;
    let stamp = (before.mtime(), before.mtime_nsec());
    let head = repo.named("HEAD")?;
    let commit = repo.commit(head)?;
    let tree = hex(commit.data.strip_prefix(b"tree ")?.get(..40)?)?;
    let bytes = local(&file)??;
    let dirs = index(&bytes, &tree)?;
    let jobs: Vec<_> = dirs.iter().collect();
    let workers = jobs.len().min((bytes.len() / 65536 + 1).min(6));
    let mut changes = std::thread::scope(|scope| {
        let mut tasks = Vec::new();
        for chunk in jobs.chunks(jobs.len().div_ceil(workers)) {
            let (root, dirs, ignored) = (&root, &dirs, &ignored);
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
    })?;
    let after = fs::symlink_metadata(&file).ok()?;
    if before.ino() != after.ino()
        || (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec())
        || stamp != (after.mtime(), after.mtime_nsec())
        || repo.named("HEAD")? != head
    {
        return None;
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
    let compare = || assert_eq!(read(args), Some(git(args)));
    compare();
    fs::create_dir(root.join("build")).unwrap();
    fs::write(root.join("build/out"), "ignored").unwrap();
    fs::write(root.join("src/lib/a"), "changed size").unwrap();
    fs::write(root.join("new"), "untracked").unwrap();
    fs::write(root.join("src/z"), "untracked").unwrap();
    compare();
    fs::remove_file(root.join("src/z")).unwrap();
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
