use crate::records;
use memchr::memchr_iter;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsFd;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
};

pub type Outcome = Option<io::Result<u8>>;
const BLOCK: usize = 128 * 1024;

pub fn regular(path: &str) -> Option<File> {
    if path.starts_with(['-', '+'])
        || path.starts_with("/dev/")
        || !fs::metadata(path).ok()?.is_file()
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let output = File::from(io::stdout().as_fd().try_clone_to_owned().ok()?)
        .metadata()
        .ok()?;
    if (meta.dev(), meta.ino()) == (output.dev(), output.ino()) {
        return None;
    }
    Some(file)
}

pub fn number(s: &str) -> Option<usize> {
    if !s.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = s.parse().ok()?;
    (1..=i32::MAX as usize).contains(&n).then_some(n)
}

pub fn run(tool: &str, args: &[&str], c: bool, out: &mut impl Write) -> Outcome {
    match (tool, args) {
        ("ls", [flags @ ("-1" | "-1A" | "-A1"), path])
            if c && [
                "CLICOLOR",
                "CLICOLOR_FORCE",
                "LSCOLORS",
                "LS_COLORS",
                "BLOCKSIZE",
            ]
            .iter()
            .all(|k| env::var_os(k).is_none()) =>
        {
            directory(path, true, flags.contains('A'), out)
        }
        (
            "find",
            [path, "-maxdepth", "1", "-type", "f", "-print"]
            | [path, "-maxdepth", "1", "-type", "f"],
        ) if c => directory(path, false, true, out),
        ("tr", ["a-z", "A-Z"] | ["A-Z", "a-z"])
            if c && fs::metadata("/dev/fd/0").ok()?.is_file() =>
        {
            Some(
                blocks(io::stdin().lock(), |buf| {
                    if args[0] == "a-z" {
                        buf.make_ascii_uppercase();
                    } else {
                        buf.make_ascii_lowercase();
                    }
                    out.write_all(buf)
                })
                .map(|_| 0),
            )
        }
        ("tr", [from, to])
            if c && literal(from) && literal(to) && fs::metadata("/dev/fd/0").ok()?.is_file() =>
        {
            let (a, b) = (from.as_bytes()[0], to.as_bytes()[0]);
            Some(
                blocks(io::stdin().lock(), |buf| {
                    // Fixed-size groups let LLVM vectorize the conditional stores.
                    let (lanes, rest) = buf.as_chunks_mut::<64>();
                    let translate = |x| if x == a { b } else { x };
                    for lane in lanes {
                        *lane = lane.map(translate);
                    }
                    for x in rest {
                        *x = translate(*x);
                    }
                    out.write_all(buf)
                })
                .map(|_| 0),
            )
        }
        ("cat", ["-n", path]) => {
            let mut n = 0u64;
            let mut start = true;
            Some(
                blocks(regular(path)?, |buf| {
                    for row in records::split(buf) {
                        if start {
                            n += 1;
                            write!(out, "{n:6}\t")?;
                        }
                        out.write_all(row)?;
                        start = row.ends_with(b"\n");
                    }
                    Ok(())
                })
                .map(|_| 0),
            )
        }
        ("cat", [path]) => Some(io::copy(&mut regular(path)?, out).map(|_| 0)),
        ("wc", [path]) if c && !path.starts_with('-') => {
            Some(count(regular(path)?, "-lwc", Some(path), out))
        }
        ("wc", ["-w", path]) if c => Some(count(regular(path)?, "-w", Some(path), out)),
        ("wc", [flag @ ("-l" | "-c" | "-lc" | "-cl"), path]) => {
            let file = regular(path)?;
            if *flag == "-c" {
                let bytes = file.metadata().ok()?.len();
                return Some(writeln!(out, " {bytes:7} {path}").map(|_| 0));
            }
            Some(count(file, flag, Some(path), out))
        }
        ("wc", ["-l"]) if fs::metadata("/dev/fd/0").ok()?.is_file() => {
            Some(count(io::stdin().lock(), "-l", None, out))
        }
        ("head" | "tail", [path]) => Some(lines(&mut regular(path)?, tool == "tail", 1, 10, out)),
        ("head" | "tail", ["-n", n, path]) => Some(lines(
            &mut regular(path)?,
            tool == "tail",
            1,
            number(n)?,
            out,
        )),
        ("sed", ["-n", range, path]) if c => {
            let (start, end) = range.strip_suffix('p')?.split_once(',')?;
            let (start, end) = (number(start)?, number(end)?);
            if start > end {
                return None;
            }
            let mut f = regular(path)?;
            Some(lines(&mut f, false, start, end, out).and_then(|_| {
                // BSD sed still reads past the selected range and can encounter errors.
                blocks(f, |_| Ok(())).map(|_| 0)
            }))
        }
        _ if c => records::run(tool, args, out),
        _ => None,
    }
}

