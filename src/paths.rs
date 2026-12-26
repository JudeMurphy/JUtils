//! Common path operations for batched repository inspection.
use crate::files::Outcome;
use std::{
    env, fs,
    io::Write,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

pub fn run(tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    run_in(Path::new(""), tool, args, out)
}

pub(crate) fn run_in(cwd: &Path, tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    let (paths, suffix) = match (tool, args) {
        ("pwd", [] | ["-L"] | ["-P"]) => {
            let cwd = env::current_dir().ok()?;
            // The logical path can contain symlinks. Leave PWD validation to pwd.
            if args != ["-P"] && env::var_os("PWD").is_some_and(|p| p != cwd.as_os_str()) {
                return None;
            }
            return Some(
                out.write_all(cwd.as_os_str().as_bytes())
                    .and_then(|()| out.write_all(b"\n"))
                    .map(|_| 0),
            );
        }
        ("readlink", [path] | ["-n", path]) | ("realpath", [path])
            if !path.is_empty() && !path.starts_with('-') =>
        {
            let value = if tool == "readlink" {
                fs::read_link(cwd.join(path)).ok()?
            } else {
                if !Path::new("/bin/realpath").is_file() {
                    return None;
                }
                fs::canonicalize(cwd.join(path)).ok()?
            };
            return Some(out.write_all(value.as_os_str().as_bytes()).and_then(|()| {
                if args.len() == 1 {
                    out.write_all(b"\n")?;
                }
                Ok(0)
            }));
        }
        (
            "stat",
            [
                "-f",
                format @ ("%z" | "%m" | "%i" | "%N" | "%N %z" | "%N %z %m"),
                paths @ ..,
            ],
        ) if !paths.is_empty() => {
            // A missing late operand must delegate before any partial listing.
            let mut result = Vec::new();
            for &path in paths {
                if path.is_empty() || path.starts_with('-') {
                    return None;
                }
                let meta = fs::symlink_metadata(cwd.join(path)).ok()?;
                match *format {
                    "%z" => writeln!(result, "{}", meta.size()),
                    "%m" => writeln!(result, "{}", meta.mtime()),
                    "%i" => writeln!(result, "{}", meta.ino()),
                    "%N" => writeln!(result, "{path}"),
                    "%N %z" => writeln!(result, "{path} {}", meta.size()),
                    _ => writeln!(result, "{path} {} {}", meta.size(), meta.mtime()),
                }
                .ok()?;
            }
            return Some(out.write_all(&result).map(|_| 0));
        }
        ("dirname", paths) | ("basename", ["-a", paths @ ..]) => (paths, ""),
        ("basename", ["-s", suffix, paths @ ..]) => (paths, *suffix),
        ("basename", [_, suffix]) => (&args[..1], *suffix),
        ("basename", [_]) => (args, ""),
        _ => return None,
    };
    if paths.is_empty()
        || suffix.starts_with('-')
        || paths
            .iter()
            .any(|p| p.is_empty() || p.starts_with('-') || p.len() >= libc::PATH_MAX as usize)
    {
        return None;
    }
    for path in paths {
        let trimmed = path.trim_end_matches('/');
        let name = if trimmed.is_empty() {
            "/"
        } else if tool == "dirname" {
            match trimmed.rsplit_once('/') {
                Some((dir, _)) => match dir.trim_end_matches('/') {
                    "" => "/",
                    s => s,
                },
                None => ".",
            }
        } else {
            let base = trimmed.rsplit('/').next()?;
            base.strip_suffix(suffix)
                .filter(|s| !s.is_empty())
                .unwrap_or(base)
        };
        if let Err(e) = writeln!(out, "{name}") {
            return Some(Err(e));
        }
    }
    Some(Ok(0))
}
