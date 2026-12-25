use crate::files::{Outcome, blocks, number, regular};
use memchr::{memchr, memchr_iter, memchr2, memchr2_iter, memmem::Finder, memrchr};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
};

pub fn run(tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    match (tool, args) {
        (
            "awk",
            [
                "END {print NR}" | "END { print NR }" | "END{print NR}",
                path,
            ],
        ) if !path.contains('=') => record_count(tool, regular(path)?, out),
        ("sed", ["-n", "$=", path]) => record_count(tool, regular(path)?, out),
        ("grep", ["-c", "^" | "$" | "", path]) if env::var_os("GREP_OPTIONS").is_none() => {
            record_count(tool, regular(path)?, out)
        }
        ("grep", [options @ .., needle, path]) => {
            let flag = match options {
                [] => "",
                [
                    flag @ ("-aF" | "-Fa" | "-aFn" | "-aFc" | "-F" | "-Fn" | "-Fc" | "-nF" | "-cF"
                    | "-v" | "-vc" | "-cv" | "-vn" | "-nv" | "-Fv" | "-vF" | "-c" | "-n"
                    | "-i" | "-in" | "-ni" | "-ic" | "-ci"),
                ] => *flag,
                _ => return None,
            };
            // Only a literal subset of BRE can use the fixed-string matcher.
            if !flag.contains('F') && !literal(needle) {
                return None;
            }
            let ignore_case = flag.contains('i');
            // Bound the work per candidate on repetitive inputs.
            if ignore_case && needle.len() > 64 {
                return None;
            }
            let finder = pattern(needle)?;
            let f = regular(path)?;
            let mode = if flag.contains('n') {
                Mode::Number
            } else if flag.contains('c') {
                Mode::Count
            } else {
                Mode::Print
            };
            if flag.contains('a') {
                return Some(grep(f, finder, mode, out));
            }
            let mut search = Search {
                ignore_case,
                invert: flag.contains('v'),
                ..Search::default()
            };
            if matches!(mode, Mode::Count) {
                // No output before EOF. Inspect chunks for NULs while counting.
                if f.metadata().ok()?.len() > MAX_TEXT {
                    return None;
                }
                let mut input = f.take(MAX_TEXT + 1);
                let mut binary = false;
                if let Err(err) = chunks(&mut input, |buf| {
                    binary |= memchr(0, buf).is_some();
                    search.scan(buf, &finder, mode, out)
                }) {
                    return Some(Err(err));
                }
                if binary || input.limit() == 0 {
                    return None;
                }
            } else {
                let data = text(f)?;
                if let Err(error) = search.scan(&data, &finder, mode, out) {
                    return Some(Err(error));
                }
            }
            Some(search.finish(mode, out))
        }
        ("cut", ["-b" | "-c", range, path]) => slice(range, path, out),
        ("cut", [arg, path]) if arg.starts_with("-b") || arg.starts_with("-c") => {
            slice(&arg[2..], path, out)
        }
        ("cut", [options @ .., path]) => {
            let (sep, field) = match options {
                ["-d", sep, "-f", field] => (*sep, *field),
                ["-f", field] => ("\t", *field),
                [delim, field] => (delim.strip_prefix("-d")?, field.strip_prefix("-f")?),
                [field] => ("\t", field.strip_prefix("-f")?),
                _ => return None,
            };
            if sep.len() != 1 || sep == "\n" {
                return None;
            }
            let field = number(field)?;
            if field > 2048 {
                return None;
            }
            let sep = sep.as_bytes()[0];
            Some(cut(regular(path)?, sep, field, out))
        }
        ("sed", [script, path]) => {
            let (from, to) = script
                .strip_prefix("s/")?
                .strip_suffix("/g")?
                .split_once('/')?;
            if from.is_empty() || from.len() > 128 || !literal(from) || !literal(to) {
                return None;
            }
            let data = text(regular(path)?)?;
            Some(substitute(&data, from, to, out))
        }
        ("awk", [options @ .., program, path]) if !path.contains('=') => {
            let sep = match options {
                [] => None,
                ["-F", sep] => Some(*sep),
                [opt] => Some(opt.strip_prefix("-F")?),
                _ => return None,
            };
            if sep.is_some_and(|s| s.len() != 1 || !b":,;|/=".contains(&s.as_bytes()[0])) {
                return None;
            }
            let field = number(program.strip_prefix("{print $")?.strip_suffix('}')?)?;
            if field > 99 || program.starts_with("{print $0") {
                return None;
            }
            let data = text(regular(path)?)?;
            Some(awk(&data, sep.map(|s| s.as_bytes()[0]), field, out))
        }
        ("sort", [path]) | ("sort", ["-r" | "-u", path]) => {
            let data = text(regular(path)?)?;
            let count = memchr_iter(b'\n', &data).count();
            if count > 1_000_000 {
                return None;
            }
            if args.len() == 2 && args[0] == "-u" {
                let mut lines = Vec::with_capacity(count + 1);
                for row in split(&data).map(body) {
                    if lines.last() != Some(&row) {
                        lines.push(row);
                    }
                }
                lines.sort_unstable();
                lines.dedup();
                return Some(write_lines(lines.into_iter(), out));
            }
            // Sample first so high-cardinality inputs can keep the smaller line index.
            let sample: Vec<_> = split(&data).map(body).take(129).collect();
            if sample.windows(2).filter(|p| p[0] == p[1]).count() >= 32 {
                let mut runs = Vec::with_capacity(count / 2 + 1);
                for row in split(&data).map(body) {
                    if let Some((last, n)) = runs.last_mut()
                        && *last == row
                    {
                        *n += 1;
                    } else {
                        runs.push((row, 1));
                    }
                }
                runs.sort_unstable_by_key(|r| r.0);
                if args.len() == 2 {
                    runs.reverse();
                }
                Some(write_lines(
                    runs.into_iter()
                        .flat_map(|(row, n)| std::iter::repeat_n(row, n)),
                    out,
                ))
            } else {
                let mut lines = Vec::with_capacity(count + 1);
                lines.extend(split(&data).map(body));
                lines.sort_unstable();
                if args.len() == 2 {
                    lines.reverse();
                }
                Some(write_lines(lines.into_iter(), out))
            }
        }
        ("uniq", [path]) | ("uniq", ["-c", path]) => {
            let data = text(regular(path)?)?;
            Some(uniq(&data, args.len() == 2, out))
        }
        _ => None,
    }
}

