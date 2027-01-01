//! A small argv grammar. Do not allow scripts, output options or stdin.
use crate::files::{self, Outcome};
use std::{
    io::{self, Read, Write},
    os::unix::{io::AsRawFd, process::CommandExt},
    process::{Command, Stdio},
};

#[derive(Default)]
struct Parsed<'a> {
    /// Options, then a pattern or script.
    head: Vec<&'a str>,
    paths: Vec<&'a str>,
    labels: bool,
}

/// The words of sed before its files: options and scripts. An error is the word that does more than
/// choose lines.
pub(crate) fn script<'a>(args: &[&'a str]) -> Result<usize, &'a str> {
    let (mut n, mut found) = (0, false);
    while let Some(&word) = args.get(n)
        && let Some(flags) = word.strip_prefix('-')
    {
        let letters = flags.strip_suffix('e').unwrap_or(flags);
        if flags.is_empty() || !letters.chars().all(|c| "nE".contains(c)) {
            return Err(word);
        }
        n += 1;
        if flags.ends_with('e') {
            let text = args.get(n).ok_or(word)?;
            chooses_lines(text).ok_or(*text)?;
            found = true;
            n += 1;
        }
    }
    if !found {
        let text = args.get(n).ok_or("")?;
        chooses_lines(text).ok_or(*text)?;
        n += 1;
    }
    Ok(n)
}

/// Only addresses with `p`, `d`, `q` or `=`, also in braces. Other commands can write a file (`w`,
/// `s///w`), read one (`r`) or run for ever (`b`). Where the end of an expression could be read in
/// two ways, the script is refused.
fn chooses_lines(script: &str) -> Option<()> {
    let blank = [' ', '\t'];
    let gap = [' ', '\t', ';', '\n'];
    let mut rest = script.trim_start_matches(gap);
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        rest = after_address(rest)?.trim_start_matches(blank);
        if let Some(second) = rest.strip_prefix(',') {
            rest = after_address(second.trim_start_matches(blank))?;
        }
        rest = rest.trim_start_matches([' ', '\t', '!']);
        let command = rest.chars().next().filter(|c| "pdq={}".contains(*c))?;
        rest = rest[1..].trim_start_matches(blank);
        if command != '{' && !rest.is_empty() && !rest.starts_with([';', '\n', '}']) {
            return None;
        }
        rest = rest.trim_start_matches(gap);
    }
    Some(())
}

/// What follows one address of sed. Without an address that is everything.
fn after_address(text: &str) -> Option<&str> {
    let Some(pattern) = text.strip_prefix('/') else {
        let number = text.strip_prefix(['$', '+']).unwrap_or(text);
        return Some(number.trim_start_matches(|c: char| c.is_ascii_digit()));
    };
    let mut at = 0;
    loop {
        let next = pattern[at..].chars().next()?;
        at += next.len_utf8();
        match next {
            '/' => return Some(pattern[at..].strip_prefix('I').unwrap_or(&pattern[at..])),
            '\n' => return None,
            '\\' => {
                let after = pattern[at..].chars().next().filter(|c| *c != '\n')?;
                at += after.len_utf8();
            }
            '[' => {
                let inside = &pattern[at..];
                let mut end = usize::from(inside.starts_with('^'));
                end += usize::from(inside[end..].starts_with(']'));
                // `[:alpha:]` has a bracket of its own.
                while let Some(class) = inside[end..].find("[:")
                    && inside[end..].find(']').is_some_and(|close| class < close)
                {
                    end += class + inside[end + class..].find(":]")? + 2;
                }
                end += inside[end..].find(']')?;
                let doubtful = |c| matches!(c, '/' | '\\' | '\n');
                if inside[..end].contains(doubtful)
                    || inside[..end].contains("[.")
                    || inside[..end].contains("[=")
                {
                    return None;
                }
                at += end + 1;
            }
            _ => (),
        }
    }
}

