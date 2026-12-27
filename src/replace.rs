//! Explicit CLI only. No read dispatcher can call this module.
use std::{
    ffi::OsString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

// macOS keeps these root aliases on its system volume. Resolve no user links.
fn physical(path: &Path, flags: i32) -> io::Result<File> {
    let mapped;
    let path = if path.starts_with("/tmp") || path.starts_with("/var") || path.starts_with("/etc") {
        mapped = Path::new("/private").join(path.strip_prefix("/").unwrap());
        &mapped
    } else {
        path
    };
    OpenOptions::new()
        .read(true)
        .custom_flags(flags | libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
}

fn open(path: &Path) -> io::Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file, not a link"));
    }
    let f = physical(path, 0)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(f)
}

fn rules(mut args: &[OsString]) -> io::Result<Vec<(String, String)>> {
    let usage = || {
        io::Error::other(
            "expected [{\"old\":\"...\",\"new\":\"...\"}] on stdin or --files OLD_FILE NEW_FILE pairs",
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
            let read = |name: &OsString| {
                open(Path::new(name))
                    .and_then(io::read_to_string)
                    .map_err(|e| {
                        let name = name.to_string_lossy();
                        let name: String = name.chars().take(60).collect();
                        io::Error::new(e.kind(), format!("--files takes file names, {name:?}: {e}"))
                    })
            };
            edits.push((read(old)?, read(new)?));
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
    same_version(a, b) && a.ctime() == b.ctime() && a.ctime_nsec() == b.ctime_nsec()
}

// A swap itself updates ctime.
fn same_version(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && b.nlink() == 1
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
}

pub(super) fn run(args: &[OsString]) -> io::Result<()> {
    // The grouped form always shows its changes.
    if args.is_empty() || args == ["--show"] {
        return multi();
    }
    let (path, args) = args
        .split_first()
        .ok_or_else(|| io::Error::other("missing file"))?;
    let (mut all, mut show, mut args) = (false, false, args);
    while let [flag, rest @ ..] = args {
        match flag.to_str() {
            Some("--all") if !all => all = true,
            Some("--show") if !show => show = true,
            _ => break,
        }
        args = rest;
    }
    let plan = prepare(Path::new(path), all, rules(args)?)?;
    plan.commit(|| Ok(()))?;
    if show {
        let mut out = io::BufWriter::new(io::stdout().lock());
        shown(plan.report(&mut out).and_then(|()| out.flush()))?;
    }
    Ok(())
}

/// The files are already replaced. A reader that left early is no failure.
fn shown(result: io::Result<()>) -> io::Result<()> {
    result.or_else(|e| match e.kind() {
        io::ErrorKind::BrokenPipe => Ok(()),
        _ => Err(e),
    })
}

#[cfg(test)]
fn apply(
    path: &Path,
    all: bool,
    args: &[OsString],
    before_commit: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    prepare(path, all, rules(args)?)?.commit(before_commit)
}
fn prepare(path: &Path, all: bool, edits: Vec<(String, String)>) -> io::Result<Plan<'_>> {
    let edits = edits.into_iter().map(|(old, new)| (old, new, false));
    plan(path, all, false, edits.collect())
}

/// The old and the new text. With `true` a match has to start at a line.
type Edit = (String, String, bool);

/// With `lines` the last line needs no line end, and a miss shows the lines as they are.
fn plan(path: &Path, all: bool, lines: bool, edits: Vec<Edit>) -> io::Result<Plan<'_>> {
    let mut file = open(path)?;
    file.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => io::Error::other("the file is locked or named twice"),
        fs::TryLockError::Error(e) => e,
    })?;
    use std::os::macos::fs::MetadataExt as _;
    let original = file.metadata()?;
    // Do not copy a flag that would keep us from exchanging or removing the temporary file.
    if original.st_flags()
        & (libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND)
        != 0
    {
        return Err(io::Error::other(
            "refusing an immutable or append-only file",
        ));
    }

    if original.nlink() != 1 {
        return Err(io::Error::other("refusing a file with multiple hard links"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if text.contains('\0') {
        return Err(io::Error::other("file contains NUL"));
    }

    // Every line counts, also a last one without its line end.
    let open_end = lines && !text.is_empty() && !text.ends_with('\n');
    if open_end {
        text.push('\n');
    }
    let mut spans = Vec::new();
    let mut failed = Vec::new();
    for (index, (old, new, whole)) in edits.iter().enumerate() {
        let first = spans.len();
        let mut from = 0;
        let finder = memchr::memmem::Finder::new(old);
        while let Some(off) = finder.find(&text.as_bytes()[from..]) {
            let at = from + off;
            if !whole || at == 0 || text.as_bytes()[at - 1] == b'\n' {
                spans.push((at, at + old.len(), new));
            }
            from = at + 1;
        }
        let count = spans.len() - first;
        if count == 0 || (!all && count != 1) {
            let mut line = 1;
            let mut prev = 0;
            let found = spans[first..]
                .iter()
                .map(|&(at, _, _)| {
                    line += memchr::memchr_iter(b'\n', &text.as_bytes()[prev..at]).count();
                    prev = at;
                    line.to_string()
                })
                .collect::<Vec<_>>();
            let mut message = if found.is_empty() {
                let near = if lines && !whole {
                    closest_part(&text, old)
                } else {
                    closest(&text, old)
                };
                let mut s = format!("none, closest line {near}");
                if lines {
                    let part = old.trim_end_matches('\n');
                    if *whole && !part.is_empty() && text.matches(part).count() == 1 {
                        s.push_str(" (this is a part of a line, use <<<<<<< TEXT)");
                    }
                    match (text.contains("\r\n"), old.contains("\r\n")) {
                        (true, false) => s.push_str(" (the file has CRLF line ends)"),
                        (false, true) => s.push_str(" (the block has CRLF line ends)"),
                        _ if near == 1 && text.starts_with('\u{feff}') => {
                            s.push_str(" (a UTF-8 mark comes before the first line)");
                        }
                        _ => {}
                    }
                    // The lines as they are, so that the next try needs no read.
                    let real = text
                        .lines()
                        .skip(near - 1)
                        .take(old.lines().count().min(12));
                    let mut wanted = old.lines();
                    s.extend(real.map(|l| excerpt(l, wanted.next().unwrap_or(""))));
                }
                s
            } else {
                found.join(", ")
            };
            message.insert_str(
                0,
                &format!("replacement {}: {count} matches on lines ", index + 1),
            );
            failed.push(message);
        }
    }
    // All of them at once, so that one more try is enough.
    if !failed.is_empty() {
        return Err(io::Error::other(failed.join("\n")));
    }
    spans.sort_unstable_by_key(|s| s.0);
    if let Some(w) = spans.windows(2).find(|w| w[0].1 > w[1].0) {
        let line = 1 + memchr::memchr_iter(b'\n', &text.as_bytes()[..w[1].0]).count();
        return Err(io::Error::other(format!(
            "overlapping replacements at line {line}"
        )));
    }

    let mut changed = String::with_capacity(text.len());
    let mut lines = Vec::new();
    let mut cursor = 0;
    let mut line = 1;
    for (start, end, new) in spans {
        let leading = &text[cursor..start];
        changed.push_str(leading);
        line += memchr::memchr_iter(b'\n', leading.as_bytes()).count();
        changed.push_str(new);
        let first = line;
        line += memchr::memchr_iter(b'\n', new.as_bytes()).count();
        lines.push((first, line));
        cursor = end;
    }
    changed.push_str(&text[cursor..]);
    if open_end {
        text.pop();
        if changed.ends_with('\n') {
            changed.pop();
        }
    }
    Ok(Plan {
        path,
        file,
        original,
        text,
        changed,
        lines,
    })
}
struct Staged {
    directory: File,
    tmp: tempfile::NamedTempFile,
}

struct Plan<'a> {
    path: &'a Path,
    file: File,
    original: Metadata,
    text: String,
    changed: String,
    lines: Vec<(usize, usize)>,
}
impl Plan<'_> {
    fn check(&self) -> io::Result<()> {
        if !same_file(&self.original, &self.path.symlink_metadata()?) {
            return Err(io::Error::other("input changed during replacement"));
        }
        Ok(())
    }
    fn commit(&self, before_commit: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        self.stage()?
            .map_or(Ok(()), |s| self.swap(s, before_commit))
    }

    /// The new file, complete, beside the old one. None when nothing changes.
    fn stage(&self) -> io::Result<Option<Staged>> {
        if self.text == self.changed {
            return Ok(None);
        }
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let directory = physical(parent, libc::O_DIRECTORY)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(self.changed.as_bytes())?;
        copy_metadata(&self.file, tmp.as_file())?;
        Ok(Some(Staged { directory, tmp }))
    }

    fn swap(
        &self,
        staged: Staged,
        before_commit: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        publish(
            &staged.directory,
            self.path,
            &self.file,
            &self.original,
            &self.text,
            staged.tmp,
            before_commit,
        )
    }
    fn report(&self, out: &mut impl Write) -> io::Result<()> {
        if self.text == self.changed {
            return Ok(());
        }
        let mut spans = self.lines.iter().peekable();
        let mut end = 0;
        let mut shown = 0;
        for (index, line) in self.changed.split('\n').enumerate() {
            let num = index + 1;
            while let Some(&&(a, b)) = spans.peek() {
                if a > num + 2 {
                    break;
                }
                end = end.max(b + 2);
                spans.next();
            }
            if num <= end {
                shown += 1;
                if shown > 400 {
                    return writeln!(
                        out,
                        "{}: … changes continue at line {num}",
                        self.path.display()
                    );
                }
                writeln!(out, "{}:{num}:{line}", self.path.display())?
            }
        }
        Ok(())
    }
}