fn write_lines<'a>(lines: impl Iterator<Item = &'a [u8]>, out: &mut impl Write) -> io::Result<u8> {
    for line in lines {
        out.write_all(line)?;
        out.write_all(b"\n")?;
    }
    Ok(0)
}

// These BSD tools have different NUL conventions. Decide before emitting a byte.
const MAX_TEXT: u64 = 32 * 1024 * 1024;
// These expressions count records, including a final unterminated row. Delay all
// output until EOF so binary input and growing files can still use the native tool.
fn record_count(tool: &str, f: File, out: &mut impl Write) -> Outcome {
    if f.metadata().ok()?.len() > MAX_TEXT {
        return None;
    }
    let mut input = f.take(MAX_TEXT + 1);
    let (mut lines, mut partial, mut binary) = (0, false, false);
    if let Err(e) = blocks(&mut input, |buf| {
        binary |= memchr(0, buf).is_some();
        lines += memchr_iter(b'\n', buf).count();
        partial = !buf.ends_with(b"\n");
        Ok(())
    }) {
        return Some(Err(e));
    }
    if binary || input.limit() == 0 {
        return None;
    }
    let total = lines + usize::from(partial);
    if total == 0 && tool == "sed" {
        return Some(Ok(0));
    }
    Some(writeln!(out, "{total}").map(|_| u8::from(tool == "grep" && total == 0)))
}