/// An error is the word that is not approved, or nothing when one is missing.
fn operands<'a>(tool: &str, args: &[&'a str]) -> Result<Parsed<'a>, &'a str> {
    let (mut hide, mut force, mut list) = (false, false, false);
    let mut recursive = false;
    // macOS grep also takes options after the pattern and the files.
    let mut plain = Vec::new();
    let mut head = Vec::new();
    let mut n = 0;
    let mut pattern = false;
    if tool == "sed" {
        n = script(args)?;
        head.extend(&args[..n]);
    }
    while let Some(&word) = args.get(n) {
        if !word.starts_with('-') {
            if tool != "grep" {
                break;
            }
            plain.push(word);
            n += 1;
            continue;
        }
        if !plain.is_empty() && std::env::var_os("POSIXLY_CORRECT").is_some() {
            return Err(word);
        }
        let start = n;
        n += 1;
        if word == "--" {
            head.push(word);
            break;
        }
        let flags = &word[1..];
        if flags.is_empty() {
            return Err(word);
        }
        // These options make sense only for a tree, and workers never walk one.
        if tool == "grep" && !crate::SESSION && flags.starts_with('-') {
            let (name, value) = flags.split_once('=').ok_or(word)?;
            if !matches!(
                (name, value),
                ("-include" | "-exclude" | "-exclude-dir", _) | ("-color" | "-colour", "never")
            ) {
                return Err(word);
            }
            head.push(word);
            continue;
        }
        match tool {
            "head" | "tail" => {
                let count = if let Some(num) = flags.strip_prefix(['n', 'c']) {
                    if num.is_empty() {
                        n += 1;
                        *args.get(n - 1).ok_or(word)?
                    } else {
                        num
                    }
                } else {
                    flags
                };
                let count = count.trim_start_matches(['+', '-']);
                count.parse::<u64>().map_err(|_| word)?;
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
                    if matches!(ch, 'r' | 'R') && !crate::SESSION {
                        recursive = true;
                        continue;
                    }
                    if "ABCm".contains(ch) {
                        let count = if chars.as_str().is_empty() {
                            n += 1;
                            *args.get(n - 1).ok_or(word)?
                        } else {
                            chars.as_str()
                        };
                        count.parse::<usize>().map_err(|_| word)?;
                        break;
                    }
                    if ch == 'e' {
                        if chars.as_str().is_empty() {
                            n += 1;
                            args.get(n - 1).ok_or(word)?;
                        }
                        pattern = true;
                        break;
                    }
                    return Err(word);
                }
            }
            "wc" if flags.chars().all(|c| "clwm".contains(c)) => (),
            "cat" if flags.chars().all(|c| "benstuv".contains(c)) => (),
            "ls" if flags.chars().all(|c| {
                "1AaBbcCdeFfGghiklmnopqrsSTtUuwx@%".contains(c)
                    // A worker shows no private name, which it cannot check in a whole tree.
                    || !crate::SESSION && "RHLPO".contains(c)
            }) => {}
            "stat" if !crate::SESSION && matches!(flags, "f" | "Lf") => {
                n += 1;
                args.get(n - 1).ok_or(word)?;
            }
            "stat" if !crate::SESSION && flags.starts_with('f') => (),
            _ => return Err(word),
        }
        head.extend(&args[start..n]);
    }
    let mut paths = plain;
    paths.extend(&args[n..]);
    if tool == "grep" && !pattern {
        if paths.is_empty() {
            return Err("");
        }
        head.push(paths.remove(0));
    }
    if recursive && paths.is_empty() {
        paths.push(".");
    }
    if paths.is_empty() && tool != "ls" {
        return Err("");
    }
    if let Some(name) = paths
        .iter()
        .find(|p| p.starts_with(['-', '+']) || p.is_empty())
    {
        return Err(name);
    }
    Ok(Parsed {
        labels: list || !hide && (force || paths.len() > 1),
        head,
        paths,
    })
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
        "stat" => "/usr/bin/stat",
        _ => return None,
    })
}

/// Only folders and tests that read. `-exec`, `-delete` and `-fprint` are no such tests.
fn find<'a>(args: &[&'a str]) -> Result<Command, &'a str> {
    let mut rest = args;
    while let ["-H" | "-L" | "-P" | "-E" | "-s" | "-x", tail @ ..] = rest {
        rest = tail;
    }
    let count = rest
        .iter()
        .take_while(|word| !word.starts_with('-') && !matches!(**word, "(" | "!"))
        .count();
    let (paths, mut tests) = rest.split_at(count);
    if paths.is_empty() {
        return Err(tests.first().copied().unwrap_or_default());
    }
    if let Some(name) = special(paths, false) {
        return Err(name);
    }
    while let [word, tail @ ..] = tests {
        tests = match *word {
            "(" | ")" | "!" | "-not" | "-a" | "-and" | "-o" | "-or" | "-print" | "-print0"
            | "-prune" | "-empty" | "-depth" | "-ls" => tail,
            "-name" | "-iname" | "-path" | "-ipath" | "-type" | "-maxdepth" | "-mindepth"
            | "-size" | "-mtime" | "-mmin" | "-newer" => tail.get(1..).ok_or(*word)?,
            _ => return Err(word),
        };
    }
    let mut cmd = Command::new("/usr/bin/find");
    cmd.args(args).stdin(Stdio::null());
    Ok(cmd)
}

/// The first name that is neither a file nor a folder. A read of it could wait for ever. Each tool
/// says itself what it cannot do with a folder or a missing name.
pub(crate) fn special<'a>(paths: &[&'a str], opened: bool) -> Option<&'a str> {
    let special = |m: std::fs::Metadata| {
        files::on_devfs(&m) != Some(false) || opened && !m.is_file() && !m.is_dir()
    };
    let mut paths = paths.iter();
    paths
        .find(|p| std::fs::metadata(p).is_ok_and(special))
        .copied()
}

