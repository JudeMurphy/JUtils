//! Read-only summary for an explicitly trusted checkout.
use crate::{
    files::privacy::component,
    session_git::{Git, IGNORE_DIRTY, exclusions},
};
use std::io::{self, BufRead, BufReader, Read};

pub fn summary(root: &str) -> io::Result<String> {
    crate::index::validate_root(root)?;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_DIRECTORY)
        .open(root)?;
    let git = Git::new("/usr/bin/git".into());
    let programs = git.programs(root)?;
    let capture = |args: &[&str], paths: bool| -> io::Result<Vec<u8>> {
        let mut cmd = git.quiet(&programs)?;
        cmd.current_dir(root);
        cmd.args(args);
        if paths {
            cmd.arg("--").arg(".").args(exclusions());
        }
        let (status, stdout, stderr) = Git::capture(cmd, Vec::new())?;
        if !status.success() || !stderr.is_empty() {
            return Err(io::Error::other(format!(
                "git {status}: {}",
                String::from_utf8_lossy(&stderr)
            )));
        }
        Ok(stdout)
    };
    let status = capture(
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-renames",
            "--untracked-files=all",
            IGNORE_DIRTY,
        ],
        true,
    )?;
    // Git leaves out private names by their letters. A file that macOS opens under other letters
    // is still in the list, and has a name that is quoted or not ASCII.
    if !status.is_ascii() || status.contains(&b'"') {
        let names = capture(
            &[
                "status",
                "--porcelain",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                IGNORE_DIRTY,
            ],
            true,
        )?;
        let mut rows = names.split(|&b| b == 0).filter_map(|row| row.get(3..));
        if rows.any(|path| path.split(|&b| b == b'/').any(component)) {
            return Err(io::Error::other("a changed file has a private name"));
        }
    }
    let empty = status.starts_with(b"# branch.oid (initial)");
    let mut out = String::from_utf8_lossy(&status).into_owned();
    out.push_str("\nRecent commits\n");
    if !empty {
        out.push_str(&String::from_utf8_lossy(&capture(
            &[
                "log",
                "-5",
                "--no-color",
                "--no-show-signature",
                "--format=%h %s",
            ],
            false,
        )?));
    }
    for cached in [true, false] {
        let (label, more) = if cached {
            ("Staged", "git diff --cached")
        } else {
            ("Unstaged", "git diff")
        };
        out.push_str(&format!("\n{label}\n"));
        let column = if cached { 2 } else { 3 };
        if !status.split(|b| *b == b'\n').any(|row| {
            matches!(row.first(), Some(b'1' | b'2' | b'u')) && row.get(column) != Some(&b'.')
        }) {
            continue;
        }
        let mut cmd = git.quiet(&programs)?;
        cmd.current_dir(root);
        cmd.args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            IGNORE_DIRTY,
        ]);
        if cached {
            cmd.arg("--cached");
        }
        cmd.arg("--").arg(".").args(exclusions());
        let mut child = cmd.spawn()?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut stderr = child.stderr.take().unwrap();
        let result = std::thread::scope(|s| {
            let err = s.spawn(move || {
                let mut b = Vec::new();
                stderr.read_to_end(&mut b).map(|_| b)
            });
            let result = abbreviate(&mut stdout, &mut out, more);
            drop(stdout);
            let status = child.wait()?;
            let err = err.join().map_err(|_| io::Error::other("git stderr"))??;
            result?;
            if !status.success() || !err.is_empty() {
                return Err(io::Error::other(format!(
                    "git {status}: {}",
                    String::from_utf8_lossy(&err)
                )));
            }
            Ok::<_, io::Error>(())
        });
        result?;
    }
    Ok(out)
}

fn abbreviate(mut input: impl BufRead, out: &mut String, more: &str) -> io::Result<()> {
    let mut line = Vec::new();
    let mut shown = 0;
    let mut omitted = false;
    loop {
        line.clear();
        let len = (&mut input).take(16385).read_until(b'\n', &mut line)?;
        if len == 0 {
            break;
        }
        if line.starts_with(b"diff --git ") {
            shown = 0;
            omitted = false;
        }
        if !line.ends_with(b"\n") && len == 16385 {
            input.skip_until(b'\n')?;
        }
        if out.len() + len > 220 * 1024 {
            out.push_str(&format!(
                "… total diff shortened. Run {more} for the rest.\n"
            ));
            io::copy(&mut input, &mut io::sink())?;
            break;
        }
        if shown + len > 16384 {
            if !omitted {
                out.push_str(&format!(
                    "… file diff shortened. Run {more} for the rest.\n"
                ));
                omitted = true;
            }
        } else if !omitted {
            out.push_str(&String::from_utf8_lossy(&line));
            shown += len;
        }
    }
    Ok(())
}