fn text(f: File) -> Option<Vec<u8>> {
    let size = f.metadata().ok()?.len();
    if size > MAX_TEXT {
        return None;
    }
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize + 1).ok()?;
    f.take(MAX_TEXT + 1).read_to_end(&mut data).ok()?;
    (data.len() <= MAX_TEXT as usize && memchr(0, &data).is_none()).then_some(data)
}

fn body(row: &[u8]) -> &[u8] {
    row.strip_suffix(b"\n").unwrap_or(row)
}

pub fn split(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut next = 0;
    memchr_iter(b'\n', data)
        .map(|i| i + 1)
        .chain(std::iter::once(data.len()))
        .filter_map(move |end| {
            let row = &data[next..end];
            next = end;
            (!row.is_empty()).then_some(row)
        })
}

// Hand over complete records in blocks. Only a record straddling reads is copied.
fn chunks(input: impl Read, mut emit: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut pending = Vec::new();
    blocks(input, |buf| {
        let mut rest = &buf[..];
        if !pending.is_empty() {
            let n = memchr(b'\n', rest).map_or(rest.len(), |i| i + 1);
            pending.extend_from_slice(&rest[..n]);
            if !pending.ends_with(b"\n") {
                return Ok(());
            }
            emit(&pending)?;
            pending.clear();
            rest = &rest[n..];
        }
        if let Some(end) = memrchr(b'\n', rest) {
            emit(&rest[..=end])?;
            rest = &rest[end + 1..];
        }
        pending.extend_from_slice(rest);
        Ok(())
    })?;
    if !pending.is_empty() {
        emit(&pending)?;
    }
    Ok(())
}

fn slice(range: &str, path: &str, out: &mut impl Write) -> Outcome {
    let (lo, hi) = range.split_once('-').unwrap_or((range, range));
    let first = number(lo)?;
    let last = if hi.is_empty() { first } else { number(hi)? };
    if first > last || last > 2048 {
        return None;
    }
    let input = regular(path)?;
    Some(
        chunks(input, |buf| {
            for row in split(buf) {
                let line = body(row);
                let end = if hi.is_empty() {
                    line.len()
                } else {
                    last.min(line.len())
                };
                out.write_all(&line[(first - 1).min(end)..end])?;
                // BSD cut stops at EOF without printing a newline if the range is incomplete.
                if row.len() > line.len() || line.len() >= last {
                    out.write_all(b"\n")?;
                }
            }
            Ok(())
        })
        .map(|_| 0),
    )
}

fn column(line: &[u8], sep: u8, field: usize) -> Option<&[u8]> {
    let mut delimiters = memchr_iter(sep, line).peekable();
    delimiters.peek()?;
    let start = if field == 1 {
        0
    } else {
        delimiters.nth(field - 2).map_or(line.len(), |i| i + 1)
    };
    let end = delimiters.next().unwrap_or(line.len());
    Some(&line[start..end])
}

fn cut(input: File, sep: u8, field: usize, out: &mut impl Write) -> io::Result<u8> {
    chunks(input, |buf| {
        if memchr(sep, buf).is_none() {
            return out.write_all(buf);
        }
        for row in split(buf) {
            let line = body(row);
            let Some(value) = column(line, sep, field) else {
                out.write_all(row)?;
                continue;
            };
            out.write_all(value)?;
            out.write_all(b"\n")?;
        }
        Ok(())
    })?;
    Ok(0)
}

fn literal(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
}

fn pattern(s: &str) -> Option<Finder<'_>> {
    if s.is_empty()
        || s.starts_with('-')
        || s.contains('\n')
        || env::var_os("GREP_OPTIONS").is_some()
    {
        return None;
    }
    Some(Finder::new(s))
}