fn literal(s: &str) -> bool {
    s.len() == 1 && !matches!(s, "-" | "[" | "\\")
}

pub fn blocks(
    mut input: impl Read,
    mut consume: impl FnMut(&mut [u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut buf = [0; BLOCK];
    loop {
        match input.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => consume(&mut buf[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn count(input: impl Read, flag: &str, path: Option<&str>, out: &mut impl Write) -> io::Result<u8> {
    let mut n = 0u64;
    let mut bytes = 0u64;
    let mut words = 0u64;
    let count_words = flag.contains('w');
    let mut prev_space = true;
    let space = |x: u8| x == b' ' || x.wrapping_sub(b'\t') < 5;
    blocks(input, |buf| {
        bytes += buf.len() as u64;
        if flag != "-w" {
            n += memchr_iter(b'\n', buf).count() as u64;
        }
        if count_words {
            words += u64::from(prev_space && !space(buf[0]));
            words += buf
                .windows(2)
                .filter(|p| space(p[0]) & !space(p[1]))
                .count() as u64;
            prev_space = space(buf[buf.len() - 1]);
        }
        Ok(())
    })?;
    if flag != "-w" {
        write!(out, " {n:7}")?;
    }
    if count_words {
        write!(out, " {words:7}")?;
    }
    if flag.contains('c') {
        write!(out, " {bytes:7}")?;
    }
    if let Some(path) = path {
        write!(out, " {path}")?;
    }
    writeln!(out)?;
    Ok(0)
}

fn lines(
    f: &mut File,
    tail: bool,
    start: usize,
    mut end: usize,
    out: &mut impl Write,
) -> io::Result<u8> {
    let mut buf = [0; BLOCK];
    if tail {
        let len = f.seek(SeekFrom::End(0))?;
        let mut pos = len;
        while pos > 0 {
            let n = pos.min(BLOCK as u64) as usize;
            pos -= n as u64;
            f.seek(SeekFrom::Start(pos))?;
            f.read_exact(&mut buf[..n])?;
            if pos + n as u64 == len && buf[n - 1] == b'\n' {
                end += 1;
            }
            // Count whole blocks in bulk, then locate the exact boundary in one block.
            let breaks = memchr_iter(b'\n', &buf[..n]);
            if end > 128 {
                let count = breaks.clone().count();
                if count < end {
                    end -= count;
                    continue;
                }
            }
            for i in breaks.rev() {
                end -= 1;
                if end == 0 {
                    out.write_all(&buf[i + 1..n])?;
                    io::copy(f, out)?;
                    return Ok(0);
                }
            }
        }
        f.seek(SeekFrom::Start(pos))?;
        io::copy(f, out)?;
    } else {
        let mut line = 1;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            // Only blocks straddling a range boundary need individual offsets.
            if end - line >= 128 {
                let after = line + memchr_iter(b'\n', &buf[..n]).count();
                if after < start || (line >= start && after <= end) {
                    if line >= start {
                        out.write_all(&buf[..n])?;
                    }
                    line = after;
                    continue;
                }
            }
            let mut from = if line >= start { 0 } else { n };
            let mut to = n;
            for i in memchr_iter(b'\n', &buf[..n]) {
                line += 1;
                if line == start {
                    from = i + 1;
                }
                if line > end {
                    to = i + 1;
                    break;
                }
            }
            out.write_all(&buf[from..to])?;
            if line > end {
                break;
            }
        }
    }
    Ok(0)
}

fn directory(path: &str, ls: bool, hidden: bool, out: &mut impl Write) -> Outcome {
    if path.starts_with(['-', '!', '('])
        || path.ends_with('/')
        || !fs::symlink_metadata(path).ok()?.is_dir()
    {
        return None;
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if if ls {
            hidden || !name.as_bytes().starts_with(b".")
        } else {
            entry.file_type().ok()?.is_file()
        } {
            if names.len() >= 65536 {
                return None;
            }
            names.push(name);
        }
    }
    if ls {
        names.sort_unstable();
    }
    Some((|| {
        for name in names {
            if !ls {
                write!(out, "{path}/")?;
            }
            out.write_all(name.as_bytes())?;
            out.write_all(b"\n")?;
        }
        Ok(0)
    })())
}