type Groups = Vec<(String, Vec<Edit>)>;

/// Blocks as models write them: a path, then the old and the new text between markers.
/// SEARCH takes whole lines, TEXT any part of the file.
fn blocks(input: &str) -> io::Result<Groups> {
    let mut groups: Groups = Vec::new();
    let mut path: Option<&str> = None;
    let mut unused = None;
    let mut lines = input.split_inclusive('\n').enumerate();
    let bad =
        |line: usize, what: &str| io::Error::other(format!("input line {}: {what}", line + 1));
    while let Some((at, line)) = lines.next() {
        let name = line.trim();
        if name.is_empty() {
            continue;
        }
        if !matches!(name, "<<<<<<< SEARCH" | "<<<<<<< TEXT") {
            if let Some(at) = unused.replace(at) {
                return Err(bad(
                    at,
                    "expected <<<<<<< SEARCH or <<<<<<< TEXT after the path",
                ));
            }
            path = Some(name);
            continue;
        }
        let path = path.ok_or_else(|| bad(at, "expected a path before the block"))?;
        unused = None;
        let (mut old, mut new, mut middle) = (String::new(), String::new(), false);
        loop {
            let (n, line) = lines
                .next()
                .ok_or_else(|| bad(at, "this block has no >>>>>>> REPLACE"))?;
            match line.trim_end() {
                "=======" if !middle => middle = true,
                ">>>>>>> REPLACE" if middle => break,
                "<<<<<<< SEARCH" | "<<<<<<< TEXT" | "=======" | ">>>>>>> REPLACE" => {
                    return Err(bad(
                        n,
                        "a marker inside a block, use jutils replace for this text",
                    ));
                }
                _ if middle => new.push_str(line),
                _ => old.push_str(line),
            }
        }
        let whole = name == "<<<<<<< SEARCH";
        if !whole {
            // The line end before a marker belongs to the marker.
            for text in [&mut old, &mut new] {
                let end = if text.ends_with("\r\n") { 2 } else { 1 };
                text.truncate(text.len().saturating_sub(end));
            }
        }
        if old.is_empty() || old.contains('\0') || new.contains('\0') {
            return Err(bad(at, "the first part needs the text that is there now"));
        }
        match groups.iter_mut().find(|g| g.0 == path) {
            Some(group) => group.1.push((old, new, whole)),
            None => groups.push((path.to_owned(), vec![(old, new, whole)])),
        }
    }
    if let Some(at) = unused {
        return Err(bad(at, "expected <<<<<<< SEARCH after the path"));
    }
    if groups.is_empty() {
        return Err(bad(0, "expected a path, then a <<<<<<< SEARCH block"));
    }
    Ok(groups)
}

