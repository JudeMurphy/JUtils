//! A small argv grammar. Do not allow scripts, output options or stdin.
use crate::files::{self, Outcome};
use std::{
    io::{self, Read, Write},
    os::unix::{io::AsRawFd, process::CommandExt},
    process::{Command, Stdio},
};

fn operands(tool: &str, args: &[&str]) -> Option<usize> {
    let mut n = 0;
    let mut pattern = false;
    while let Some(&word) = args.get(n) {
        if !word.starts_with('-') {
            break;
        }
        n += 1;
        if word == "--" {
            break;
        }
        let flags = word.strip_prefix('-')?;
        if flags.is_empty() {
            return None;
        }
        match tool {
            "head" | "tail" => {
                let count = if let Some(num) = flags.strip_prefix(['n', 'c']) {
                    if num.is_empty() {
                        n += 1;
                        *args.get(n - 1)?
                    } else {
                        num
                    }
                } else {
                    flags
                };
                count.trim_start_matches(['+', '-']).parse::<u64>().ok()?;
            }
            "grep" => {
                let mut chars = flags.chars();
                while let Some(ch) = chars.next() {
                    if "aEFGHIiLlnqsvwxcobhu".contains(ch) {
                        continue;
                    }
                    if "ABCm".contains(ch) {
                        let count = if chars.as_str().is_empty() {
                            n += 1;
                            *args.get(n - 1)?
                        } else {
                            chars.as_str()
                        };
                        count.parse::<usize>().ok()?;
                        break;
                    }
                    if ch == 'e' {
                        if chars.as_str().is_empty() {
                            n += 1;
                            args.get(n - 1)?;
                        }
                        pattern = true;
                        break;
                    }
                    return None;
                }
            }
            "wc" if flags.chars().all(|c| "clwm".contains(c)) => (),
            "cat" if flags.chars().all(|c| "benstuv".contains(c)) => (),
            "ls" if flags
                .chars()
                .all(|c| "1AaBbcCdeFfGghiklmnopqrsSTtUuwx@%".contains(c)) =>
            {
                ()
            }
            "sed" if word == "-n" => {
                let mut script = false;
                loop {
                    let e = args.get(n) == Some(&"-e");
                    if e {
                        n += 1
                    } else if script {
                        break;
                    }
                    for range in args.get(n)?.split(';') {
                        if !matches!(range, "$p" | "$=") {
                            if let Some(start) = range.strip_suffix(",$p") {
                                files::number(start)?;
                            } else {
                                files::sed_range(range)?;
                            }
                        }
                    }
                    script = true;
                    n += 1;
                    if !e {
                        break;
                    }
                }
                pattern = true;
                break;
            }
            _ => return None,
        }
    }
    if tool == "grep" && !pattern {
        n += 1
    }
    if tool == "sed" && !pattern {
        return None;
    }
    let paths = args.get(n..)?;
    if paths.is_empty() && tool != "ls"
        || paths
            .iter()
            .any(|p| p.starts_with(['-', '+']) || p.is_empty())
    {
        return None;
    }
    Some(n)
}

pub(crate) fn run(tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    let program = match tool {
        "head" => "/usr/bin/head",
        "tail" => "/usr/bin/tail",
        "wc" => "/usr/bin/wc",
        "grep" => "/usr/bin/grep",
        "cat" => "/bin/cat",
        "sed" => "/usr/bin/sed",
        "ls" => "/bin/ls",
        _ => return None,
    };
    let n = operands(tool, args)?;
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).env_remove("GREP_OPTIONS");
    if !crate::SESSION {
        if args[n..].iter().any(|p| {
            std::fs::metadata(p).map_or(true, |m| {
                files::on_devfs(&m) != Some(false) || (!m.is_file() && tool != "ls")
            })
        }) {
            return None;
        }
        return Some(
            out.flush()
                .and_then(|_| cmd.args(args).status())
                .map(|s| s.code().unwrap_or(2) as u8),
        );
    }
    // Workers pass only pre-opened physical inputs. No request path reaches the native parser.
    if tool == "ls" {
        use std::os::unix::fs::OpenOptionsExt;
        let path = match &args[n..] {
            [] => ".",
            [p] => *p,
            _ => return None,
        };
        if path != "."
            && path
                .split('/')
                .any(|part| matches!(part, "" | ".." | "." | ".git"))
        {
            return None;
        }
        let dir = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
            .open(path)
            .ok()?;
        cmd.args(&args[..n]);
        // SAFETY: change directory only in the child to its validated descriptor.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fchdir(dir.as_raw_fd()) == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
        }
        return Some(capture(cmd, &[], tool, args, n, out));
    }
    let mut files = Vec::new();
    let mut aliases = Vec::new();
    cmd.args(&args[..n]);
    for &path in &args[n..] {
        let f = files::regular(path)?;
        if f.metadata().ok()?.len() > 32 << 20 {
            return None;
        }
        let alias = format!("/dev/fd/{}", f.as_raw_fd());
        cmd.arg(&alias);
        aliases.push((alias, path));
        files.push(f);
    }

    // SAFETY: the child only clears close-on-exec on the validated files.
    unsafe {
        cmd.pre_exec(move || {
            for f in &files {
                if libc::fcntl(f.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Some(capture(cmd, &aliases, tool, args, n, out))
}
fn capture(
    mut cmd: Command,
    aliases: &[(String, &str)],
    tool: &str,
    args: &[&str],
    n: usize,
    out: &mut impl Write,
) -> io::Result<u8> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut buf = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take((REPLY + 1) as u64)
        .read_to_end(&mut buf);
    let status = child.wait()?;
    read?;
    if buf.len() > REPLY {
        return Err(io::Error::other("read exceeds reply budget"));
    }
    for line in buf.split_inclusive(|&c| c == b'\n') {
        let start = match tool {
            "wc" => line.iter().position(|&b| b == b'/'),
            "grep"
                if args[n..].len() > 1
                    || args[..n]
                        .iter()
                        .any(|s| s.starts_with('-') && s.contains('H')) =>
            {
                Some(0)
            }
            "grep"
                if args[..n]
                    .iter()
                    .any(|s| s.starts_with('-') && (s.contains('l') || s.contains('L'))) =>
            {
                Some(0)
            }
            "head" | "tail" if line.starts_with(b"==> ") && aliases.len() > 1 => Some(4),
            _ => None,
        };
        if let Some(i) = start
            && let Some((alias, name)) = aliases.iter().find(|(a, _)| {
                line[i..].starts_with(a.as_bytes())
                    && !line.get(i + a.len()).is_some_and(u8::is_ascii_digit)
            })
        {
            out.write_all(&line[..i])?;
            out.write_all(name.as_bytes())?;
            out.write_all(&line[i + alias.len()..])?
        } else {
            out.write_all(line)?
        }
    }
    Ok(status.code().unwrap_or(2) as u8)
}
const REPLY: usize = 256 << 10;
