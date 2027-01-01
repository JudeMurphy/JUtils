//! `jutils grep --block`: each hit with its function, or the lines around it. Always capped.
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::File,
    io::{self, Read, Seek, Write},
    process::{Command, ExitCode, Stdio},
};

const LINES: usize = 400;
const HITS: usize = 100;
const FUNCTION: usize = 120;
const AROUND: usize = 15;
const USAGE: &str = "expected grep [-nFEiw] --block TEXT FILE ...";

/// None when the arguments do not ask for blocks.
pub fn command(args: &[OsString]) -> Option<ExitCode> {
    if !args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--block")
    {
        return None;
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    let words: Option<Vec<_>> = args.iter().map(|a| a.to_str()).collect();
    let code = words
        .ok_or_else(|| io::Error::other(USAGE))
        .and_then(|words| run(&words, &mut out))
        .and_then(|code| out.flush().map(|()| code));
    Some(match code {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("jutils grep --block: {e}");
            ExitCode::from(2)
        }
    })
}

/// The answer for these arguments, which ask for blocks.
pub fn run(mut words: &[&str], out: &mut impl Write) -> io::Result<u8> {
    let usage = || io::Error::other(USAGE);
    let mut flags = Vec::new();
    while let [first, rest @ ..] = words
        && first.starts_with('-')
    {
        words = rest;
        match first.strip_prefix('-').unwrap_or_default() {
            "-" => break,
            "-block" => (),
            letters if !letters.is_empty() && letters.chars().all(|c| "nFEiw".contains(c)) => {
                flags.push(*first)
            }
            _ => return Err(usage()),
        }
    }
    let (text, files) = words
        .split_first()
        .filter(|(t, files)| !t.is_empty() && !files.is_empty())
        .ok_or_else(usage)?;
    let (mut left, mut rest, mut found, mut failed) = (LINES, Vec::new(), false, false);
    for (i, path) in files.iter().enumerate() {
        if files[..i].contains(path) {
            continue;
        }
        match one(path, text, &flags, &mut left, &mut rest, out) {
            Ok(hit) => found |= hit,
            Err(e) => {
                out.flush()?;
                eprintln!("grep: {path}: {e}");
                failed = true;
            }
        }
    }
    if !rest.is_empty() {
        writeln!(
            out,
            "… {LINES} line limit reached, {} hits without their block:",
            rest.len()
        )?;
        for line in rest.iter().take(HITS) {
            out.write_all(line)?;
        }
        if rest.len() > HITS {
            writeln!(out, "… {} more hits", rest.len() - HITS)?;
        }
    }
    Ok(if failed { 2 } else { u8::from(!found) })
}

fn one(
    path: &str,
    text: &str,
    flags: &[&str],
    left: &mut usize,
    rest: &mut Vec<Vec<u8>>,
    out: &mut impl Write,
) -> io::Result<bool> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > 64 << 20 {
        return Err(io::Error::other("expected a regular file up to 64 MiB"));
    }
    // One open file for the search and the text, so the line numbers belong together.
    let found = Command::new("/usr/bin/grep")
        .env_remove("GREP_OPTIONS")
        .arg("-n")
        .args(flags)
        .args(["-e", text])
        .stdin(file.try_clone()?)
        .stderr(Stdio::piped())
        .output()?;
    if !matches!(found.status.code(), Some(0 | 1)) {
        return Err(io::Error::other(
            String::from_utf8_lossy(&found.stderr).trim().to_owned(),
        ));
    }
    let hits: Option<BTreeSet<usize>> = found
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| {
            std::str::from_utf8(l.split(|b| *b == b':').next()?)
                .ok()?
                .parse()
                .ok()
        })
        .collect();
    let Some(hits) = hits else {
        return Err(io::Error::other("binary file matches"));
    };
    if hits.is_empty() {
        return Ok(false);
    }
    file.rewind()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    let mut lines: Vec<_> = data.split(|b| *b == b'\n').collect();
    if data.ends_with(b"\n") {
        lines.pop();
    }
    let symbols = crate::symbols::supported(path)
        .then(|| crate::symbols::parse(path, &data).ok())
        .flatten();
    let line = |n: usize, mark: char| -> Vec<u8> {
        let mut row = format!("{path}{mark}{n}{mark}").into_bytes();
        row.extend_from_slice(lines[n - 1]);
        row.push(b'\n');
        row
    };
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for &hit in hits.iter().filter(|h| **h <= lines.len()) {
        let (a, b) = symbols
            .as_ref()
            .and_then(|s| s.function_around(hit))
            .filter(|(a, b)| b - a < FUNCTION)
            .unwrap_or((hit.saturating_sub(AROUND).max(1), hit + AROUND));
        let b = b.min(lines.len());
        blocks.push((a, b));
    }
    // An outer function can start before the inner ones already found.
    blocks.sort_unstable();
    blocks.dedup_by(|next, last| {
        let joins = next.0 <= last.1 + 1;
        if joins {
            last.1 = last.1.max(next.1);
        }
        joins
    });
    let mut shown = 0;
    for (a, b) in blocks {
        // The last block that fits in part is cut at the limit, its later hits are listed.
        let end = b.min(a + *left - usize::from(*left > 0));
        if *left == 0 {
            break;
        }
        if *left < LINES {
            out.write_all(b"--\n")?;
        }
        for n in a..=end {
            out.write_all(&line(n, if hits.contains(&n) { ':' } else { '-' }))?;
        }
        *left -= end + 1 - a;
        shown = end;
    }
    rest.extend(
        hits.range(shown + 1..)
            .filter(|h| **h <= lines.len())
            .map(|&h| line(h, ':')),
    );
    Ok(true)
}
