//! A small argv grammar. Do not allow scripts, output options or stdin.
use crate::files::{self, Outcome};
use std::{
    io::{self, Read, Write},
    os::unix::{io::AsRawFd, process::CommandExt},
    process::{Command, Stdio},
};

fn operands(tool: &str, args: &[&str]) -> Option<(usize, bool)> {
    let (mut hide, mut force, mut list) = (false, false, false);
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
                        hide |= ch == 'h';
                        force |= ch == 'H';
                        list |= matches!(ch, 'l' | 'L');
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
    Some((n, list || !hide && (force || paths.len() > 1)))
}

fn program(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "head" => "/usr/bin/head",
        "tail" => "/usr/bin/tail",
        "wc" => "/usr/bin/wc",
        "grep" => "/usr/bin/grep",
        "cat" => "/bin/cat",
        "sed" => "/usr/bin/sed",
        "ls" => "/bin/ls",
        _ => return None,
    })
}

/// The native command for an approved read. A missing name stays in, the tool reports it.
pub(crate) fn command(tool: &str, args: &[&str]) -> Option<Command> {
    let (n, _) = operands(tool, args)?;
    if args[n..].iter().any(|p| {
        std::fs::metadata(p)
            .is_ok_and(|m| files::on_devfs(&m) != Some(false) || (!m.is_file() && tool != "ls"))
    }) {
        return None;
    }
    let mut cmd = Command::new(program(tool)?);
    cmd.args(args)
        .stdin(Stdio::null())
        .env_remove("GREP_OPTIONS");
    Some(cmd)
}

pub(crate) fn run(tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    if !crate::SESSION {
        let mut cmd = command(tool, args)?;
        return Some(
            out.flush()
                .and_then(|_| cmd.status())
                .map(|s| s.code().unwrap_or(2) as u8),
        );
    }
    let mut cmd = Command::new(program(tool)?);
    let (n, labels) = operands(tool, args)?;
    cmd.stdin(Stdio::null()).env_remove("GREP_OPTIONS");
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
        return Some(capture(cmd, &[], tool, false, out));
    }
    // Data can look exactly like a BSD header. Frame each input ourselves.
    if matches!(tool, "head" | "tail") && args.len() - n > 1 {
        let mut one = args[..n].to_vec();
        for (i, path) in args[n..].iter().enumerate() {
            one.push(path);
            // A refused count prints nothing, so the header waits for the status.
            let mut body = Vec::new();
            match run(tool, &one, &mut body)? {
                Ok(0) => (),
                other => return Some(other),
            }
            one.pop();
            let gap = if i == 0 { "" } else { "\n" };
            if let Err(e) = writeln!(out, "{gap}==> {path} <==").and_then(|_| out.write_all(&body))
            {
                return Some(Err(e));
            }
        }
        return Some(Ok(0));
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
    Some(capture(cmd, &aliases, tool, labels, out))
}
fn capture(
    mut cmd: Command,
    aliases: &[(String, &str)],
    tool: &str,
    labels: bool,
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
            "grep" if labels => Some(0),
            _ => None,
        };
        if let Some(i) = start
            && let Some((alias, name)) = aliases.iter().find(|(a, _)| {
                line[i..].starts_with(a.as_bytes())
                    && matches!(line.get(i + a.len()), None | Some(b':' | b'-' | b'\n'))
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