/// Changes whole lines in several files. A block that does not fit exactly once stops all.
pub(super) fn edit(args: &[OsString]) -> io::Result<()> {
    let show = args == ["--show"];
    if !show && !args.is_empty() {
        return Err(io::Error::other(
            "expected blocks on stdin and at most --show",
        ));
    }
    let groups = blocks(&io::read_to_string(io::stdin().lock())?)?;
    more_handles();
    let mut plans = Vec::new();
    let mut failed = Vec::new();
    for (path, edits) in groups.iter() {
        match plan(Path::new(path), false, true, edits.clone()) {
            Ok(plan) => plans.push(plan),
            Err(e) => failed.push(format!("{path}: {e}")),
        }
    }
    if !failed.is_empty() {
        return Err(io::Error::other(format!(
            "nothing changed\n{}",
            failed.join("\n")
        )));
    }
    commit(&plans)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    shown(
        plans
            .iter()
            .try_for_each(|plan| {
                if show {
                    return plan.report(&mut out);
                }
                let at = |&(a, b): &(usize, usize)| match b {
                    _ if plan.text == plan.changed => "same".to_owned(),
                    b if b > a + 1 => format!("{a}-{}", b - 1),
                    _ => a.to_string(),
                };
                let lines: Vec<_> = plan.lines.iter().map(at).collect();
                writeln!(out, "{}:{}", plan.path.display(), lines.join(","))
            })
            .and_then(|()| out.flush()),
    )
}