/// The native command for an approved read, or the word that is not approved.
pub(crate) fn command<'a>(tool: &'a str, args: &[&'a str]) -> Result<Command, &'a str> {
    if tool == "find" {
        return find(args);
    }
    let program = program(tool).ok_or(tool)?;
    let read = operands(tool, args)?;
    if let Some(name) = special(&read.paths, !matches!(tool, "ls" | "stat")) {
        return Err(name);
    }
    let mut cmd = Command::new(program);
    cmd.args(read.head)
        .args(read.paths)
        .stdin(Stdio::null())
        .env_remove("GREP_OPTIONS");
    Ok(cmd)
}

/// Whatever this takes for an expression, sed must not take for a command.
#[test]
fn a_script_that_only_chooses_lines_writes_no_file() {
    // JUTILS_CASES=2000000 for the long search.
    let cases: usize = std::env::var("JUTILS_CASES").map_or(20_000, |v| v.parse().unwrap());
    let mut seed = std::env::var("JUTILS_SEED").map_or(5u64, |v| v.parse().unwrap());
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let parts = "/|/|/|/|[|]|^|\\|:|.|=|;|;|,|p|p|p;|d|q|{|}|!|w out|w out/|I|$|+|1|2,|a|b| |\n|[:|:]|[.|.]|[=|=]|n|s|]/|/p;|\u{e9}|#"
        .split('|');
    let parts: Vec<_> = parts.collect();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("in"), "a\nw out\n]b/\n\n").unwrap();
    let mut taken = 0;
    for _ in 0..cases {
        let mut script = String::from(["", "/", "/[", "1,/"][pick(4)]);
        for _ in 0..1 + pick(14) {
            script += parts[pick(parts.len())];
        }
        script += ["", "p", "/p"][pick(3)];
        if chooses_lines(&script).is_none() {
            continue;
        }
        // Without `w` there is nothing to find out.
        if !script.contains('w') {
            continue;
        }
        taken += 1;
        let locale = ["C", "en_US.UTF-8"][pick(2)];
        let done = Command::new("/usr/bin/sed")
            .current_dir(dir.path())
            .env("LC_ALL", locale)
            .args([["-n", "-nE"][pick(2)], &script, "in"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let names = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(names, 1, "{locale} {script:?} {done:?}");
    }
    assert!(taken > cases / 1000, "{taken}");
    for script in [
        "",
        ";",
        "w out",
        "/a/w out",
        "s/a/b/",
        "/a/p;w out",
        "r in",
        "b",
        "/a",
        "/[a/p",
        "\\,a,p",
        "/a/,p w",
    ] {
        assert!(chooses_lines(script).is_none(), "{script:?}");
    }
}

pub(crate) fn run(tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    if !crate::SESSION {
        let mut cmd = command(tool, args).ok()?;
        return Some(
            out.flush()
                .and_then(|_| cmd.status())
                .map(|s| s.code().unwrap_or(2) as u8),
        );
    }
    let mut cmd = Command::new(program(tool)?);
    let Parsed {
        head,
        paths,
        labels,
        ..
    } = operands(tool, args).ok()?;
    cmd.stdin(Stdio::null()).env_remove("GREP_OPTIONS");
    // Workers pass only pre-opened physical inputs. No request path reaches the native parser.
    if tool == "ls" {
        use std::os::unix::fs::OpenOptionsExt;
        let path = match &paths[..] {
            [] => ".",
            [p] => *p,
            _ => return None,
        };
        if files::privacy::private(path) {
            return None;
        }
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
        // Native ls cannot exclude private entries. Check the visible names before delegation.
        if !head.iter().any(|flag| flag.contains('d')) {
            let show = if head.iter().any(|flag| flag.contains(['a', 'A'])) {
                "-A"
            } else {
                "-1"
            };
            if !matches!(
                files::run("ls", &[show, path], true, &mut io::sink()),
                Some(Ok(0))
            ) {
                return None;
            }
        }
        cmd.args(&head);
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
        // The child sits inside the folder, so `-d` names it with a dot there.
        if path == "." || !head.iter().any(|flags| flags.contains('d')) {
            return Some(capture(cmd, &[], tool, false, out));
        }
        if !path.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let mut row = Vec::new();
        let code = match capture(cmd, &[], tool, false, &mut row) {
            Ok(code) => code,
            Err(e) => return Some(Err(e)),
        };
        let (start, end) = ["./\n", ".\n"]
            .iter()
            .find_map(|end| Some((row.strip_suffix(end.as_bytes())?, &end[1..])))?;
        let written = out
            .write_all(start)
            .and_then(|()| write!(out, "{path}{end}"));
        return Some(written.map(|()| code));
    }
    // Data can look exactly like a BSD header. Frame each input ourselves.
    if matches!(tool, "head" | "tail") && paths.len() > 1 {
        let mut one = head;
        for (i, path) in paths.iter().enumerate() {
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
    cmd.args(&head);
    for path in paths {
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
        // The one line about a file that is no text.
        if tool == "grep"
            && let Some(alias) = line
                .strip_prefix(b"Binary file ")
                .and_then(|rest| rest.strip_suffix(b" matches\n"))
            && let Some((_, name)) = aliases.iter().find(|(a, _)| a.as_bytes() == alias)
        {
            writeln!(out, "Binary file {name} matches")?;
            continue;
        }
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
