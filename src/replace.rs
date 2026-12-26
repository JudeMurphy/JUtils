//! Explicit CLI only. No read dispatcher can call this module.
use std::{
    ffi::OsString,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

fn open(path: &Path) -> io::Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file, not a link"));
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(f)
}

fn rules(mut args: &[OsString]) -> io::Result<Vec<(String, String)>> {
    let usage = || {
        io::Error::other(
            "expected [{\"old\":\"...\",\"new\":\"...\"}] on stdin or --files OLD NEW pairs",
        )
    };
    let mut edits = Vec::new();
    if args.is_empty() {
        let json: serde_json::Value = serde_json::from_reader(io::stdin().lock())?;
        for item in json.as_array().ok_or_else(usage)? {
            if item.as_object().is_none_or(|m| m.len() != 2) {
                return Err(usage());
            }
            edits.push((
                item["old"].as_str().ok_or_else(usage)?.to_owned(),
                item["new"].as_str().ok_or_else(usage)?.to_owned(),
            ));
        }
    } else {
        while let [flag, old, new, rest @ ..] = args {
            if flag != "--files" {
                return Err(usage());
            }
            edits.push((
                io::read_to_string(open(Path::new(old))?)?,
                io::read_to_string(open(Path::new(new))?)?,
            ));
            args = rest;
        }
        if !args.is_empty() {
            return Err(usage());
        }
    }
    if edits.is_empty()
        || edits
            .iter()
            .any(|(a, b)| a.is_empty() || a.contains('\0') || b.contains('\0'))
    {
        return Err(usage());
    }
    Ok(edits)
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
}

pub(super) fn run(args: &[OsString]) -> io::Result<()> {
    let (path, args) = args
        .split_first()
        .ok_or_else(|| io::Error::other("missing file"))?;
    let all = args.first().is_some_and(|a| a == "--all");
    apply(Path::new(path), all, &args[usize::from(all)..], || Ok(()))
}

fn apply(
    path: &Path,
    all: bool,
    args: &[OsString],
    before_commit: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let mut file = open(path)?;
    file.try_lock()?;
    let original = file.metadata()?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if text.contains('\0') {
        return Err(io::Error::other("file contains NUL"));
    }
    let edits = rules(args)?;
    let mut spans = Vec::new();
    for (index, (old, new)) in edits.iter().enumerate() {
        let first = spans.len();
        let mut from = 0;
        let finder = memchr::memmem::Finder::new(old);
        while let Some(off) = finder.find(&text.as_bytes()[from..]) {
            let at = from + off;
            spans.push((at, at + old.len(), new));
            from = at + 1;
        }
        let count = spans.len() - first;
        if count == 0 || (!all && count != 1) {
            let mut line = 1;
            let mut prev = 0;
            let lines = spans[first..]
                .iter()
                .map(|&(at, _, _)| {
                    line += memchr::memchr_iter(b'\n', &text.as_bytes()[prev..at]).count();
                    prev = at;
                    line.to_string()
                })
                .collect::<Vec<_>>();
            let lines = if lines.is_empty() {
                "none".to_string()
            } else {
                lines.join(", ")
            };
            return Err(io::Error::other(format!(
                "replacement {}: {count} matches on lines {lines}",
                index + 1
            )));
        }
    }
    spans.sort_unstable_by_key(|s| s.0);
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err(io::Error::other("overlapping replacements"));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut out = io::BufWriter::new(&mut tmp);
        let mut cursor = 0;
        for (at, end, new) in spans {
            out.write_all(&text.as_bytes()[cursor..at])?;
            out.write_all(new.as_bytes())?;
            cursor = end;
        }
        out.write_all(&text.as_bytes()[cursor..])?;
        out.flush()?;
    }
    tmp.as_file().set_permissions(original.permissions())?;
    before_commit()?;
    // The lock serializes cooperating writers. Detect changes by other editors
    // up to the final lstat immediately before the same-directory rename.
    if !same_file(&original, &path.symlink_metadata()?) {
        return Err(io::Error::other("input changed during replacement"));
    }
    tmp.persist(path)?;
    Ok(())
}

#[test]
fn changed_target_is_never_overwritten() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("target");
    let new = dir.path().join("other");
    fs::write(&path, "old").unwrap();
    fs::write(&new, "new").unwrap();
    let args = [
        "--files".into(),
        path.clone().into_os_string(),
        new.clone().into_os_string(),
    ];
    for swap in [false, true] {
        let result = apply(&path, false, &args, || {
            if swap {
                fs::rename(&new, &path)
            } else {
                fs::write(&path, "edited")
            }
        });
        assert!(result.unwrap_err().to_string().contains("changed"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            if swap { "new" } else { "edited" }
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