fn multi() -> io::Result<()> {
    let input: serde_json::Value = serde_json::from_reader(io::stdin().lock())?;
    let groups = input
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| io::Error::other("expected a nonempty array of {path, edits}"))?;
    more_handles();
    let mut plans = Vec::new();
    for group in groups {
        let fail = || io::Error::other("expected {path, edits:[{old,new}]}");
        let path = Path::new(group["path"].as_str().ok_or_else(fail)?);
        if group.as_object().is_none_or(|m| m.len() != 2) {
            return Err(fail());
        }
        let edits = group["edits"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or_else(fail)?
            .iter()
            .map(|e| {
                let old = e["old"].as_str().ok_or_else(fail)?;
                let new = e["new"].as_str().ok_or_else(fail)?;
                if e.as_object().is_none_or(|m| m.len() != 2)
                    || old.is_empty()
                    || old.contains('\0')
                    || new.contains('\0')
                {
                    return Err(fail());
                }
                Ok((old.to_owned(), new.to_owned()))
            })
            .collect::<io::Result<Vec<_>>>()?;
        plans.push(
            prepare(path, false, edits)
                .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?,
        );
    }
    commit(&plans)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    shown(
        plans
            .iter()
            .try_for_each(|plan| plan.report(&mut out))
            .and_then(|()| out.flush()),
    )
}