pub fn pipeline(args: &[&str], c: bool, out: &mut impl Write) -> Outcome {
    let (needle, path, mode) = match args {
        ["grep", "-aF", n, p, "::", "wc", "-l"]
        | ["cat", p, "::", "grep", "-aF", n, "::", "wc", "-l"] => (*n, *p, Mode::Wc),
        ["cat", p, "::", "grep", "-aF", n] => (*n, *p, Mode::Print),
        _ => return None,
    };
    if c && env::var_os("COMMAND_MODE").is_none()
        && let Some(finder) = pattern(needle)
        && let Some(file) = regular(path)
    {
        return Some(grep(file, finder, mode, out));
    }
    if path.starts_with('-') && path != "-" || needle.starts_with('-') {
        return None;
    }
    Some(native_pipeline(
        args[0] == "cat",
        path,
        needle,
        matches!(mode, Mode::Wc),
    ))
}

// Restrict fallback to the same grammar, including when a literal operand is "::".
fn native_pipeline(cat: bool, path: &str, needle: &str, count: bool) -> io::Result<u8> {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    let mut grep = Command::new("/usr/bin/grep");
    grep.args(["-aF", needle]);
    if count {
        grep.stdout(Stdio::piped());
    }
    let mut source = if cat {
        let mut child = Command::new("/bin/cat")
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()?;
        grep.stdin(child.stdout.take().unwrap());
        Some(child)
    } else {
        grep.arg(path);
        None
    };
    let result = (|| {
        let mut filter = grep.spawn()?;
        if !count {
            return filter.wait();
        }
        let status = Command::new("/usr/bin/wc")
            .arg("-l")
            .stdin(filter.stdout.take().unwrap())
            .status();
        filter.wait()?;
        status
    })();
    drop(grep);
    if let Some(child) = &mut source {
        child.wait()?;
    }
    let status = result?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8)
}

#[derive(Clone, Copy)]
enum Mode {
    Print,
    Number,
    Count,
    Wc,
}
fn grep(input: impl Read, finder: Finder<'_>, mode: Mode, out: &mut impl Write) -> io::Result<u8> {
    let mut search = Search::default();
    chunks(input, |buf| search.scan(buf, &finder, mode, out))?;
    search.finish(mode, out)
}

