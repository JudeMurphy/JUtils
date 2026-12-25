//! Standalone filesystem commands only. Never delegate after changing a path.
use std::{
    ffi::CStr,
    fs,
    io::{self, IsTerminal, Write},
};

fn simple(path: &str) -> bool {
    !path.starts_with('-')
        && path.len() < libc::PATH_MAX as usize
        && !matches!(path.rsplit('/').next(), Some("" | "." | ".."))
}

#[cfg(target_os = "macos")]
fn clone_file(src: &str, dest: &str) -> Option<u8> {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    };

    if !simple(src)
        || !simple(dest)
        || std::env::var_os("COPYFILE_DISABLE").is_some()
        || fs::symlink_metadata(dest).err()?.raw_os_error()? != libc::ENOENT
        || !fs::symlink_metadata(src).ok()?.is_file()
    {
        return None;
    }
    let source = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(src)
        .ok()?;
    // Pin the checked regular file. A path-based clone could clone a replaced directory.
    if !source.metadata().ok()?.is_file() {
        return None;
    }
    let target = CString::new(dest).ok()?;
    // SAFETY: source remains open and target remains NUL-terminated during the call.
    if unsafe { libc::fclonefileat(source.as_raw_fd(), libc::AT_FDCWD, target.as_ptr(), 0) } == 0 {
        return Some(0);
    }
    let error = io::Error::last_os_error();
    // A cross-volume or unsupported clone cannot create a target. Let cp copy it.
    // In particular, never retry EEXIST as a potentially destructive overwrite.
    if matches!(error.raw_os_error(), Some(libc::EXDEV | libc::ENOTSUP)) {
        return None;
    }
    warn("cp", &format!("{dest}: clonefile failed"), error);
    Some(1)
}

fn warn(tool: &str, path: &str, error: io::Error) {
    let mut stderr = io::stderr().lock();
    if let Some(code) = error.raw_os_error() {
        // SAFETY: strerror returns a NUL-terminated string in this single-threaded command.
        let message = unsafe { CStr::from_ptr(libc::strerror(code)) };
        let _ = writeln!(stderr, "{tool}: {path}: {}", message.to_string_lossy());
    } else {
        let _ = writeln!(stderr, "{tool}: {path}: {error}");
    }
}

pub fn run(tool: &str, args: &[&str]) -> Option<u8> {
    // Privileged rm can change file flags, and clone ownership depends on privilege.
    // SAFETY: geteuid has no arguments or failure condition.
    if tool != "mkdir" && unsafe { libc::geteuid() } == 0 {
        return None;
    }
    let (paths, force) = match (tool, args) {
        #[cfg(target_os = "macos")]
        ("cp", ["-c", src, dest]) => return clone_file(src, dest),
        ("mkdir", paths) => (paths, false),
        ("rm", ["-f", paths @ ..]) => (paths, true),
        ("rm", paths) if !io::stdin().is_terminal() => (paths, false),
        _ => return None,
    };
    if paths.is_empty() || !paths.iter().all(|p| simple(p)) {
        return None;
    }
    let mut status = 0;
    for &path in paths {
        let result = if tool == "mkdir" {
            fs::create_dir(path)
        } else {
            fs::symlink_metadata(path).and_then(|meta| {
                if meta.is_dir() {
                    Err(io::Error::other("is a directory"))
                } else {
                    fs::remove_file(path)
                }
            })
        };
        if let Err(error) = result {
            let errno = error.raw_os_error();
            if force && errno == Some(libc::ENOENT) {
                continue;
            }
            let name = if tool == "mkdir" && matches!(errno, Some(libc::ENOENT | libc::ENOTDIR)) {
                match path.rsplit_once('/') {
                    Some((parent, _)) => match parent.trim_end_matches('/') {
                        "" => "/",
                        dir => dir,
                    },
                    None => ".",
                }
            } else {
                path
            };
            warn(tool, name, error);
            status = 1;
        }
    }
    Some(status)
}