/// Each file keeps up to three handles open, macOS starts with 256.
fn more_handles() {
    // SAFETY: the pointer is a local structure of the right type.
    unsafe {
        let mut limit = std::mem::zeroed::<libc::rlimit>();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < 10_240 {
            limit.rlim_cur = limit.rlim_max.min(10_240);
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

fn commit(plans: &[Plan]) -> io::Result<()> {
    for plan in plans {
        plan.check()?
    }
    // Everything that can fail for a usual reason comes before the first file changes.
    let mut staged = Vec::new();
    for plan in plans {
        let ready = plan.stage().map_err(|e| {
            let path = plan.path.display();
            io::Error::other(format!("nothing changed, {path}: {e}"))
        })?;
        staged.extend(ready.map(|s| (plan, s)));
    }
    let mut finished = Vec::new();
    for (plan, ready) in staged {
        plan.swap(ready, || Ok(())).map_err(|e| {
            io::Error::other(format!(
                "{}: {e}, already replaced: {finished:?}",
                plan.path.display()
            ))
        })?;
        finished.push(plan.path.display().to_string());
    }
    Ok(())
}

/// A line of the file as it is. A long one starts a little before the first difference.
fn excerpt(line: &str, wanted: &str) -> String {
    if line.len() <= 300 {
        return format!("\n{line}");
    }
    let pairs = line.bytes().zip(wanted.bytes());
    let same = pairs.take_while(|(a, b)| a == b).count();
    let from = line.floor_char_boundary(same.saturating_sub(60));
    let to = line.floor_char_boundary(from + 300);
    let dots = |cut: bool| if cut { "…" } else { "" };
    format!(
        "\n{}{}{} (bytes {from} to {to} of {})",
        dots(from > 0),
        &line[from..to],
        dots(to < line.len()),
        line.len()
    )
}

/// The line that holds the longest start or end of the first line that is searched.
fn closest_part(text: &str, old: &str) -> usize {
    let part = old.lines().find(|l| !l.trim().is_empty()).unwrap_or(old);
    let cuts: Vec<usize> = part.char_indices().map(|(at, _)| at).collect();
    // A shorter start or end is found wherever a longer one is.
    let start = cuts.partition_point(|&at| text.contains(&part[..at]));
    let start = &part[..cuts[..start].last().copied().unwrap_or(0)];
    let end = cuts.partition_point(|&at| !text.contains(&part[at..]));
    let end = cuts.get(end).map_or("", |&at| &part[at..]);
    let best = if end.len() > start.len() { end } else { start };
    let at = text.find(best).unwrap_or(0);
    1 + memchr::memchr_iter(b'\n', &text.as_bytes()[..at]).count()
}

fn closest(text: &str, old: &str) -> usize {
    let target = old
        .lines()
        .find(|s| !s.trim().is_empty())
        .unwrap_or(old)
        .trim();
    let mut best = (0, 1);
    for (i, line) in text.lines().enumerate() {
        let candidate = line.trim();
        let prefix = target
            .bytes()
            .zip(candidate.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = target
            .bytes()
            .rev()
            .zip(candidate.bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let score = (prefix + suffix) * 100 / (target.len().max(candidate.len()) + 1);
        if score > best.0 {
            best = (score, i + 1)
        }
    }
    best.1
}
// fcopyfile may skip metadata that the caller cannot set. Compare the two
// descriptors before publication, including the binary ACL, UID, GID and flags.
fn security(file: &File) -> io::Result<Vec<u32>> {
    let required = libc::ATTR_CMN_OWNERID
        | libc::ATTR_CMN_GRPID
        | libc::ATTR_CMN_ACCESSMASK
        | libc::ATTR_CMN_FLAGS;
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS | required | libc::ATTR_CMN_EXTENDED_SECURITY,
        ..Default::default()
    };
    // A Darwin ACL fits in 4 KiB. Reject a truncated result.
    let mut buf = vec![0u32; 2048];
    // SAFETY: both buffers are initialized, and the kernel gets the byte capacity.
    if unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut attrs).cast(),
            buf.as_mut_ptr().cast(),
            buf.len() * 4,
            libc::FSOPT_REPORT_FULLSIZE,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let n = (buf[0] as usize).div_ceil(4);
    if !(6..=buf.len()).contains(&n) || buf[1] & required != required {
        return Err(io::Error::other("cannot verify access controls"));
    }
    buf.truncate(n);
    Ok(buf)
}

fn xattr(mut get: impl FnMut(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
    let len = get(std::ptr::null_mut(), 0);
    if len < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len as usize)
        .map_err(io::Error::other)?;
    bytes.resize(len as usize, 0);
    if len != 0 && get(bytes.as_mut_ptr(), bytes.len()) != len {
        return Err(io::Error::other("extended attribute changed or unreadable"));
    }
    Ok(bytes)
}

fn metadata_matches(a: &File, b: &File) -> io::Result<bool> {
    if security(a)? != security(b)? {
        return Ok(false);
    }
    // SAFETY: xattr supplies either a null size query or an exact-length buffer.
    let names = |f: &File| xattr(|p, n| unsafe { libc::flistxattr(f.as_raw_fd(), p.cast(), n, 0) });
    let list = names(a)?;
    if list.len() != names(b)?.len() {
        return Ok(false);
    }
    for item in list.split_inclusive(|&byte| byte == 0) {
        let key = std::ffi::CStr::from_bytes_with_nul(item).map_err(io::Error::other)?;
        // SAFETY: key is NUL terminated and the destination is sized by xattr.
        let value = |f: &File| {
            xattr(|p, n| unsafe { libc::fgetxattr(f.as_raw_fd(), key.as_ptr(), p.cast(), n, 0, 0) })
        };
        if value(a)? != value(b)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn copy_metadata(file: &File, ready: &File) -> io::Result<()> {
    ready.try_lock()?;
    let written = ready.metadata()?.modified()?;
    // SAFETY: both descriptors remain open. No data fork is copied.
    if unsafe {
        libc::fcopyfile(
            file.as_raw_fd(),
            ready.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // COPYFILE_METADATA also copied the old mtime. Keep the timestamp of the new bytes.
    ready.set_modified(written)?;
    if !metadata_matches(file, ready)? {
        return Err(io::Error::other("cannot preserve file metadata"));
    }
    Ok(())
}

fn publish(
    directory: &File,
    path: &Path,
    file: &File,
    original: &Metadata,
    text: &str,
    mut tmp: tempfile::NamedTempFile,
    before_commit: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let candidate = tmp.as_file().metadata()?;
    let fd = directory.as_raw_fd();
    let dest = std::ffi::CString::new(path.file_name().unwrap().as_encoded_bytes())?;
    let temp = std::ffi::CString::new(tmp.path().file_name().unwrap().as_encoded_bytes())?;
    let swap = || {
        // SAFETY: both C strings remain valid through this atomic exchange.
        if unsafe { libc::renameatx_np(fd, temp.as_ptr(), fd, dest.as_ptr(), libc::RENAME_SWAP) }
            == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    if !same_file(original, &path.symlink_metadata()?) {
        return Err(io::Error::other("input changed during replacement"));
    }
    before_commit()?;
    swap()?;
    // From now on the scratch name can hold someone else's save. Never let
    // a failed check, failed rollback or an unwinding destructor remove it.
    tmp.disable_cleanup(true);
    let retained = || {
        io::Error::other(format!(
            "input changed during replacement, recover displaced file at {}",
            tmp.path().display()
        ))
    };
    let unchanged = || -> io::Result<bool> {
        let displaced = tmp.path().symlink_metadata()?;
        if !same_version(original, &displaced) {
            return Ok(false);
        }
        const BLOCK: usize = 8192;
        let mut bytes = [0; BLOCK];
        for (i, chunk) in text.as_bytes().chunks(BLOCK).enumerate() {
            file.read_exact_at(&mut bytes[..chunk.len()], (i * BLOCK) as u64)?;
            if &bytes[..chunk.len()] != chunk {
                return Ok(false);
            }
        }
        Ok(metadata_matches(file, tmp.as_file())?
            && same_file(&displaced, &tmp.path().symlink_metadata()?))
    };
    let matched = unchanged().unwrap_or(false);
    if !path
        .symlink_metadata()
        .is_ok_and(|m| same_version(&candidate, &m))
    {
        return Err(retained());
    }
    if !matched {
        swap().map_err(|_| retained())?;
        if !tmp
            .path()
            .symlink_metadata()
            .is_ok_and(|m| same_version(&candidate, &m))
        {
            return Err(retained());
        }
        tmp.close()?;
        return Err(io::Error::other("input changed during replacement"));
    }
    tmp.close()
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
    let result = apply(&path, false, &args, || fs::rename(&new, &path));
    assert!(result.unwrap_err().to_string().contains("changed"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn replace_refuses_hard_links() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("t");
    let alias = dir.path().join("alias");
    let new = dir.path().join("new");
    fs::write(&target, "before").unwrap();
    fs::write(&new, "after").unwrap();
    fs::hard_link(&target, &alias).unwrap();
    let args = [
        "--files".into(),
        alias.clone().into_os_string(),
        new.into_os_string(),
    ];
    assert!(apply(&target, false, &args, || Ok(())).is_err());
    assert_eq!(
        target.metadata().unwrap().ino(),
        alias.metadata().unwrap().ino()
    );
    assert_eq!(fs::read(target).unwrap(), b"before");
}

#[cfg(target_os = "macos")]
#[test]
fn replace_keeps_file_metadata() -> io::Result<()> {
    use std::{
        fs,
        os::{fd::AsRawFd, macos::fs::MetadataExt as _, unix::fs::PermissionsExt},
        process::Command,
    };
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("t");
    let new = dir.path().join("new");
    fs::write(&target, "before")?;
    fs::write(&new, "after")?;
    let source = File::open(&target)?;
    let fd = source.as_raw_fd();
    let mut groups = [0; 64];
    // SAFETY: buffers are valid for the specified lengths and fd stays open.
    unsafe {
        let n = libc::getgroups(groups.len() as _, groups.as_mut_ptr());
        if n > 0
            && let Some(&gid) = groups[..n as usize]
                .iter()
                .find(|&&id| id != libc::getegid())
        {
            assert_eq!(libc::fchown(fd, u32::MAX, gid), 0);
        }
        assert_eq!(libc::fchflags(fd, libc::UF_NODUMP), 0);
        assert_eq!(
            libc::fsetxattr(
                fd,
                c"com.tabl.test".as_ptr(),
                b"sample".as_ptr().cast(),
                6,
                0,
                0
            ),
            0
        );
    }
    source.set_permissions(fs::Permissions::from_mode(0o751))?;
    assert!(
        Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&target)
            .status()?
            .success()
    );
    let acl = || {
        let out = Command::new("/bin/ls")
            .arg("-le")
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success());
        out.stdout
            .splitn(2, |&b| b == b'\n')
            .nth(1)
            .unwrap()
            .to_vec()
    };
    let before_acl = acl();
    assert!(!before_acl.is_empty());
    let fields = |m: Metadata| (m.uid(), m.gid(), m.mode(), m.st_flags());
    let before = fields(source.metadata()?);
    let args = [
        "--files".into(),
        target.clone().into_os_string(),
        new.into_os_string(),
    ];
    apply(&target, false, &args, || Ok(()))?;
    let result = File::open(&target)?;
    assert_eq!(fs::read(&target)?, b"after");
    assert_eq!(fields(result.metadata()?), before);
    assert_eq!(acl(), before_acl);
    let mut attr = [0; 6];
    // SAFETY: the destination holds six bytes and the file remains open.
    assert_eq!(
        unsafe {
            libc::fgetxattr(
                result.as_raw_fd(),
                c"com.tabl.test".as_ptr(),
                attr.as_mut_ptr().cast(),
                attr.len(),
                0,
                0,
            )
        },
        6
    );
    assert_eq!(&attr, b"sample");
    Ok(())
}

#[test]
fn changed_input_rebuilds_make_target() -> io::Result<()> {
    use std::{
        fs,
        process::Command,
        time::{Duration, UNIX_EPOCH},
    };
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input");
    let new = dir.path().join("new");
    let derived = dir.path().join("derived");
    fs::write(
        dir.path().join("Makefile"),
        "derived: input\n\tcp input derived\n",
    )?;
    fs::write(&input, "before")?;
    fs::write(&derived, "before")?;
    fs::write(&new, "edited")?;
    let old = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    File::open(&input)?.set_modified(old)?;
    File::open(&derived)?.set_modified(old + Duration::from_secs(60))?;
    let args = [
        "--files".into(),
        input.clone().into_os_string(),
        new.into_os_string(),
    ];
    apply(&input, false, &args, || Ok(()))?;
    assert_eq!(fs::read(&input)?, b"edited");
    let build = Command::new("/usr/bin/make")
        .current_dir(dir.path())
        .env_remove("MAKEFLAGS")
        .arg("derived")
        .output()?;
    assert!(build.status.success(), "{build:?}");
    assert_eq!(fs::read(derived)?, b"edited", "{build:?}");
    Ok(())
}

#[test]
fn identical_replacement_keeps_the_original_inode() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("t");
    std::fs::write(&path, "unchanged")?;
    File::open(&path)?.set_modified(std::time::UNIX_EPOCH)?;
    let before = path.metadata()?;
    let args = [
        "--files".into(),
        path.clone().into_os_string(),
        path.clone().into_os_string(),
    ];
    apply(&path, false, &args, || Ok(()))?;
    assert_eq!(before.ino(), path.metadata()?.ino());
    assert_eq!(before.modified()?, path.metadata()?.modified()?);

    // Two adjacent rules can move a byte between matches without changing the file.
    let mut pair = Vec::new();
    for (i, word) in ["un", "u", "changed", "nchanged"].iter().enumerate() {
        if i % 2 == 0 {
            pair.push("--files".into());
        }
        let part = dir.path().join(i.to_string());
        std::fs::write(&part, word)?;
        pair.push(part.into_os_string());
    }
    apply(&path, false, &pair, || Ok(()))?;
    let after = path.metadata()?;
    assert_eq!(before.ino(), after.ino());
    assert_eq!(before.modified()?, after.modified()?);
    Ok(())
}

#[test]
fn held_writer_changes_bytes_after_last_check() -> io::Result<()> {
    use std::fs;
    use std::os::unix::fs::FileExt;
    let dir = tempfile::tempdir()?;
    let new = dir.path().join("new");
    fs::write(&new, "replacement")?;
    // A concurrent process launch can briefly retain the preceding inode's lock.
    for (name, value) in [("longer", b"edited".as_slice()), ("same-length", b"new")] {
        let path = dir.path().join(name);
        let args = [
            "--files".into(),
            path.clone().into_os_string(),
            new.clone().into_os_string(),
        ];
        fs::write(&path, "old")?;
        let writer = OpenOptions::new().write(true).open(&path)?;
        let saved = writer.metadata()?.modified()?;
        let result = apply(&path, false, &args, || {
            writer.write_all_at(value, 0)?;
            writer.set_modified(saved)
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            "input changed during replacement"
        );
        assert_eq!(fs::read(&path)?, value);
        assert_eq!(path.metadata()?.ino(), writer.metadata()?.ino());
    }
    Ok(())
}
#[test]
fn randomized_edits_use_original_offsets() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let mut seed = 111u32;
    for i in 0..3000 {
        // A concurrently forked child may still hold the previous inode until exec.
        let p = d.path().join(i.to_string());
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let pad = "λ\r\n".repeat((seed % 11) as usize);
        let before = format!("{pad}<a>{pad}<b>{i}");
        std::fs::write(&p, &before)?;
        let edits = vec![
            ("<b>".into(), pad.clone()),
            ("<a>".into(), format!("<b>{seed}")),
        ];
        let plan = prepare(&p, false, edits)?;
        assert_eq!(plan.changed, format!("{pad}<b>{seed}{pad}{pad}{i}"));
        if i % 100 == 0 {
            plan.commit(|| Ok(()))?;
            assert_eq!(std::fs::read_to_string(&p)?, plan.changed);
        }
        std::fs::remove_file(&p)?;
    }
    Ok(())
}