#[inline]
fn pair_mask(buf: &[u8], end: usize, first: u8, last: u8) -> u16 {
    let a = buf.first_chunk::<16>().unwrap();
    let b = buf[end..].first_chunk::<16>().unwrap();
    // SAFETY: a and b are full blocks. Both targets guarantee the SIMD used here.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use core::arch::aarch64::*;
        let eq = |p, c| vceqq_u8(vorrq_u8(vld1q_u8(p), vdupq_n_u8(32)), vdupq_n_u8(c));
        let hits = vandq_u8(eq(a.as_ptr(), first), eq(b.as_ptr(), last));
        if vmaxvq_u8(hits) == 0 {
            return 0;
        }
        let bits = vld1q_u8([1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
        let flags = vandq_u8(hits, bits);
        u16::from_le_bytes([vaddv_u8(vget_low_u8(flags)), vaddv_u8(vget_high_u8(flags))])
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use core::arch::x86_64::*;
        let eq = |p, c| {
            _mm_cmpeq_epi8(
                _mm_or_si128(_mm_loadu_si128(p), _mm_set1_epi8(32)),
                _mm_set1_epi8(c as i8),
            )
        };
        _mm_movemask_epi8(_mm_and_si128(
            eq(a.as_ptr().cast(), first),
            eq(b.as_ptr().cast(), last),
        )) as u16
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    (0..16).fold(0, |mask, i| {
        mask | (u16::from(a[i] | 32 == first && b[i] | 32 == last) << i)
    })
}

#[derive(Default)]
struct Search {
    ignore_case: bool,
    invert: bool,
    matches: u64,
    index: u64,
}

impl Search {
    fn find(&self, finder: &Finder<'_>, buf: &[u8]) -> Option<usize> {
        if !self.ignore_case {
            return finder.find(buf);
        }
        // Only ASCII literals in the C locale reach this branch.
        let needle = finder.needle();
        let last = buf.len().checked_sub(needle.len())?;
        let b = needle[0];
        let mut at = 0;
        if needle.len() >= 2 {
            // Fold two positions in parallel. Setting bit 5 also collides on
            // some punctuation, so verify every candidate against the original.
            let end = needle.len() - 1;
            while last + 1 - at >= 16 {
                let mut hits = pair_mask(&buf[at..], end, b | 32, needle[end] | 32);
                while hits != 0 {
                    let i = at + hits.trailing_zeros() as usize;
                    if buf[i..i + needle.len()].eq_ignore_ascii_case(needle) {
                        return Some(i);
                    }
                    hits &= hits - 1;
                }
                at += 16;
            }
        }
        memchr2_iter(
            b.to_ascii_lowercase(),
            b.to_ascii_uppercase(),
            &buf[at..last + 1],
        )
        .map(|i| at + i)
        .find(|&i| buf[i..i + needle.len()].eq_ignore_ascii_case(needle))
    }

    fn scan(
        &mut self,
        mut buf: &[u8],
        finder: &Finder<'_>,
        mode: Mode,
        out: &mut impl Write,
    ) -> io::Result<()> {
        if self.invert {
            // Copy whole runs between matching lines, only splitting for line numbers.
            while !buf.is_empty() {
                let (keep, skip) = match finder.find(buf) {
                    Some(i) => (
                        memrchr(b'\n', &buf[..i]).map_or(0, |p| p + 1),
                        memchr(b'\n', &buf[i..]).map_or(buf.len(), |p| i + p + 1),
                    ),
                    None => (buf.len(), buf.len()),
                };
                let span = &buf[..keep];
                if matches!(mode, Mode::Number) {
                    for row in split(span) {
                        self.index += 1;
                        self.matches += 1;
                        write_number(out, self.index, 0, b':')?;
                        out.write_all(row)?;
                    }
                    self.index += 1;
                } else {
                    self.matches += memchr_iter(b'\n', span).count() as u64
                        + u64::from(!span.is_empty() && !span.ends_with(b"\n"));
                    if matches!(mode, Mode::Print) {
                        out.write_all(span)?;
                    }
                }
                if !matches!(mode, Mode::Count) && !span.is_empty() && !span.ends_with(b"\n") {
                    out.write_all(b"\n")?;
                }
                buf = &buf[skip..];
            }
            return Ok(());
        }
        while let Some(hit) = self.find(finder, buf) {
            self.matches += 1;
            let end = memchr(b'\n', &buf[hit..]).map_or(buf.len(), |n| hit + n + 1);
            if matches!(mode, Mode::Number) {
                self.index += memchr_iter(b'\n', &buf[..hit]).count() as u64 + 1;
                write_number(out, self.index, 0, b':')?;
            }
            if matches!(mode, Mode::Print | Mode::Number) {
                let start = memrchr(b'\n', &buf[..hit]).map_or(0, |i| i + 1);
                out.write_all(&buf[start..end])?;
                if buf[end - 1] != b'\n' {
                    out.write_all(b"\n")?;
                }
            }
            buf = &buf[end..];
        }
        if matches!(mode, Mode::Number) {
            self.index += memchr_iter(b'\n', buf).count() as u64;
        }
        Ok(())
    }

    fn finish(self, mode: Mode, out: &mut impl Write) -> io::Result<u8> {
        let matches = self.matches;
        match mode {
            Mode::Wc => writeln!(out, " {matches:7}")?,
            Mode::Count => writeln!(out, "{matches}")?,
            _ => {}
        }
        Ok(u8::from(matches == 0 && !matches!(mode, Mode::Wc)))
    }
}

fn substitute(data: &[u8], from: &str, to: &str, out: &mut impl Write) -> io::Result<u8> {
    let mut start = 0;
    for hit in Finder::new(from).find_iter(data) {
        out.write_all(&data[start..hit])?;
        out.write_all(to.as_bytes())?;
        start = hit + from.len();
    }
    out.write_all(&data[start..])?;
    Ok(0)
}

fn awk(data: &[u8], sep: Option<u8>, field: usize, out: &mut impl Write) -> io::Result<u8> {
    for row in split(data) {
        let mut line = body(row);
        if let Some(sep) = sep {
            let missing = if field == 1 { line } else { &[] };
            out.write_all(column(line, sep, field).unwrap_or(missing))?;
            out.write_all(b"\n")?;
            continue;
        }
        for i in 1..=field {
            while matches!(line.first(), Some(b' ' | b'\t')) {
                line = &line[1..];
            }
            if line.is_empty() {
                break;
            }
            let end = memchr2(b' ', b'\t', line).unwrap_or(line.len());
            if i == field {
                out.write_all(&line[..end])?;
            }
            line = &line[end..];
        }
        out.write_all(b"\n")?;
    }
    Ok(0)
}

// Decimal prefixes on every output line share one stack buffer and one write.
pub fn write_number(out: &mut impl Write, mut n: u64, width: usize, suffix: u8) -> io::Result<()> {
    let mut bytes = [b' '; 21];
    bytes[20] = suffix;
    let mut start = 20;
    loop {
        start -= 1;
        bytes[start] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return out.write_all(&bytes[start.min(20 - width)..]);
        }
    }
}

fn uniq(data: &[u8], count: bool, out: &mut impl Write) -> io::Result<u8> {
    let mut rows = split(data).peekable();
    while let Some(row) = rows.next() {
        let mut n = 1;
        while rows.next_if(|next| body(next) == body(row)).is_some() {
            n += 1;
        }
        if count {
            write_number(out, n, 4, b' ')?;
        }
        out.write_all(row)?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_match_reference_for_every_short_input() {
        for n in 0..=7 {
            for mut bits in 0..4usize.pow(n) {
                let bytes: Vec<_> = (0..n)
                    .map(|_| {
                        let byte = b"\na\0b"[bits % 4];
                        bits /= 4;
                        byte
                    })
                    .collect();
                let lines = bytes.split_inclusive(|&b| b == b'\n');
                assert!(split(&bytes).eq(lines.clone()));
                let mut expected = Vec::new();
                for (i, row) in lines.enumerate() {
                    if row.windows(2).any(|pair| pair == b"ab") {
                        write!(expected, "{}:", i + 1).unwrap();
                        expected.extend_from_slice(row);
                        if !row.ends_with(b"\n") {
                            expected.push(b'\n');
                        }
                    }
                }
                let mut actual = Vec::new();
                let status =
                    grep(&bytes[..], Finder::new("ab"), Mode::Number, &mut actual).unwrap();
                assert_eq!(status, u8::from(expected.is_empty()));
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn folded_search_matches_scalar_across_vectors() {
        let search = Search {
            ignore_case: true,
            ..Default::default()
        };
        for len in 1..=64 {
            let mut needle = vec![b'a'; len];
            needle[len - 1] = b'_';
            let f = Finder::new(&needle);
            for pos in 0..65 {
                let mut data = vec![b'A'; pos + len];
                // DEL collides with '_' when folded using bit 5.
                data[pos / 2] = 127;
                data[pos..].copy_from_slice(&needle);
                data[pos..].make_ascii_uppercase();
                for buf in [&data[..], &data[..data.len() - 1]] {
                    assert_eq!(
                        search.find(&f, buf),
                        buf.windows(len)
                            .position(|s| s.eq_ignore_ascii_case(&needle))
                    );
                }
            }
        }
    }

    #[test]
    fn read_errors_are_not_eof() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("read failure"))
            }
        }
        let mut output = vec![];
        let input = (&b"first\n"[..]).chain(Broken);
        assert!(grep(input, Finder::new("first"), Mode::Wc, &mut output).is_err());
        assert!(output.is_empty());
    }

    #[test]
    fn write_error_propagates() {
        let mut out = &mut [0; 1][..];
        assert!(grep(&b"abc\n"[..], Finder::new("a"), Mode::Print, &mut out).is_err());
    }
}
