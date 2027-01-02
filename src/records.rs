use crate::files::{Outcome, number, regular, scan_blocks};
use crate::{collate::Collator, regions};
use memchr::{memchr, memchr_iter, memchr2, memchr2_iter, memmem::Finder, memrchr};
#[cfg(target_os = "macos")]
pub(crate) use simdutf8::basic::from_utf8;
#[cfg(not(target_os = "macos"))]
pub(crate) use std::str::from_utf8;
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, Write},
};

pub fn run(
    tool: &str,
    args: &[&str],
    out: &mut impl Write,
    snapshot: Option<&[u8]>,
    c: bool,
) -> Outcome {
    run_retaining_grep(tool, args, out, snapshot, c, None, false)
}

// The caller can rewind the very same open file if text validation declines.
// With discard, stdout is the null device and only the exit status is left.
pub(crate) fn run_retaining_grep(
    tool: &str,
    args: &[&str],
    out: &mut impl Write,
    snapshot: Option<&[u8]>,
    c: bool,
    original: Option<&mut Option<File>>,
    discard: bool,
) -> Outcome {
    let mut local = None;
    let original = original.unwrap_or(&mut local);
    match (tool, args) {
        ("rg", [flags @ .., needle, path]) => {
            let flags = match flags {
                ["--no-config", rest @ ..] => rest,
                _ if env::var_os("RIPGREP_CONFIG_PATH").is_some() => return None,
                _ => flags,
            };
            #[cfg(target_os = "macos")]
            if crate::SESSION
                && let [flag, "-m", n] = flags
            {
                return rg_preview(&[flag, needle], path, RgHits::First(number(n)?), None, out);
            }
            let mut search = Search {
                first: discard,
                ..Search::default()
            };
            let needle = if matches!(flags, [] | ["-n"]) && !literal(needle) {
                search.spaced_prefix(needle)?
            } else {
                *needle
            };
            let mode = match flags {
                [] => Mode::Print,
                ["-n"] => Mode::Number,
                ["-F"] => Mode::Print,
                ["-nF" | "-Fn"] | ["-n", "-F"] | ["-F", "-n"] => Mode::Number,
                _ => return None,
            };
            let mode = if discard { Mode::Count } else { mode };
            // Ignore rules, recursive discovery, binary and transcoded files stay with rg.
            if !needle.is_ascii() || needle.len() > 128 || needle.contains('\r') {
                return None;
            }
            search.collect(&regular(path)?, pattern(needle)?, mode, tool, out)
        }
        ("nl", [path] | ["-ba", path] | ["-b", "a", path]) => {
            let file = regular(path)?;
            // BSD nl can restart its numbers at section delimiters.
            let check = |rows: &[u8]| plain(rows) && memchr::memmem::find(rows, b"\\:").is_none();
            if args.len() > 1
                && let Some(meta) = wide(&file)
            {
                return numbered(&file, &meta, Some(&check), out);
            }
            let data = text(file)?;
            if !check(&data) {
                return None;
            }
            Some(number_lines(&data, 1, args.len() > 1, out))
        }
        ("pwd" | "basename" | "dirname" | "readlink" | "realpath" | "stat", _) => {
            crate::paths::run(tool, args, out)
        }
        (
            "awk",
            [
                "END {print NR}" | "END { print NR }" | "END{print NR}",
                path,
            ],
        ) if !path.contains('=') => record_count(tool, &regular(path)?, Rows::All, out),
        ("sed", ["-n", "$=", path]) => record_count(tool, &regular(path)?, Rows::All, out),
        ("sed" | "awk", [opts @ .., path]) if prints_last(tool, opts, path) => {
            last_record(regular(path)?, tool, !c, out)
        }
        ("grep", ["-c", "^" | "$" | "", path]) if c && env::var_os("GREP_OPTIONS").is_none() => {
            record_count(tool, original.insert(regular(path)?), Rows::All, out)
        }
        (
            "grep",
            [
                flag @ ("-c" | "-cv" | "-vc"),
                re @ ("^$" | "." | "^."),
                path,
            ],
        ) if c && env::var_os("GREP_OPTIONS").is_none() => {
            let empty = (*re == "^$") != flag.contains('v');
            record_count(
                tool,
                original.insert(regular(path)?),
                if empty { Rows::Empty } else { Rows::Nonempty },
                out,
            )
        }
        ("grep", [options @ .., needle, path]) => {
            let mut search = Search {
                first: discard,
                ..Search::default()
            };
            let extended = match options {
                [flag @ ("-E" | "-En" | "-nE")]
                    if snapshot.is_none() && (c || !crate::EMBEDDED) =>
                {
                    search.spaced_prefix(needle).map(|prefix| (*flag, prefix))
                }
                _ => None,
            };
            let Some((flag, needle)) = extended.or_else(|| {
                grep_flag(options)
                    .or_else(|| count_flags(options))
                    .map(|flag| (flag, *needle))
            }) else {
                if snapshot.is_none() && (c || crate::EMBEDDED || utf8_locale()) {
                    return crate::alternatives::run(args, out, c, original, discard);
                }
                return None;
            };
            let ignore_case = flag.contains('i');
            search.ignore_case = ignore_case;
            search.invert = flag.contains('v');
            let needle = if flag.contains('F') || search.space {
                needle
            } else {
                search.literal(needle)?
            };
            if flag.contains('x') {
                search.prefix = true;
                search.suffix = true;
            }
            // Bound the work per candidate on repetitive inputs.
            if ignore_case && needle.len() > 64 {
                return None;
            }
            let finder = pattern(needle)?;
            let mode = if discard || flag.contains('c') {
                Mode::Count
            } else if flag.contains('n') {
                Mode::Number
            } else {
                Mode::Print
            };
            if !c {
                if ignore_case || (!crate::EMBEDDED && !utf8_locale()) {
                    return None;
                }
                search.validate_utf8 = true;
            }
            if let Some(data) = snapshot {
                if flag.contains('a') || memchr(0, data).is_some() {
                    return None;
                }
                return search.in_memory(data, &finder, mode, out);
            }
            let (file, meta) = crate::files::regular_info(path)?;
            let f = original.insert(file);
            if c && flag.contains('a') {
                return Some(grep(f, finder, mode, discard, out));
            }
            if wide(f).is_some() {
                return search.collect(f, finder, mode, tool, out);
            }
            // Stream sparse matches without changing the bounded-output contract.
            // Each numbered match needs at most eight digits and a colon.
            let size = meta.len();
            let fits = (128 << 10..MAX_TEXT).contains(&size) && {
                let rows = size / (needle.len() as u64 + 1) + 1;
                let prefixes = if matches!(mode, Mode::Number) {
                    9 * rows
                } else {
                    0
                };
                size + 1 + prefixes <= MAX_TEXT
            };
            if matches!(mode, Mode::Count) || (!search.invert && (size > MAX_TEXT || fits)) {
                return search.collect(f, finder, mode, tool, out);
            }
            search.in_memory(&read_text(f)?, &finder, mode, out)
        }
        ("cut", [options @ .., path]) => {
            let file = regular(path)?;
            if let Some(meta) = wide(&file) {
                cut_input(options, io::empty(), &mut io::sink())?.ok()?;
                let work = |rows: &[u8], out: &mut _| cut_bytes(options, rows, out).unwrap();
                return filter(&file, &meta, None, work, out);
            }
            cut_input(options, file, out)
        }
        ("sed", ["-n", script, path]) => {
            let (needle, cmd) = script.strip_prefix('/')?.split_once('/')?;
            let mode = match cmd {
                "p" => Mode::Verbatim,
                "=" => Mode::Index,
                _ => return None,
            };
            let mut search = Search {
                validate_utf8: !c,
                ..Search::default()
            };
            let needle = search.literal(needle)?;
            if needle.len() > 128 {
                return None;
            }
            search.collect(&regular(path)?, Finder::new(needle), mode, tool, out)
        }
        ("sed", [script, path]) => {
            let (from, to) = substitution(script)?;
            let file = regular(path)?;
            if let Some(meta) = wide(&file) {
                let work = |rows: &[u8], out: &mut _| substitute(rows, from, to, out);
                return filter(&file, &meta, Some(&plain), work, out);
            }
            let data = text(file)?;
            Some(substitute(&data, from, to, out))
        }
        (
            "awk",
            [
                "{n+=NF} END {print n+0}" | "{ n += NF } END { print n + 0 }",
                path,
            ],
        ) if !path.contains('=') => awk_total(regular(path)?, true, out),
        (
            "awk",
            [
                "{n+=length($0)} END {print n+0}" | "{ n += length($0) } END { print n + 0 }",
                path,
            ],
        ) if !path.contains('=') => awk_total(regular(path)?, false, out),
        (
            "awk",
            [
                "{if(length>max)max=length} END {print max+0}"
                | "{ if (length > max) max = length } END { print max + 0 }",
                path,
            ],
        ) if !path.contains('=') => awk_lengths(regular(path)?, 0, None, out),
        ("awk", ["!seen[$0]++", path]) if !path.contains('=') => {
            distinct(regular(path)?, false, out)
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
            let sep = sep.map(|s| s.as_bytes()[0]);
            if let Some(test) = program.strip_prefix("length") {
                let ws = [' ', '\t'];
                let test = test
                    .strip_prefix("($0)")
                    .unwrap_or(test)
                    .trim_start_matches(ws);
                let test = test.strip_prefix('>')?;
                let (limit, action) = test.split_at(test.find('{').unwrap_or(test.len()));
                let limit = limit.trim_matches(ws);
                let limit = if limit == "0" {
                    0
                } else if limit.starts_with('0') {
                    return None;
                } else {
                    number(limit)?
                };
                return awk_lengths(regular(path)?, limit, Some(awk_action(action, sep)?), out);
            }
            if program.starts_with("NR") {
                let (condition, action) =
                    program.split_at(program.find('{').unwrap_or(program.len()));
                let (start, end) = awk_bounds(condition)?;
                let field = match action {
                    "" | "{print}" | "{print $0}" => None,
                    _ => Some(awk_field(action)?),
                };
                return awk_excerpt(regular(path)?, start, end, sep, field, out);
            }
            if program.starts_with(['/', '$']) {
                let mut search = Search {
                    validate_utf8: !c,
                    ..Search::default()
                };
                let (needle, action) = if let Some(re) = program.strip_prefix('/') {
                    let (re, action) = re.split_once('/')?;
                    (search.literal(re)?, action)
                } else {
                    let (field, rest) = program.split_once("==")?;
                    let field = field.strip_prefix('$')?.trim_end_matches([' ', '\t']);
                    search.equals = Some((sep, field_number(field)?));
                    let quoted = rest.trim_start_matches([' ', '\t']).strip_prefix('"')?;
                    let (value, action) = quoted.split_once('"')?;
                    // Dynamic expressions, escapes and numeric coercions stay with awk.
                    if !value.as_bytes().first()?.is_ascii_alphabetic() || !literal(value) {
                        return None;
                    }
                    (value, action)
                };
                if needle.len() > 128 {
                    return None;
                }
                let mode = awk_action(action, sep)?;
                return search.collect(&regular(path)?, Finder::new(needle), mode, tool, out);
            }
            let field = awk_field(program)?;
            let file = regular(path)?;
            if let Some(meta) = wide(&file) {
                let work = |rows: &[u8], out: &mut _| awk(rows, sep, field, out);
                return filter(&file, &meta, Some(text_check(c)), work, out);
            }
            let data = text(file)?;
            if !c && std::str::from_utf8(&data).is_err() {
                return None;
            }
            Some(awk(&data, sep, field, out))
        }
        ("sort", [path]) | ("sort", ["-r" | "-u", path]) => {
            let unique = args.len() == 2 && args[0] == "-u";
            let f = regular(path)?;
            let large = wide(&f);
            if let Some(meta) = &large
                && !(unique && meta.len() > MAX_TEXT)
            {
                return crate::sorted::sort(&f, meta, unique, args[0] == "-r", None, out);
            }
            if unique && f.metadata().ok()?.len() > MAX_TEXT {
                use std::os::unix::fs::FileExt;
                let len = f.metadata().ok()?.len();
                if len.is_multiple_of(4096) {
                    let mut end = [0];
                    f.read_exact_at(&mut end, len.checked_sub(1)?).ok()?;
                    if end != *b"\n" {
                        return None;
                    }
                }
                // Few different lines need little memory. Many need a full sort.
                return distinct(&f, true, out)
                    .or_else(|| crate::sorted::sort(&f, &large?, true, false, None, out));
            }
            let data = text(f)?;
            ordered(&data, unique, args.first() == Some(&"-r"), None, out)
        }
        ("uniq", [path]) | ("uniq", ["-c", path]) => {
            let data = text(regular(path)?)?;
            Some(uniq(&data, args.len() == 2, out))
        }
        _ => None,
    }
}

pub(crate) fn ordered(
    data: &[u8],
    unique: bool,
    reverse: bool,
    collator: Option<&Collator>,
    out: &mut impl Write,
) -> Outcome {
    // BSD sort can treat an unterminated final block differently at a 4 KiB boundary.
    if !data.is_empty() && data.len().is_multiple_of(4096) && !data.ends_with(b"\n") {
        return None;
    }
    let data = if unique { unique_span(data) } else { data };
    if let Some(collator) = collator {
        // Every distinct line needs one collation key.
        let mut texts = std::collections::HashMap::<&[u8], usize>::new();
        for (row, n) in runs(data) {
            *texts.entry(body(row)).or_default() += n;
        }
        let texts: Vec<_> = texts.into_iter().collect();
        let mut order = collator.sorted(&texts.iter().map(|(row, _)| *row).collect::<Vec<_>>())?;
        if reverse {
            order.reverse();
        }
        let rows = order.into_iter().flat_map(|i| {
            let (row, n) = texts[i];
            std::iter::repeat_n(row, if unique { 1 } else { n })
        });
        return Some(write_lines(rows, out));
    }
    let count = memchr_iter(b'\n', data).count();
    if count > 1_000_000 {
        return if unique {
            distinct(data, true, out)
        } else {
            None
        };
    }
    if unique {
        let mut lines = Vec::with_capacity(count + 1);
        lines.extend(runs(data).map(|(row, _)| body(row)));
        arrange(&mut lines, |line| line);
        lines.dedup();
        return Some(write_lines(lines.into_iter(), out));
    }
    // Sample first so high-cardinality inputs can keep the smaller line index.
    let sample: Vec<_> = split(data).map(body).take(129).collect();
    if sample.windows(2).filter(|p| p[0] == p[1]).count() >= 32 {
        let mut runs: Vec<_> = runs(data).map(|(row, n)| (body(row), n)).collect();
        arrange(&mut runs, |run| run.0);
        if reverse {
            runs.reverse();
        }
        Some(write_lines(
            runs.into_iter()
                .flat_map(|(row, n)| std::iter::repeat_n(row, n)),
            out,
        ))
    } else {
        let mut lines = Vec::with_capacity(count + 1);
        lines.extend(split(data).map(body));
        arrange(&mut lines, |line| line);
        if reverse {
            lines.reverse();
        }
        Some(write_lines(lines.into_iter(), out))
    }
}

/// Sort lines by their bytes. The first ones after a common start decide most comparisons
/// without a visit to the text.
fn arrange<'a, T>(rows: &mut Vec<T>, line: impl Fn(&T) -> &'a [u8]) {
    let Some(first) = rows.first().map(&line) else {
        return;
    };
    if rows.is_sorted_by_key(&line) {
        return;
    }
    // Short lines are compared as fast as their keys.
    if first.len() < 16 {
        rows.sort_unstable_by(|a, b| line(a).cmp(line(b)));
        return;
    }
    let same = rows.iter().fold(first.len(), |same, row| {
        let pairs = first[..same].iter().zip(line(row));
        pairs.take_while(|(a, b)| a == b).count()
    });
    let key = |row: &T| crate::sorted::prefix(&line(row)[same..], None);
    let mut keyed: Vec<_> = rows.drain(..).map(|row| (key(&row), row)).collect();
    keyed.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| line(&a.1).cmp(line(&b.1))));
    rows.extend(keyed.into_iter().map(|(_, row)| row));
}

#[test]
fn arranged_lines_follow_their_bytes() {
    let mut seed = 3u64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    for start in [
        "",
        "a",
        "2026-12-30T07:0",
        "a common start of forty bytes and more..",
    ] {
        for count in [0, 1, 2, 3, 40, 900] {
            let mut lines = vec![start.as_bytes().to_vec(); count];
            for line in &mut lines {
                for _ in 0..random(20) {
                    line.push([0, 1, b'a', b'b', 0xff][random(5)]);
                }
            }
            // The first two lines have more in common than all of them.
            if count > 1 {
                lines[1] = lines[0].clone();
            }
            let mut want: Vec<_> = lines.iter().map(Vec::as_slice).collect();
            let mut got = want.clone();
            want.sort();
            arrange(&mut got, |line| line);
            assert_eq!(got, want, "{start:?} {count}");
        }
    }
}

/// `sort` on the text before a pipe, without a collator by bytes.
#[allow(dead_code)] // Only a host shell has the whole text.
pub(crate) fn sort_text(
    options: &[&str],
    data: &[u8],
    collator: Option<&Collator>,
    out: &mut impl Write,
) -> Outcome {
    let mut given = String::new();
    for option in options {
        given.push_str(option.strip_prefix('-').filter(|flags| !flags.is_empty())?);
    }
    let has = |flag| given.contains(flag);
    if given.contains(|c| !"nru".contains(c))
        || has('u') && given.len() > 1
        || memchr(0, data).is_some()
        || collator.is_some_and(|collator| !collator.certain(data))
    {
        return None;
    }
    if !has('n') {
        return ordered(data, has('u'), has('r'), collator, out);
    }
    if data.len().is_multiple_of(4096) && !data.is_empty() && !data.ends_with(b"\n") {
        return None;
    }
    // Equal numbers follow the order of the whole lines.
    let mut rows = Vec::new();
    ordered(data, false, false, collator, &mut rows)?.ok()?;
    let mut rows: Vec<(u64, &[u8])> = split(&rows)
        .map(|row| Some((leading_number(body(row))?, row)))
        .collect::<Option<_>>()?;
    rows.sort_by_key(|row| row.0);
    if has('r') {
        rows.reverse();
    }
    Some(
        rows.iter()
            .try_for_each(|(_, row)| out.write_all(row))
            .map(|()| 0),
    )
}

/// Signs, fractions and lines without a number stay with sort.
fn leading_number(line: &[u8]) -> Option<u64> {
    let digits = line.trim_ascii_start();
    let end = digits
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(digits.len());
    if end == 0 || end > 18 || !matches!(digits.get(end), None | Some(b' ' | b'\t')) {
        return None;
    }
    std::str::from_utf8(&digits[..end]).ok()?.parse().ok()
}

fn write_lines<'a>(lines: impl Iterator<Item = &'a [u8]>, out: &mut impl Write) -> io::Result<u8> {
    for line in lines {
        out.write_all(line)?;
        out.write_all(b"\n")?;
    }
    Ok(0)
}

// These BSD tools have different NUL conventions. Decide before emitting a byte.
pub(crate) const MAX_TEXT: u64 = 32 * 1024 * 1024;

// Validate each record in streams that defer output until EOF.
pub(crate) fn checked_blocks(
    input: impl Read,
    check: bool,
    mut visit: impl FnMut(&[u8]) -> io::Result<bool>,
) -> io::Result<bool> {
    let mut carry = 0;
    scan_blocks(input, |buf| {
        if check {
            let room = MAX_TEXT as usize - carry;
            if memchr(0, buf).is_some()
                || (buf.len() > room && memchr(b'\n', &buf[..room]).is_none())
            {
                return Ok(false);
            }
            carry = memrchr(b'\n', buf).map_or(carry + buf.len(), |i| buf.len() - i - 1);
        }
        visit(buf)
    })
}

enum Rows {
    All,
    Empty,
    Nonempty,
}

// An LF following another LF terminates an empty record. Treat the start
// of the file as a virtual LF and carry the previous byte across reads.
fn newline_pairs(buf: &[u8], mut prev: bool) -> (usize, usize) {
    let (mut lines, mut empty) = (0, 0);
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    let (blocks, buf) = buf.as_chunks::<16>();
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        // SAFETY: NEON is baseline and each load covers one complete vector.
        unsafe {
            let mut last = vdupq_n_u8(if prev { 255 } else { 0 });
            for group in blocks.chunks(255) {
                let mut lf = vdupq_n_u8(0);
                let mut pairs = vdupq_n_u8(0);
                for block in group {
                    let hits = vceqq_u8(vld1q_u8(block.as_ptr()), vdupq_n_u8(b'\n'));
                    let before = vextq_u8::<15>(last, hits);
                    lf = vsubq_u8(lf, hits);
                    pairs = vsubq_u8(pairs, vandq_u8(before, hits));
                    last = hits;
                }
                lines += vaddlvq_u8(lf) as usize;
                empty += vaddlvq_u8(pairs) as usize;
            }
            prev = vgetq_lane_u8::<15>(last) != 0;
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64. Each unaligned load reads 16 bytes.
        unsafe {
            for block in blocks {
                let bytes = _mm_loadu_si128(block.as_ptr().cast());
                let hits = _mm_movemask_epi8(_mm_cmpeq_epi8(bytes, _mm_set1_epi8(10))) as u16;
                lines += hits.count_ones() as usize;
                empty += (hits & ((hits << 1) | u16::from(prev))).count_ones() as usize;
                prev = hits & 0x8000 != 0;
            }
        }
    }
    for &byte in buf {
        let lf = byte == b'\n';
        lines += usize::from(lf);
        empty += usize::from(lf && prev);
        prev = lf;
    }
    (lines, empty)
}

// Prefix every line with its number, like cat -n and nl -ba.
pub(crate) fn numbered(
    file: &File,
    meta: &std::fs::Metadata,
    check: Option<regions::Check>,
    out: &mut impl Write,
) -> Outcome {
    let work = |rows: &[u8], before, out: &mut Vec<u8>| {
        let _ = number_lines(rows, before + 1, true, out);
        [0; 2]
    };
    Some(regions::run(file, meta, check, true, work, out)?.map(|_| 0))
}

fn record_count(tool: &str, f: &File, rows: Rows, out: &mut impl Write) -> Outcome {
    count_rows(tool, f, rows, false, out)
}

fn count_rows(tool: &str, f: &File, rows: Rows, utf8: bool, out: &mut impl Write) -> Outcome {
    if let Some(meta) = wide(f) {
        let work = |data: &[u8], _, _: &mut Vec<u8>| {
            let (lines, empty) = match rows {
                Rows::All => (records_in_chunk(data), 0),
                _ => {
                    let (lines, empty) = newline_pairs(data, true);
                    let partial = !data.is_empty() && !data.ends_with(b"\n");
                    (lines as u64 + u64::from(partial), empty as u64)
                }
            };
            [lines, empty]
        };
        let check = text_check(!utf8);
        return match regions::run(f, &meta, Some(check), false, work, &mut io::sink())? {
            Ok([total, empty]) => print_rows(tool, total as usize, empty as usize, rows, out),
            Err(e) => Some(Err(e)),
        };
    }
    stream_rows(tool, f, rows, utf8, out)
}

fn stream_rows(tool: &str, f: impl Read, rows: Rows, utf8: bool, out: &mut impl Write) -> Outcome {
    let (mut lines, mut empty, mut partial) = (0, 0, false);
    let visit = |buf: &[u8]| {
        if utf8 && from_utf8(buf).is_err() {
            return Ok(false);
        }
        if matches!(rows, Rows::All) {
            lines += memchr_iter(b'\n', buf).count();
        } else {
            let (n, blank) = newline_pairs(buf, !partial);
            lines += n;
            empty += blank;
        }
        partial = !buf.ends_with(b"\n");
        Ok(true)
    };
    // Complete records cannot tear a scalar even when a read splits its bytes.
    let valid = if utf8 {
        scan_chunks(f, true, visit)
    } else {
        checked_blocks(f, true, visit)
    };
    match valid {
        Ok(true) => (),
        Ok(false) => return None,
        Err(_) if utf8 => return None,
        Err(e) => return Some(Err(e)),
    }
    print_rows(tool, lines + usize::from(partial), empty, rows, out)
}

fn print_rows(tool: &str, total: usize, empty: usize, rows: Rows, out: &mut impl Write) -> Outcome {
    if total > i32::MAX as usize {
        return None;
    }
    if total == 0 && tool == "sed" {
        return Some(Ok(0));
    }
    let count = match rows {
        Rows::All => total,
        Rows::Empty => empty,
        Rows::Nonempty => total - empty,
    };
    Some(writeln!(out, "{count}").map(|_| u8::from(tool == "grep" && count == 0)))
}

fn text(mut f: File) -> Option<Vec<u8>> {
    read_text(&mut f)
}

pub(crate) fn read_text(f: &mut File) -> Option<Vec<u8>> {
    let size = f.metadata().ok()?.len();
    if size > MAX_TEXT {
        return None;
    }
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize + 1).ok()?;
    f.take(MAX_TEXT + 1).read_to_end(&mut data).ok()?;
    (data.len() <= MAX_TEXT as usize && memchr(0, &data).is_none()).then_some(data)
}

// Only the standalone command may start threads and write as much as it reads.
pub(crate) fn wide(file: &File) -> Option<std::fs::Metadata> {
    if crate::SESSION || crate::EMBEDDED {
        return None;
    }
    let meta = file.metadata().ok()?;
    (meta.len() >= regions::MIN).then_some(meta)
}

fn plain(rows: &[u8]) -> bool {
    memchr(0, rows).is_none()
}

fn valid_utf8(rows: &[u8]) -> bool {
    plain(rows) && from_utf8(rows).is_ok()
}

// The host tools reject or reinterpret NUL and malformed text.
pub(crate) fn text_check(c: bool) -> regions::Check<'static> {
    if c { &plain } else { &valid_utf8 }
}

// Filters whose output for one line depends on nothing but that line.
pub(crate) fn filter(
    file: &File,
    meta: &std::fs::Metadata,
    check: Option<regions::Check>,
    work: impl Fn(&[u8], &mut Vec<u8>) -> io::Result<u8> + Sync,
    out: &mut impl Write,
) -> Outcome {
    let work = |rows: &[u8], _, out: &mut Vec<u8>| {
        // Writing to memory cannot fail.
        let _ = work(rows, out);
        [0; 2]
    };
    Some(regions::run(file, meta, check, false, work, out)?.map(|_| 0))
}

// scan_chunks can deliver one last record without a newline.
pub(crate) fn records_in_chunk(buf: &[u8]) -> u64 {
    memchr_iter(b'\n', buf).count() as u64 + u64::from(!buf.is_empty() && !buf.ends_with(b"\n"))
}

pub(crate) fn body(row: &[u8]) -> &[u8] {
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
    scan_chunks(input, false, |buf| emit(buf).map(|_| true)).map(|_| ())
}

pub(crate) fn scan_chunks(
    input: impl Read,
    check: bool,
    mut emit: impl FnMut(&[u8]) -> io::Result<bool>,
) -> io::Result<bool> {
    scan_selected(input, check, |_| true, append_row, |bytes, _| emit(bytes))
}

fn append_row(row: &mut Vec<u8>, bytes: &[u8], _: Option<bool>) -> Option<bool> {
    row.extend_from_slice(bytes);
    None
}

// A preview can finish selecting rows before validation reaches EOF.
fn scan_selected(
    input: impl Read,
    check: bool,
    mut selecting: impl FnMut(usize) -> bool,
    mut append: impl FnMut(&mut Vec<u8>, &[u8], Option<bool>) -> Option<bool>,
    mut emit: impl FnMut(&[u8], Option<bool>) -> io::Result<bool>,
) -> io::Result<bool> {
    let mut pending = Vec::new();
    let mut hit = None;
    let valid = checked_blocks(input, check, |buf| {
        if !selecting(buf.len()) {
            pending.clear();
            return Ok(true);
        }
        let mut rest = buf;
        if !pending.is_empty() {
            let n = memchr(b'\n', rest).map_or(rest.len(), |i| i + 1);
            if crate::SESSION && pending.len() + n > MAX_TEXT as usize {
                return Err(io::Error::other(
                    "input record exceeds the worker's 32 MiB limit",
                ));
            }
            hit = append(&mut pending, &rest[..n], hit);
            if rest[n - 1] != b'\n' {
                return Ok(true);
            }
            if !emit(&pending, hit)? {
                return Ok(false);
            }
            pending.clear();
            rest = &rest[n..];
        }
        if let Some(end) = memrchr(b'\n', rest) {
            if !emit(&rest[..=end], None)? {
                return Ok(false);
            }
            rest = &rest[end + 1..];
        }
        if !rest.is_empty() {
            hit = append(&mut pending, rest, None);
        }
        Ok(true)
    })?;
    if valid && !pending.is_empty() {
        return emit(&pending, hit);
    }
    Ok(valid)
}

fn columns(options: &[&str]) -> Option<(usize, usize, bool)> {
    match options {
        ["-b" | "-c", range] => places(range),
        [arg] if arg.starts_with("-b") || arg.starts_with("-c") => places(&arg[2..]),
        _ => None,
    }
}

pub(crate) fn cut_input(options: &[&str], input: impl Read, out: &mut impl Write) -> Outcome {
    if let Some(range) = columns(options) {
        return Some(chunks(input, |buf| slice(range, buf, out)).map(|_| 0));
    }
    let (sep, field) = field_spec(options)?;
    Some(cut(input, sep, field, out))
}

// A buffered stage already has whole records, including any unterminated last line.
pub(crate) fn cut_bytes(options: &[&str], input: &[u8], out: &mut impl Write) -> Outcome {
    if let Some(range) = columns(options) {
        return Some(slice(range, input, out).map(|_| 0));
    }
    if crate::SESSION && input.len() > MAX_TEXT as usize {
        // Preserve the streaming worker's limit on a single record.
        return cut_input(options, input, out);
    }
    let (sep, field) = field_spec(options)?;
    Some(cut_fields(input, sep, field, out).map(|_| 0))
}

fn field_spec(options: &[&str]) -> Option<(u8, usize)> {
    let (sep, field) = match options {
        ["-d", sep, "-f", field] => (*sep, *field),
        ["-d", sep, field] => (*sep, field.strip_prefix("-f")?),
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
    Some((sep.as_bytes()[0], field))
}

/// The first and last place, and whether the rest of the line follows.
fn places(range: &str) -> Option<(usize, usize, bool)> {
    let (lo, hi) = range.split_once('-').unwrap_or((range, range));
    let first = number(lo)?;
    let last = if hi.is_empty() { first } else { number(hi)? };
    (first <= last).then_some((first, last, hi.is_empty()))
}

pub(crate) fn character_prefix(text: &str, mut columns: usize) -> usize {
    if columns >= text.len() {
        return text.len();
    }
    let mut at = 0;
    for block in text.as_bytes().as_chunks::<64>().0 {
        // Only 10xxxxxx bytes continue a character. Count its start in the first block.
        let starts: u8 = block.iter().map(|&b| u8::from(b as i8 >= -64)).sum();
        if columns < starts as usize {
            break;
        }
        columns -= starts as usize;
        at += 64;
    }
    let at = text.ceil_char_boundary(at);
    text[at..]
        .char_indices()
        .nth(columns)
        .map_or(text.len(), |(i, _)| at + i)
}

#[test]
fn character_prefix_spans_all_utf8_boundaries() {
    for offset in 0..4 {
        let text = "x".repeat(offset) + &"💧αç中e\u{301}abc".repeat(75);
        for (n, (end, _)) in text.char_indices().enumerate() {
            assert_eq!(character_prefix(&text, n), end, "{offset} + {n}");
        }
        for n in [text.chars().count(), text.len(), usize::MAX] {
            assert_eq!(character_prefix(&text, n), text.len());
        }
    }
}

/// `cut` in a UTF-8 locale, where `-c` counts characters.
pub(crate) fn cut_text(options: &[&str], text: &str, out: &mut impl Write) -> Outcome {
    let range = match options {
        ["-c", range] => range,
        [arg] if arg.starts_with("-c") => &arg[2..],
        _ => return cut_bytes(options, text.as_bytes(), out),
    };
    let range = places(range)?;
    if text.is_ascii() {
        return Some(slice(range, text.as_bytes(), out).map(|_| 0));
    }
    let (first, last, open) = range;
    for row in text.split_inclusive('\n') {
        let line = row.strip_suffix('\n').unwrap_or(row);
        let from = if first == 1 {
            0
        } else {
            character_prefix(line, first - 1)
        };
        let end = if open {
            line.len()
        } else {
            from + character_prefix(&line[from..], last - first + 1)
        };
        if let Err(error) = out.write_all(&line.as_bytes()[from..end]) {
            return Some(Err(error));
        }
        // Only a final, unterminated row can need a count. A clamped end offset
        // alone cannot distinguish a short line from an exact fit.
        if (row.len() > line.len() || end < line.len() || line.chars().count() >= last)
            && let Err(error) = out.write_all(b"\n")
        {
            return Some(Err(error));
        }
    }
    Some(Ok(0))
}

fn slice(
    (first, last, open): (usize, usize, bool),
    buf: &[u8],
    out: &mut impl Write,
) -> io::Result<()> {
    for row in split(buf) {
        let line = body(row);
        let end = if open {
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
}

fn column(line: &[u8], sep: u8, field: usize) -> Option<&[u8]> {
    let first = memchr(sep, line)?;
    if field == 1 {
        return Some(&line[..first]);
    }
    let mut rest = &line[first + 1..];
    for _ in 2..field {
        let Some(i) = memchr(sep, rest) else {
            return Some(&[]);
        };
        rest = &rest[i + 1..];
    }
    Some(&rest[..memchr(sep, rest).unwrap_or(rest.len())])
}

fn cut(input: impl Read, sep: u8, field: usize, out: &mut impl Write) -> io::Result<u8> {
    chunks(input, |buf| cut_fields(buf, sep, field, out))?;
    Ok(0)
}

fn cut_fields(buf: &[u8], sep: u8, field: usize, out: &mut impl Write) -> io::Result<()> {
    if memchr(sep, buf).is_none() {
        return out.write_all(buf);
    }
    for row in split(buf) {
        let Some(value) = column(body(row), sep, field) else {
            out.write_all(row)?;
            continue;
        };
        out.write_all(value)?;
        out.write_all(b"\n")?;
    }
    Ok(())
}

// Use the same bounded counter for split and grouped flags. Only normalize
// ordinary file searches here, leaving descriptor delegation's grammar alone.
fn count_flags(options: &[&str]) -> Option<&'static str> {
    let (mut count, mut fixed, mut invert) = (false, false, false);
    for option in options {
        for flag in option.strip_prefix('-').filter(|s| !s.is_empty())?.bytes() {
            match flag {
                b'c' if !count => count = true,
                b'F' if !fixed => fixed = true,
                b'v' if !invert => invert = true,
                _ => return None,
            }
        }
    }
    match (count, fixed, invert) {
        (true, true, true) => Some("-Fvc"),
        (true, true, false) => Some("-Fc"),
        (true, false, true) => Some("-vc"),
        _ => None,
    }
}

pub(crate) fn grep_flag<'a>(options: &[&'a str]) -> Option<&'a str> {
    Some(match options {
        [] => "",
        ["-n", "-F"] | ["-F", "-n"] => "-nF",
        [
            flag @ ("-aF" | "-Fa" | "-aFn" | "-aFc" | "-F" | "-Fn" | "-Fc" | "-nF" | "-cF" | "-v"
            | "-vc" | "-cv" | "-vn" | "-nv" | "-Fv" | "-vF" | "-c" | "-n" | "-i" | "-in"
            | "-ni" | "-ic" | "-ci" | "-x" | "-nx" | "-xn" | "-xc" | "-cx" | "-Fx" | "-xF"
            | "-Fxn" | "-Fnx" | "-Fxc" | "-Fcx"),
        ] => *flag,
        _ => return None,
    })
}

// Only for unanchored literals. A future match can cross a read boundary by
// at most the longest needle minus one byte. Keep the BOM visible even at width 1.
#[cfg(target_os = "macos")]
fn keep_prefix(
    row: &mut Vec<u8>,
    part: &[u8],
    hit: Option<bool>,
    width: usize,
    matcher: &crate::tree::Matcher<'_>,
) -> Option<bool> {
    if hit == Some(true) {
        return hit;
    }
    if hit.is_none() && row.len() + part.len() <= 4096 {
        row.extend_from_slice(part);
        return None;
    }
    let width = width.max(3);
    let overlap = matcher.longest().unwrap() - 1;
    let start = if hit.is_some() { width } else { 0 };
    let take = overlap.max(width.saturating_sub(row.len())).min(part.len());
    row.extend_from_slice(&part[..take]);
    let found = !matcher.absent(&row[start..]) || !matcher.absent(part);
    if found {
        row.truncate(width);
    } else if part.len() >= overlap {
        row.truncate(width);
        row.extend_from_slice(&part[part.len() - overlap..]);
    } else {
        let tail = row.len() - overlap;
        row.copy_within(tail.., width);
        row.truncate(width + overlap);
    }
    Some(found)
}

#[test]
#[cfg(target_os = "macos")]
fn long_literal_rows_keep_only_the_prefix_and_overlap() {
    use crate::tree::Matcher;
    let matcher = Matcher::Choices(crate::lines::Texts::new(&["error", "warning"], false).unwrap());
    for text in ["warning", "error", "absent"] {
        for cut in 1..text.len() {
            let mut row = Vec::new();
            let mut hit = None;
            for chunk in [
                &[b'x'; 8192][..],
                &text.as_bytes()[..cut],
                &text.as_bytes()[cut..],
                &[b'z'; 8192][..],
            ] {
                hit = keep_prefix(&mut row, chunk, hit, 3, &matcher);
                assert!(row.len() <= 3 + 6, "kept {} bytes", row.len());
            }
            assert_eq!(&row[..3], b"xxx");
            assert_eq!(hit, Some(text != "absent"), "{text} at {cut}");
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub(crate) struct RgCut {
    pub width: usize,
    pub bytes: bool,
    pub check_rest: bool,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub(crate) enum RgHits {
    First(usize),
    Last(usize),
}

pub(crate) const PREVIEW_BYTES: usize = 8 << 20;

#[cfg(target_os = "macos")]
fn matching_row<'a>(rows: &mut &'a [u8], at: usize, number: &mut u64) -> &'a [u8] {
    let start = memrchr(b'\n', &rows[..at]).map_or(0, |i| i + 1);
    let end = memchr(b'\n', &rows[at..]).map_or(rows.len(), |i| at + i + 1);
    *number += memchr_iter(b'\n', &rows[..start]).count() as u64 + 1;
    let row = &rows[start..end];
    *rows = &rows[end..];
    row
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct LastHits {
    rows: std::collections::VecDeque<(u64, Box<[u8]>)>,
    bytes: usize,
    needed: usize,
}

#[cfg(target_os = "macos")]
impl LastHits {
    // Search successively wider windows from the end of the block. Forward
    // matching inside each window skips long gaps without probing every line.
    fn retain(
        &mut self,
        mut rows: &[u8],
        mut number: u64,
        hit: Option<bool>,
        matcher: &crate::tree::Matcher<'_>,
        limit: usize,
        prefix: Option<usize>,
    ) {
        if hit == Some(false) {
            return;
        }
        let mut selected = Vec::new();
        let mut hits = std::collections::VecDeque::new();
        let mut span = 256;
        while !rows.is_empty() && selected.len() < limit {
            let start =
                memrchr(b'\n', &rows[..rows.len().saturating_sub(span)]).map_or(0, |i| i + 1);
            let mut window = &rows[start..];
            rows = &rows[..start];
            span = (span * 4).min(16384);
            if number != 0 {
                number -= records_in_chunk(window);
            }
            let mut line = number;
            while !window.is_empty() {
                let Some(at) = hit.map(|_| 0).or_else(|| matcher.find(window)) else {
                    break;
                };
                let row = matching_row(&mut window, at, &mut line);
                if hits.len() + selected.len() == limit {
                    hits.pop_front();
                }
                hits.push_back((line, row));
            }
            selected.extend(hits.drain(..).rev());
        }
        for (number, row) in selected.into_iter().rev() {
            let row = &row[..prefix.map_or(row.len(), |w| w.min(row.len()))];
            self.needed = (self.needed + 1).min(limit);
            // An oversized hit can fall out of the result. Keep the suffix
            // that fits and require the full set of requested hits at EOF.
            while self.rows.len() == limit || self.bytes + row.len() > PREVIEW_BYTES {
                let Some((_, old)) = self.rows.pop_front() else {
                    break;
                };
                self.bytes -= old.len();
            }
            if row.len() <= PREVIEW_BYTES {
                self.bytes += row.len();
                self.rows.push_back((number, row.into()));
            }
        }
    }
}

// A complete set of hits near EOF makes earlier matches irrelevant. Probe
// whole lines only. The forward scan still validates and numbers the file.
#[cfg(target_os = "macos")]
fn tail_start(
    file: &File,
    size: u64,
    matcher: &crate::tree::Matcher<'_>,
    mut need: usize,
) -> Option<u64> {
    use crate::tree::Matcher;
    use std::os::unix::fs::FileExt;
    const BLOCK: usize = 128 * 1024;
    // The CLI can leave a costly full scan to ripgrep. Give slow expressions
    // one block to find dense hits, more if they can skip the rest of a row.
    let large = !crate::SESSION && size > crate::tree::RG_FILE_LIMIT as u64;
    let cheap = match matcher {
        Matcher::Text(..) => true,
        Matcher::Choices(words) => words.all.patterns_len() <= 4,
        Matcher::Lines(lines) => lines
            .texts()
            .is_some_and(|words| words.all.patterns_len() <= 4),
    };
    let (width, blocks) = if cheap || matches!(matcher, Matcher::Lines(lines) if lines.skips_rows())
    {
        (BLOCK, (size / 32 / BLOCK as u64).min(64))
    } else {
        (8192, 1)
    };
    let chunk = &mut [0; BLOCK][..width];
    let mut end = size;
    for _ in 0..blocks {
        let offset = end - width as u64;
        if file.read_exact_at(chunk, offset).is_err() {
            break;
        }
        let Some(start) = memchr(b'\n', chunk) else {
            break;
        };
        let mut rows = &chunk[start + 1..];
        if rows.is_empty() {
            break;
        }
        // Revisit the partial first row as the last row of the preceding block.
        end = offset + start as u64 + 1;
        let wanted = need;
        while !rows.is_empty()
            && let Some(at) = matcher.find(rows)
            && let Some(end) = memchr(b'\n', &rows[at..])
        {
            need -= 1;
            if need == 0 {
                return Some(offset);
            }
            rows = &rows[at + end + 1..];
        }
        if large
            && cheap
            && need == wanted
            && matches!(matcher, Matcher::Text(_, true) | Matcher::Lines(_))
            && !matcher.absent(rows)
        {
            // Required literals are present but the expression keeps rejecting them.
            return None;
        }
    }
    (!large || cheap).then_some(0)
}

/// A single-file preview. Callers discard their private buffer on any decline.
#[cfg(target_os = "macos")]
pub(crate) fn rg_preview(
    args: &[&str],
    path: &str,
    hits: RgHits,
    cut: Option<RgCut>,
    out: &mut impl Write,
) -> Outcome {
    use crate::lines::{Bounds, Syntax};
    use crate::tree::{Matcher, Request};

    let (limit, tail) = match hits {
        RgHits::First(n) => (n, false),
        RgHits::Last(n @ 1..=128) => (n, true),
        _ => return None,
    };
    let (flag, needle) = match args {
        [flag @ ("-n" | "-nF" | "-Fn" | "-F"), needle] => (*flag, *needle),
        [needle] | ["-N", needle] => {
            // A plain CLI head on a small file uses less memory without a 128 KiB scan buffer.
            if !crate::EMBEDDED
                && !crate::SESSION
                && !tail
                && cut.is_none()
                && std::fs::metadata(path).ok()?.len() < 128 << 10
            {
                return None;
            }
            ("", *needle)
        }
        _ => return None,
    };
    if !needle.is_ascii() || needle.len() > 128 || needle.contains('\r') {
        return None;
    }
    pattern(needle)?;
    let mode = if matches!(flag, "-F" | "") {
        Mode::Print
    } else {
        Mode::Number
    };
    let syntax = if matches!(flag, "-n" | "") {
        Syntax::Ripgrep
    } else {
        Syntax::Fixed
    };
    let matcher = Request::matcher(&[needle], syntax, false, Bounds::Open, None)?;
    let (file, meta) = crate::files::regular_info(path)?;
    let start = if tail && meta.len() >= 16 << 20 {
        tail_start(&file, meta.len(), &matcher, limit)?
    } else {
        // A prefix can close the search pipe early and change the exit status.
        if !crate::SESSION && meta.len() > crate::tree::RG_FILE_LIMIT as u64 {
            return None;
        }
        0
    };
    // For a few alternatives, separate vector searches rule out whole blocks.
    // Only split confirmed literal choices. Regex literals come from the parser.
    let mut literals = Vec::new();
    if start == 0 && meta.len() >= 1 << 20 {
        match &matcher {
            Matcher::Choices(words)
                if words.all.patterns_len() <= 4 && words.all.min_pattern_len() >= 2 =>
            {
                literals.extend(needle.split('|').map(Finder::new));
            }
            Matcher::Lines(lines) => literals.extend(lines.required.iter().map(Finder::new)),
            _ => {}
        }
    }
    let absent = |rows: &[u8]| {
        if literals.is_empty() {
            // A forward search already uses this matcher to find the first hit.
            tail && matcher.absent(rows)
        } else {
            literals.iter().all(|f| f.find(rows).is_none())
        }
    };
    let mut last = LastHits::default();
    let mut input = (&file).take(meta.len());
    let mut first = true;
    let mut index = 0;
    let check_utf8 = cut.is_some_and(|c| c.check_rest && !c.bytes);
    let prefix = cut.filter(|c| c.bytes).map(|c| c.width);
    let remaining = std::cell::Cell::new(limit);
    let mut advance_io = crate::files::file_read_ahead(&file, meta.len());
    let skip = std::cell::Cell::new(start);
    let selecting = |bytes| {
        advance_io(bytes);
        if start != 0 {
            skip.set(skip.get().saturating_sub(bytes as u64));
        }
        check_utf8 || remaining.get() != 0
    };
    let append = |row: &mut Vec<u8>, part: &[u8], hit| match (prefix, &matcher) {
        (Some(width @ 1..=1024), Matcher::Text(_, false) | Matcher::Choices(_)) => {
            keep_prefix(row, part, hit, width, &matcher)
        }
        _ => append_row(row, part, hit),
    };
    // The matcher already located the newline. Avoid splitting each hit again.
    let mut write_hit = |row: &[u8], index| {
        let Some(cut) = cut else {
            return mode.emit(|| row, index, out);
        };
        let mut left = cut.width;
        if matches!(mode, Mode::Number) {
            let (digits, start) = decimal(index, 0, b':');
            let n = left.min(digits.len() - start);
            out.write_all(&digits[start..start + n])?;
            left -= n;
        }
        if !cut.bytes && !row.is_ascii() {
            let text = simdutf8::basic::from_utf8(row).map_err(io::Error::other)?;
            left = character_prefix(text, left);
        }
        if row.len() <= left && row.ends_with(b"\n") {
            return out.write_all(row);
        }
        out.write_all(&row[..left.min(row.len())])?;
        out.write_all(b"\n")
    };
    let emit = |mut rows: &[u8], hit: Option<bool>| {
        let mut left = remaining.get();
        if first {
            first = false;
            if rows.starts_with(b"\xef\xbb\xbf")
                || rows.starts_with(b"\xff\xfe")
                || rows.starts_with(b"\xfe\xff")
            {
                return Ok(false);
            }
        }
        // When cut comes first, malformed characters outside the selection can still fail.
        if check_utf8 && simdutf8::basic::from_utf8(rows).is_err() {
            return Ok(false);
        }
        // Keep checking for binary data through EOF, even after the last hit.
        if left == 0 {
            return Ok(true);
        }
        if matches!(matcher, Matcher::Lines(_))
            && !rows.is_ascii()
            && (matcher.only_ascii() || !check_utf8 && simdutf8::basic::from_utf8(rows).is_err())
        {
            return Ok(false);
        }
        // A retained prefix may no longer contain the text that matched.
        let skipped = skip.get() != 0 || (hit.is_none() && rows.len() >= 4096 && absent(rows));
        if tail || skipped {
            if matches!(mode, Mode::Number) {
                index += records_in_chunk(rows);
            }
            if !skipped {
                last.retain(rows, index, hit, &matcher, limit, prefix);
            }
            return Ok(true);
        }
        if let Some(found) = hit {
            index += 1;
            if found {
                write_hit(rows, index)?;
                remaining.set(left - 1);
            }
            return Ok(true);
        }
        while left != 0
            && let Some(hit) = matcher.find(rows)
        {
            let row = matching_row(&mut rows, hit, &mut index);
            write_hit(row, index)?;
            left -= 1;
        }
        remaining.set(left);
        if left != 0 && matches!(mode, Mode::Number) {
            index += records_in_chunk(rows);
        }
        Ok(true)
    };
    match scan_selected(&mut input, true, selecting, append, emit) {
        Err(e) => Some(Err(e)),
        Ok(true) if input.limit() == 0 && crate::diff::unchanged(&file, &meta) => {
            if !tail {
                return Some(Ok(u8::from(limit == remaining.get())));
            }
            if last.rows.len() != last.needed || start != 0 && last.needed < limit {
                return None;
            }
            let status = u8::from(last.rows.is_empty());
            let mut rows = last.rows.into_iter();
            Some(
                rows.try_for_each(|(n, row)| write_hit(&row, n))
                    .map(|()| status),
            )
        }
        _ => None,
    }
}

#[test]
#[cfg(target_os = "macos")]
fn sparse_first_hits_keep_split_matches_and_line_numbers() {
    let mut data = b"skip\n".repeat(200_000);
    // Split "warning" across reads, beyond the retained prefix.
    data.resize((1 << 20) - 3, b'x');
    data.extend_from_slice(b"warning\nxerror\nerror\n");
    data.extend_from_slice(&[b'\n'; 4096]);
    let mut file = tempfile::NamedTempFile::new_in(".").unwrap();
    file.write_all(&data).unwrap();
    let path = file.path().file_name().unwrap().to_str().unwrap();
    let cut = Some(RgCut {
        width: 12,
        bytes: true,
        check_rest: false,
    });
    for (flag, pattern, expected) in [
        ("-n", "warning|error", "200001:xxxxx\n200002:xerro\n"),
        ("-N", "warning$|^error$", "xxxxxxxxxxxx\nerror\n"),
    ] {
        let mut out = Vec::new();
        let status = rg_preview(&[flag, pattern], path, RgHits::First(2), cut, &mut out);
        assert_eq!(status.unwrap().unwrap(), 0);
        assert_eq!(out, expected.as_bytes());
    }
}

/// Whether a pattern means just itself in each dialect, also as the new text of `sed`.
pub(crate) fn literal(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" _-=:/,@%#\"'<>;!~".contains(&b))
}

/// A search for `key=7` or `12:30` in a log took ten times as long as one for `key`.
#[test]
#[cfg(target_os = "macos")]
fn signs_without_a_meaning_need_no_other_program() {
    let file = tempfile::NamedTempFile::new_in(".").unwrap();
    let path = file.path().file_name().unwrap().to_str().unwrap();
    for sign in "=:/,@%#\"'<>;!~".chars() {
        let word = format!("a{sign}7");
        std::fs::write(path, format!("x{word}y {word}\na7\n{word}\nA{sign}7\n")).unwrap();
        let mut calls = vec![
            ("grep", vec!["-c".to_owned(), word.clone()]),
            ("grep", vec!["-n".to_owned(), format!("^{word}")]),
        ];
        if sign != '/' {
            calls.push(("sed", vec!["-n".to_owned(), format!("/{word}/p")]));
            calls.push(("sed", vec![format!("s/{word}/b{sign}8/g")]));
            calls.push(("awk", vec![format!("/{word}/{{print $1}}")]));
        }
        for (tool, args) in calls {
            let args: Vec<_> = args.iter().map(String::as_str).chain([path]).collect();
            let want = std::process::Command::new(tool)
                .args(&args)
                .output()
                .unwrap();
            let mut out = Vec::new();
            let status = run(tool, &args, &mut out, None, true);
            assert_eq!(status.unwrap().unwrap(), 0, "{tool} {args:?}");
            assert_eq!(out, want.stdout, "{tool} {args:?}");
        }
    }
}

pub(crate) fn utf8_locale() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .find_map(|key| env::var_os(key).filter(|s| !s.is_empty()))
        .is_some_and(|s| s == "UTF-8" || s.as_encoded_bytes().ends_with(b".UTF-8"))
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
    if let ["cat", "-n", path, "::", "sed", "-n", script]
    | ["nl", "-ba", path, "::", "sed", "-n", script]
    | ["nl", "-b", "a", path, "::", "sed", "-n", script] = args
    {
        let range = script.strip_suffix('p')?;
        let (lo, hi) = range.split_once(',').unwrap_or((range, range));
        let (start, end) = (number(lo)?, number(hi)?);
        if start > end || lo.starts_with('0') || hi.starts_with('0') || path.starts_with('-') {
            return None;
        }
        let nl = args[0] == "nl";
        if crate::files::standard_mode()
            && let Some(file) = regular(path)
            && let Some(selected) = select_lines(file, start, end, nl)
        {
            // Number the excerpt only, skipping prefixes and pipe traffic for all other rows.
            return Some(selected.and_then(|data| number_lines(&data, start as u64, true, out)));
        }
        return Some(native_numbered(nl, path, script));
    }
    let (needle, path, mode) = match args {
        ["grep", "-aF", n, p, "::", "wc", "-l"]
        | ["cat", p, "::", "grep", "-aF", n, "::", "wc", "-l"] => (*n, *p, Mode::Wc),
        ["cat", p, "::", "grep", "-aF", n] => (*n, *p, Mode::Print),
        _ => return None,
    };
    if crate::files::standard_mode()
        && let Some(finder) = pattern(needle)
        && let Some(mut file) = regular(path)
    {
        if c {
            return Some(grep(file, finder, mode, false, out));
        }
        if utf8_locale()
            && let Some(data) = read_text(&mut file)
            && std::str::from_utf8(&data).is_ok()
        {
            return Some(grep(&data[..], finder, mode, false, out));
        }
        return Some(file.rewind().and_then(|()| {
            native_pipeline(false, path, needle, matches!(mode, Mode::Wc), Some(file))
        }));
    }
    if path.starts_with('-') && path != "-" || needle.starts_with('-') {
        return None;
    }
    Some(native_pipeline(
        args[0] == "cat",
        path,
        needle,
        matches!(mode, Mode::Wc),
        None,
    ))
}

fn native_numbered(nl: bool, path: &str, script: &str) -> io::Result<u8> {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    let (exe, flag) = if nl {
        ("/usr/bin/nl", "-ba")
    } else {
        ("/bin/cat", "-n")
    };
    let mut source = Command::new(exe)
        .args([flag, path])
        .stdout(Stdio::piped())
        .spawn()?;
    let status = Command::new("/usr/bin/sed")
        .args(["-n", script])
        .stdin(source.stdout.take().unwrap())
        .status();
    source.wait()?;
    let status = status?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8)
}

// Restrict fallback to the same grammar, including when a literal operand is "::".
fn native_pipeline(
    cat: bool,
    path: &str,
    needle: &str,
    count: bool,
    input: Option<File>,
) -> io::Result<u8> {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    let mut grep = Command::new("/usr/bin/grep");
    grep.args(["-aF", needle]);
    if count {
        grep.stdout(Stdio::piped());
    }
    let mut source = if let Some(file) = input {
        grep.stdin(file);
        None
    } else if cat {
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
    Verbatim,
    Project(Option<u8>, usize),
    Index,
    Number,
    Count,
    Wc,
}
impl Mode {
    fn emit<'a>(
        self,
        row: impl FnOnce() -> &'a [u8],
        index: u64,
        out: &mut impl Write,
    ) -> io::Result<()> {
        match self {
            Mode::Index => write_number(out, index, 0, b'\n')?,
            Mode::Project(sep, n) => {
                out.write_all(awk_value(body(row()), sep, n))?;
                out.write_all(b"\n")?;
            }
            Mode::Print | Mode::Number | Mode::Verbatim => {
                if matches!(self, Mode::Number) {
                    write_number(out, index, 0, b':')?;
                }
                let row = row();
                out.write_all(row)?;
                if !matches!(self, Mode::Verbatim) && row[row.len() - 1] != b'\n' {
                    out.write_all(b"\n")?;
                }
            }
            Mode::Count | Mode::Wc => {}
        }
        Ok(())
    }
}

fn grep(
    input: impl Read,
    finder: Finder<'_>,
    mode: Mode,
    first: bool,
    out: &mut impl Write,
) -> io::Result<u8> {
    let mut search = Search {
        first,
        ..Search::default()
    };
    scan_chunks(input, false, |buf| {
        search.scan(buf, &finder, mode, out)?;
        Ok(!search.settled())
    })?;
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

#[derive(Clone, Default)]
struct Search {
    space: bool,
    equals: Option<(Option<u8>, usize)>,
    prefix: bool,
    suffix: bool,
    ignore_case: bool,
    invert: bool,
    validate_utf8: bool,
    first: bool,
    matches: u64,
    index: u64,
}

impl Search {
    fn settled(&self) -> bool {
        self.first && self.matches > 0
    }

    fn regions(
        mut self,
        file: &File,
        meta: &std::fs::Metadata,
        finder: &Finder<'_>,
        mode: Mode,
        tool: &str,
        out: &mut impl Write,
    ) -> Outcome {
        let bom = |head: &[u8]| {
            [&b"\xef\xbb\xbf"[..], b"\xff\xfe", b"\xfe\xff"]
                .iter()
                .any(|mark| head.starts_with(mark))
        };
        if tool == "rg" {
            use std::os::unix::fs::FileExt;
            let mut start = [0; 3];
            file.read_exact_at(&mut start, 0).ok()?;
            if bom(&start) {
                return None;
            }
        }
        if self.first {
            // Most discarded searches end within the first lines.
            let rows = regions::head(file)?;
            if plain(&rows) && self.valid_text(&rows, finder) {
                let mut probe = self.clone();
                probe.scan(&rows, finder, mode, &mut io::sink()).ok()?;
                if probe.settled() {
                    return Some(Ok(0));
                }
            }
        }
        // The host tools count matches and lines in 32 bits.
        if meta.len() > i32::MAX as u64 && !matches!(mode, Mode::Print | Mode::Verbatim) {
            return None;
        }
        let numbered = matches!(mode, Mode::Number | Mode::Index);
        let work = |rows: &[u8], index, out: &mut Vec<u8>| {
            let mut part = self.clone();
            part.index = index;
            let _ = part.scan(rows, finder, mode, out);
            [part.matches, 0]
        };
        let check = |rows: &[u8]| plain(rows) && self.valid_text(rows, finder);
        let done = regions::run(file, meta, Some(&check), numbered, work, out)?;
        Some(done.and_then(|[matches, _]| {
            self.matches = matches;
            let status = self.finish(mode, out)?;
            Ok(if matches!(tool, "grep" | "rg") {
                status
            } else {
                0
            })
        }))
    }

    fn in_memory(
        mut self,
        data: &[u8],
        finder: &Finder<'_>,
        mode: Mode,
        out: &mut impl Write,
    ) -> Outcome {
        if !self.valid_text(data, finder) {
            return None;
        }
        if let Err(error) = self.scan(data, finder, mode, out) {
            return Some(Err(error));
        }
        Some(self.finish(mode, out))
    }

    fn spaced_prefix<'a>(&mut self, pattern: &'a str) -> Option<&'a str> {
        let text = pattern.strip_prefix('^')?.strip_suffix("[[:space:]]+")?;
        if text.is_empty() || text.len() > 128 || !literal(text) {
            return None;
        }
        self.space = true;
        self.prefix = true;
        Some(text)
    }

    fn valid_text(&self, buf: &[u8], finder: &Finder<'_>) -> bool {
        // BSD grep may classify non-ASCII spaces according to the locale.
        !self.validate_utf8
            || (from_utf8(buf).is_ok()
                && (!self.space
                    || finder
                        .find_iter(buf)
                        .all(|i| buf.get(i + finder.needle().len()).is_none_or(u8::is_ascii))))
    }

    fn literal<'a>(&mut self, pattern: &'a str) -> Option<&'a str> {
        self.prefix = pattern.starts_with('^');
        self.suffix = pattern.ends_with('$');
        if (self.prefix || self.suffix) && (self.invert || self.ignore_case) {
            return None;
        }
        let text = pattern.strip_prefix('^').unwrap_or(pattern);
        let text = text.strip_suffix('$').unwrap_or(text);
        (!text.is_empty() && literal(text)).then_some(text)
    }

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

    // Hold only the requested output until the final block passes validation.
    fn collect(
        mut self,
        f: &File,
        finder: Finder<'_>,
        mode: Mode,
        tool: &str,
        out: &mut impl Write,
    ) -> Outcome {
        if let Some(meta) = wide(f) {
            return self.regions(f, &meta, &finder, mode, tool, out);
        }
        let mut selected = Vec::new();
        let mut check_bom = tool == "rg";
        match scan_chunks(f, true, |buf| {
            // Chunks end at record boundaries. A UTF-8 match cannot start inside a scalar.
            if !self.valid_text(buf, &finder) {
                return Ok(false);
            }
            if check_bom {
                if buf.starts_with(b"\xef\xbb\xbf")
                    || buf.starts_with(b"\xff\xfe")
                    || buf.starts_with(b"\xfe\xff")
                {
                    return Ok(false);
                }
                check_bom = false;
            }
            self.scan(buf, &finder, mode, &mut selected)?;
            // The shell discards tentative output on fallback. Check its tighter bound
            // once per block so very short matches can still use Vec's fast writes.
            if crate::EMBEDDED {
                out.write_all(&selected)?;
                selected.clear();
            }
            Ok(!self.settled()
                && selected.len() <= MAX_TEXT as usize
                && self.matches <= i32::MAX as u64
                && self.index <= i32::MAX as u64)
        }) {
            Ok(false) if !self.settled() => None,
            Err(e) => Some(Err(e)),
            Ok(_) => Some(
                out.write_all(&selected)
                    .and_then(|()| self.finish(mode, out))
                    .map(|status| {
                        if matches!(tool, "grep" | "rg") {
                            status
                        } else {
                            0
                        }
                    }),
            ),
        }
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
            let end = memchr(b'\n', &buf[hit..]).map_or(buf.len(), |n| hit + n + 1);
            if matches!(mode, Mode::Number | Mode::Index) {
                self.index += memchr_iter(b'\n', &buf[..hit]).count() as u64 + 1;
            }
            // The first hit can fail a suffix test even if a later hit ends the row.
            let tail = &buf[hit..end];
            if (self.prefix && hit > 0 && buf[hit - 1] != b'\n')
                || (self.space
                    && !matches!(
                        tail.get(finder.needle().len()),
                        Some(b' ' | b'\t' | 11..=13)
                    ))
                || (self.suffix
                    && (!body(tail).ends_with(finder.needle())
                        || (self.prefix && body(tail).len() != finder.needle().len())))
            {
                buf = &buf[end..];
                continue;
            }
            let row = || &buf[memrchr(b'\n', &buf[..hit]).map_or(0, |i| i + 1)..end];
            let field = |sep, n| awk_value(body(row()), sep, n);
            if let Some((sep, n)) = self.equals
                && field(sep, n) != finder.needle()
            {
                buf = &buf[end..];
                continue;
            }
            self.matches += 1;
            if self.first {
                break;
            }
            mode.emit(row, self.index, out)?;
            buf = &buf[end..];
        }
        if matches!(mode, Mode::Number | Mode::Index) {
            self.index += records_in_chunk(buf);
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

pub(crate) fn substitution(script: &str) -> Option<(&str, &str)> {
    let (from, to) = script
        .strip_prefix("s/")?
        .strip_suffix("/g")?
        .split_once('/')?;
    (!from.is_empty() && from.len() <= 128 && literal(from) && literal(to)).then_some((from, to))
}

// Only admit operations whose boundaries are identical on valid UTF-8.
// Consume the validated bytes themselves, never reopen a checked pathname.
#[cfg(target_os = "macos")]
pub(crate) fn batch_text(tool: &str, args: &[&str], out: &mut impl Write) -> Outcome {
    let (&path, opts) = args.split_last()?;
    let replacement = match (tool, opts) {
        ("grep", ["-c", "^" | "."]) if env::var_os("GREP_OPTIONS").is_none() => None,
        ("awk", ["END {print NR}" | "END { print NR }" | "END{print NR}"])
            if !path.contains('=') =>
        {
            None
        }
        ("sed", ["-n", script]) | ("awk", [script])
            if script.starts_with('/') && verified_utf8_locale() =>
        {
            return run(tool, args, out, None, false);
        }
        ("sed", ["-n", "$="]) => None,
        ("sed" | "awk", _) if prints_last(tool, opts, path) && verified_utf8_locale() => {
            return last_record(regular(path)?, tool, true, out);
        }
        ("awk", [.., program])
            if program.starts_with("{print $") && !path.contains('=') && verified_utf8_locale() =>
        {
            return run(tool, args, out, None, false);
        }
        ("sort", [] | ["-r" | "-u"]) => {
            let collator = Collator::new()?;
            let file = regular(path)?;
            let reverse = opts == ["-r"];
            if let Some(meta) = wide(&file) {
                let unique = opts == ["-u"];
                return crate::sorted::sort(&file, &meta, unique, reverse, Some(&collator), out);
            }
            let data = text(file)?;
            if !collator.certain(&data) {
                return None;
            }
            return ordered(&data, opts == ["-u"], reverse, Some(&collator), out);
        }
        ("uniq", [] | ["-c"]) => {
            let collator = Collator::new()?;
            let data = text(regular(path)?)?;
            return collated_uniq(&data, !opts.is_empty(), &collator, out);
        }
        ("wc", [] | ["-w"]) if !path.starts_with('-') && verified_utf8_locale() => {
            return crate::files::word_count(
                regular(path)?,
                opts.first().unwrap_or(&"-lwc"),
                path,
                true,
                out,
            );
        }
        ("comm", _) => {
            let collator = Collator::new()?;
            return crate::streams::comm(std::path::Path::new(""), args, Some(&collator), out);
        }
        ("cut", _) => {
            cut_text(opts, "", &mut io::sink())?.ok()?;
            if !verified_utf8_locale() {
                return None;
            }
            let file = regular(path)?;
            if let Some(meta) = wide(&file) {
                let work = |rows: &[u8], out: &mut Vec<u8>| {
                    // A dense result may be streamed in a second pass. Check
                    // the bytes actually being processed, even after validation.
                    from_utf8(rows)
                        .ok()
                        .and_then(|rows| cut_text(opts, rows, out))
                        .unwrap_or_else(|| Err(io::ErrorKind::InvalidData.into()))
                };
                return filter(&file, &meta, Some(&valid_utf8), work, out);
            }
            let data = text(file)?;
            return cut_text(opts, from_utf8(&data).ok()?, out);
        }
        ("sed", [script]) => Some(substitution(script)?),
        _ => return None,
    };
    if !verified_utf8_locale() {
        return None;
    }
    let file = regular(path)?;
    if let Some((from, to)) = replacement {
        if let Some(meta) = wide(&file) {
            let work = |rows: &[u8], out: &mut _| substitute(rows, from, to, out);
            return filter(&file, &meta, Some(&valid_utf8), work, out);
        }
        let data = text(file)?;
        from_utf8(&data).ok()?;
        return Some(substitute(&data, from, to, out));
    }
    let rows = if opts == ["-c", "."] {
        Rows::Nonempty
    } else {
        Rows::All
    };
    count_rows(tool, &file, rows, true, out)
}

// Messages and file changes do not depend on these two locales.
pub(crate) fn english_utf8() -> bool {
    !crate::SESSION
        && !crate::EMBEDDED
        && env::var_os("NLSPATH").is_none()
        && ["LC_ALL", "LC_CTYPE", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(env::var_os)
            .all(|s| s.is_empty() || s == "en_US.UTF-8" || s == "C.UTF-8")
        && utf8_locale()
}

#[cfg(target_os = "macos")]
pub(crate) fn verified_utf8_locale() -> bool {
    if !utf8_locale() {
        return false;
    }
    // SAFETY: the empty name resolves the environment in a private locale.
    // Never change the process locale or accept an unrecognized UTF-8 suffix.
    unsafe {
        let locale = libc::newlocale(libc::LC_ALL_MASK, c"".as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return false;
        }
        libc::freelocale(locale);
    }
    true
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

fn awk_action(action: &str, sep: Option<u8>) -> Option<Mode> {
    Some(match action.trim_start_matches([' ', '\t']) {
        "" | "{print}" | "{print $0}" => Mode::Print,
        "{print NR}" => Mode::Index,
        "{print NR \":\" $0}" => Mode::Number,
        "{n++} END {print n+0}" => Mode::Count,
        action => Mode::Project(sep, awk_field(action)?),
    })
}

// Mode None computes the maximum by raising the threshold after each hit.
fn awk_lengths(
    f: impl Read,
    mut limit: usize,
    mode: Option<Mode>,
    out: &mut impl Write,
) -> Outcome {
    let (mut index, mut matches) = (0u64, 0u64);
    let mut selected = Vec::new();
    let numbered = matches!(mode, Some(Mode::Number | Mode::Index));
    match scan_chunks(f, true, |mut buf| {
        let mut uncounted = buf;
        if limit == 0 {
            let first = buf.iter().position(|&b| b != b'\n').unwrap_or(buf.len());
            buf = &buf[first..];
        }
        while buf.len() > limit {
            // Every record ending inside this window fits, even if there are many.
            if let Some(i) = memrchr(b'\n', &buf[..=limit]) {
                buf = &buf[i + 1..];
                continue;
            }
            let end = memchr(b'\n', &buf[limit + 1..]).map_or(buf.len(), |i| limit + 2 + i);
            let (row, rest) = buf.split_at(end);
            if let Some(mode) = mode {
                if numbered {
                    index += 1 + memchr_iter(b'\n', &uncounted[..uncounted.len() - buf.len()])
                        .count() as u64;
                    uncounted = rest;
                }
                matches += 1;
                mode.emit(|| row, index, &mut selected)?;
            } else {
                limit = body(row).len();
            }
            buf = rest;
        }
        if numbered {
            index += records_in_chunk(uncounted);
        }
        Ok(selected.len() <= MAX_TEXT as usize
            && index <= i32::MAX as u64
            && matches <= i32::MAX as u64)
    }) {
        Ok(false) => None,
        Err(e) => Some(Err(e)),
        Ok(true) => Some(
            match mode {
                None => writeln!(out, "{limit}"),
                Some(Mode::Count) => writeln!(out, "{}", matches),
                _ => out.write_all(&selected),
            }
            .map(|_| 0),
        ),
    }
}

fn awk_total(input: impl Read, fields: bool, out: &mut impl Write) -> Outcome {
    let mut total = 0u64;
    let mut prev_space = true;
    match checked_blocks(input, true, |buf| {
        total += if fields {
            crate::files::word_counts::<true>(buf, &mut prev_space).0
        } else {
            (buf.len() - memchr_iter(b'\n', buf).count()) as u64
        };
        // Beyond this point awk's floating-point sum may round an integer.
        Ok(total <= 1 << 53)
    }) {
        Ok(true) => Some(writeln!(out, "{total}").map(|_| 0)),
        Ok(false) => None,
        Err(e) => Some(Err(e)),
    }
}

fn awk_field(program: &str) -> Option<usize> {
    field_number(program.strip_prefix("{print $")?.strip_suffix('}')?)
}

fn field_number(digits: &str) -> Option<usize> {
    let field = number(digits)?;
    (field <= 99 && !digits.starts_with('0')).then_some(field)
}

fn awk_bounds(condition: &str) -> Option<(usize, usize)> {
    fn bound(s: &str, op: &str) -> Option<usize> {
        let ws = [' ', '\t'];
        let n = s
            .trim_matches(ws)
            .strip_prefix("NR")?
            .trim_start_matches(ws)
            .strip_prefix(op)?
            .trim_start_matches(ws);
        if n.starts_with('0') {
            return None;
        }
        number(n)
    }
    let (start, end) = if let Some((a, b)) = condition.split_once("&&") {
        (bound(a, ">=")?, bound(b, "<=")?)
    } else if let Some((a, b)) = condition.split_once(',') {
        (bound(a, "==")?, bound(b, "==")?)
    } else if let Some(n) = bound(condition, "<=") {
        (1, n)
    } else {
        let n = bound(condition, "==")?;
        (n, n)
    };
    (start <= end).then_some((start, end))
}

fn awk_excerpt(
    f: File,
    start: usize,
    end: usize,
    sep: Option<u8>,
    field: Option<usize>,
    out: &mut impl Write,
) -> Outcome {
    Some(
        select_lines(f, start, end, false)?.and_then(|mut selected| {
            if let Some(field) = field {
                awk(&selected, sep, field, out)
            } else {
                if !selected.is_empty() && !selected.ends_with(b"\n") {
                    selected.push(b'\n');
                }
                out.write_all(&selected).map(|_| 0)
            }
        }),
    )
}

// Keep only the requested bytes. Both awk and sed read the tail through EOF.
fn select_lines(f: File, start: usize, end: usize, pages: bool) -> Option<io::Result<Vec<u8>>> {
    let mut selected = Vec::new();
    let mut line = 1;
    let mut slash = false;
    match checked_blocks(f, true, |buf| {
        // BSD nl can reset numbering at page breaks, even across two reads.
        if pages {
            if (slash && buf.starts_with(b":")) || memchr::memmem::find(buf, b"\\:").is_some() {
                return Ok(false);
            }
            slash = buf.ends_with(b"\\");
        }
        let part = crate::files::line_range(buf, &mut line, start, end);
        if selected.len() + part.len() > MAX_TEXT as usize {
            return Ok(false);
        }
        selected.extend_from_slice(part);
        Ok(true)
    }) {
        Ok(false) => None,
        Err(e) => Some(Err(e)),
        Ok(true) => Some(Ok(selected)),
    }
}

fn number_lines(data: &[u8], first: u64, all: bool, out: &mut impl Write) -> io::Result<u8> {
    let mut prefix = LineNumber::new(first);
    for row in split(data) {
        if all || row != b"\n" {
            out.write_all(prefix.next())?;
        } else {
            out.write_all(b"      \t")?;
        }
        out.write_all(row)?;
    }
    Ok(0)
}

#[cfg(target_os = "macos")]
#[test]
fn utf8_records_check_split_characters_before_printing() {
    let mut out = Vec::new();
    assert!(last_record(File::open(".").unwrap(), "sed", true, &mut out).is_none());
    assert!(out.is_empty());
    if !verified_utf8_locale() {
        return;
    }
    let file = tempfile::NamedTempFile::new_in(".").unwrap();
    let name = file.path().file_name().unwrap().to_str().unwrap();
    let mut data = vec![b'x'; 131_071];
    data.extend_from_slice("é\nlast".as_bytes());
    for (tool, args, want) in [
        ("sed", &["-n", "$p", name][..], "last"),
        ("awk", &["END {print $0}", name], "last\n"),
        ("awk", &["END {print NR}", name], "2\n"),
        ("sed", &["-n", "$=", name], "2\n"),
        ("sed", &["-n", "/last/p", name], "last"),
    ] {
        std::fs::write(name, &data).unwrap();
        let mut out = Vec::new();
        assert_eq!(batch_text(tool, args, &mut out).unwrap().unwrap(), 0);
        assert_eq!(out, want.as_bytes());
        out.clear();
        let mut invalid = data.clone();
        invalid[131_072] = 0xff;
        std::fs::write(name, &invalid).unwrap();
        assert!(batch_text(tool, args, &mut out).is_none());
        assert!(out.is_empty());
    }
}

fn prints_last(tool: &str, opts: &[&str], path: &str) -> bool {
    match (tool, opts) {
        ("sed", ["-n", "$p"]) => true,
        ("awk", ["END {print}" | "END{print}" | "END {print $0}" | "END{print $0}"]) => {
            !path.contains('=')
        }
        _ => false,
    }
}

fn last_record(f: File, tool: &str, utf8: bool, out: &mut impl Write) -> Outcome {
    let mut last = Vec::new();
    match scan_chunks(f, true, |buf| {
        // scan_chunks rejoins complete records, including a scalar split by a read.
        if utf8 && from_utf8(buf).is_err() {
            return Ok(false);
        }
        let start = memrchr(b'\n', body(buf)).map_or(0, |i| i + 1);
        last.clear();
        last.extend_from_slice(&buf[start..]);
        Ok(true)
    }) {
        Ok(false) => None,
        Err(_) if utf8 => None,
        Err(e) => Some(Err(e)),
        Ok(true) => {
            // sed preserves the terminator. AWK prints ORS even on empty input.
            if tool == "awk" && !last.ends_with(b"\n") {
                last.push(b'\n');
            }
            Some(out.write_all(&last).map(|_| 0))
        }
    }
}

fn awk_value(mut line: &[u8], sep: Option<u8>, field: usize) -> &[u8] {
    if let Some(sep) = sep {
        let missing = if field == 1 { line } else { &[] };
        return column(line, sep, field).unwrap_or(missing);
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
            return &line[..end];
        }
        line = &line[end..];
    }
    &[]
}

fn awk(data: &[u8], sep: Option<u8>, field: usize, out: &mut impl Write) -> io::Result<u8> {
    for row in split(data) {
        out.write_all(awk_value(body(row), sep, field))?;
        out.write_all(b"\n")?;
    }
    Ok(0)
}

// Decimal prefixes on every output line share one stack buffer and one write.
fn decimal(mut n: u64, width: usize, suffix: u8) -> ([u8; 21], usize) {
    let mut bytes = [b' '; 21];
    bytes[20] = suffix;
    let mut start = 20;
    loop {
        start -= 1;
        bytes[start] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return (bytes, start.min(20 - width));
        }
    }
}

fn write_number(out: &mut impl Write, n: u64, width: usize, suffix: u8) -> io::Result<()> {
    let (bytes, start) = decimal(n, width, suffix);
    out.write_all(&bytes[start..])
}

pub(crate) fn push_number(out: &mut Vec<u8>, n: u64) {
    let (bytes, start) = decimal(n, 0, b':');
    out.extend_from_slice(&bytes[start..]);
}

// Consecutive line numbers usually differ by just the units digit.
pub struct LineNumber {
    bytes: [u8; 21],
    start: usize,
}

impl LineNumber {
    pub fn new(first: u64) -> Self {
        let (bytes, start) = decimal(first - 1, 6, b'\t');
        Self { bytes, start }
    }

    pub fn next(&mut self) -> &[u8] {
        let mut i = 19;
        while self.bytes[i] == b'9' {
            self.bytes[i] = b'0';
            i -= 1;
        }
        if self.bytes[i] == b' ' {
            self.bytes[i] = b'1';
            self.start = self.start.min(i);
        } else {
            self.bytes[i] += 1;
        }
        &self.bytes[self.start..]
    }
}

pub(crate) fn runs(mut data: &[u8]) -> impl Iterator<Item = (&[u8], usize)> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let width = memchr(b'\n', data).map_or(data.len(), |i| i + 1);
        let row = &data[..width];
        // Compare whole groups of already verified records, then narrow the boundary.
        let mut end = width;
        while data[end..].starts_with(&data[..end]) {
            end *= 2;
        }
        let mut span = end;
        while span > width {
            span /= 2;
            if data[end..].starts_with(&data[..span]) {
                end += span;
            }
        }
        data = &data[end..];
        let mut count = end / width;
        if !data.is_empty() && data == body(row) {
            count += 1;
            data = &[];
        }
        Some((row, count))
    })
}

// A repeated list may end partway through its last copy. Only discard
// whole rows, after checking every byte of the overlap, including the tail.
pub(crate) fn unique_span(data: &[u8]) -> &[u8] {
    if data.len() >= 4096 && data.ends_with(b"\n") {
        // Bound the search on ordinary, non-repeating input.
        let end = (data.len() / 2).min(64 << 10);
        if let Some(i) = memchr::memmem::find(&data[1..end + 32], &data[..32]) {
            let period = i + 1;
            if data[i] == b'\n' && data[period..] == data[..data.len() - period] {
                return &data[..period];
            }
        }
    }
    data
}

fn distinct(input: impl Read, sorted: bool, out: &mut impl Write) -> Outcome {
    // Retain one copy per key. The insertion index restores awk's input order.
    let mut seen = std::collections::HashMap::<Box<[u8]>, usize>::new();
    let mut bytes = 0;
    match scan_chunks(input, true, |buf| {
        let buf = unique_span(buf);
        // Avoid hashing common paths over and over within one read. The index
        // only suggests a candidate. Always compare the entire record.
        let mut recent = None;
        for (row, copies) in runs(buf) {
            let key = body(row);
            if copies == 1
                && buf.len() >= 32 << 10
                && let Some(tail) = key.last_chunk::<8>()
            {
                let slots = recent.get_or_insert_with(|| [b"".as_slice(); 2048]);
                let hash = u64::from_le_bytes(*tail).wrapping_mul(0x9e3779b97f4a7c15);
                let slot = &mut slots[(hash >> 53) as usize];
                if *slot == key {
                    continue;
                }
                *slot = key;
            }
            if !seen.contains_key(key) {
                bytes += key.len();
                if seen.len() == 262_144 || bytes > 16 << 20 {
                    return Ok(false);
                }
                seen.insert(key.into(), seen.len());
            }
        }
        Ok(true)
    }) {
        Ok(false) => return None,
        Err(e) => return Some(Err(e)),
        Ok(true) => (),
    }
    let mut rows: Vec<_> = seen.into_iter().collect();
    if sorted {
        rows.sort_unstable();
    } else {
        rows.sort_unstable_by_key(|r| r.1);
    }
    Some(write_lines(rows.iter().map(|(row, _)| row.as_ref()), out))
}

/// `uniq` in the order of a UTF-8 locale.
pub(crate) fn collated_uniq(
    data: &[u8],
    count: bool,
    collator: &Collator,
    out: &mut impl Write,
) -> Outcome {
    std::str::from_utf8(data).ok()?;
    // Texts that only collate alike are one group for BSD uniq.
    let mut last: Option<&[u8]> = None;
    for (row, _) in runs(data) {
        if let Some(last) = last.replace(body(row)) {
            collator.order(last, body(row))?;
        }
    }
    Some(uniq(data, count, out))
}

pub(crate) fn uniq(data: &[u8], count: bool, out: &mut impl Write) -> io::Result<u8> {
    for (row, n) in runs(data) {
        if count {
            write_number(out, n as u64, 4, b' ')?;
        }
        out.write_all(row)?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_borrows_the_prefix_of_a_long_buffered_line() {
        struct Check<'a>(&'a [u8], Vec<u8>);
        impl Write for Check<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    assert!(std::ptr::eq(bytes, self.0), "copied the buffered record");
                }
                self.1.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let row = "x".repeat(128 * 1024 + 1);
        let fields = format!("{row}:value");
        let mut out = Check(&fields.as_bytes()[..row.len()], Vec::new());
        assert_eq!(
            cut_text(&["-d:", "-f1"], &fields, &mut out)
                .unwrap()
                .unwrap(),
            0
        );
        assert_eq!(out.1, format!("{row}\n").as_bytes());
        let mut out = Check(&row.as_bytes()[..200], Vec::new());
        assert_eq!(cut_text(&["-c1-200"], &row, &mut out).unwrap().unwrap(), 0);
        assert_eq!(out.1, format!("{}\n", &row[..200]).as_bytes());
    }

    #[test]
    fn cut_counts_characters_at_block_boundaries_and_unterminated_eof() {
        let line = "a".repeat(63) + &"😀βe\u{301}字".repeat(24);
        let len = line.chars().count();
        for first in [1, 63, 64, 65, 128, len, len + 1] {
            for last in [Some(first), Some(len.max(first)), Some(len + 1), None] {
                let end = last.map(|n| n.to_string()).unwrap_or_default();
                let option = format!("-c{first}-{end}");
                let selection: String = line
                    .chars()
                    .skip(first - 1)
                    .take(last.unwrap_or(len + 1) + 1 - first)
                    .collect();
                let newline = if len >= last.unwrap_or(first) {
                    "\n"
                } else {
                    ""
                };
                let mut out = Vec::new();
                cut_text(&[&option], &format!("{line}\n{line}"), &mut out)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    out,
                    format!("{selection}\n{selection}{newline}").as_bytes(),
                    "{option}"
                );
            }
        }
    }

    #[test]
    fn cut_with_separate_delimiter_and_attached_field_stays_in_process() {
        let mut out = Vec::new();
        let input = b"1 two 3\nno-separator\n4  6\n7 eight";
        let code = cut_input(&["-d", " ", "-f2"], &input[..], &mut out);
        assert_eq!(code.unwrap().unwrap(), 0);
        assert_eq!(out, b"two\nno-separator\n\neight\n");
    }

    #[test]
    fn grep_count_handles_split_and_grouped_flags_without_fallback() {
        let rows = b"x[1]\nx1\n\nx[1]";
        for (args, expected) in [
            (&["-c", "-F", "x[1]", "input"][..], b"2\n"),
            (&["-c", "-v", "x1", "input"], b"3\n"),
            (&["-cvF", "[", "input"], b"2\n"),
            (&["-F", "-vc", "[", "input"], b"2\n"),
            (&["-v", "-F", "-c", "1", "input"], b"1\n"),
            (&["-cFv", "z", "input"], b"4\n"),
            (&["-c", "-F", "absent", "input"], b"0\n"),
        ] {
            let mut out = Vec::new();
            let code = run("grep", args, &mut out, Some(rows), true);
            assert_eq!(code.unwrap().unwrap(), u8::from(expected == b"0\n"));
            assert_eq!(&out, expected, "{args:?}");
        }
        for flags in [
            &["-c", "-F", "-"][..],
            &["-c", "-f"],
            &["-c", "-c", "-F"],
            &["-Fc", "--"],
            &["-cF", "v"],
        ] {
            assert_eq!(count_flags(flags), None);
        }
    }

    #[test]
    fn sequential_numbers_carry_and_grow() {
        for power in 1..=19 {
            let first = 10u64.pow(power) - 9;
            let mut prefix = LineNumber::new(first);
            for n in first..first + 21 {
                assert_eq!(prefix.next(), format!("{n:6}\t").as_bytes());
            }
        }
    }

    #[test]
    fn unique_span_requires_complete_identical_records() {
        for period in [
            b"\n".as_slice(),
            b"abc\n\n",
            b"z/a\nx/b\xFF\n",
            b"a long shared prefix with no delimiter yet\nb\n",
        ] {
            let mut data = period.repeat(9000 / period.len());
            assert_eq!(unique_span(&data), period);
            for at in [0, 32, 4095, data.len() / 2, data.len() - 2, data.len() - 1] {
                data[at] ^= 1;
                assert_eq!(unique_span(&data), data);
                data[at] ^= 1;
            }
        }
        let mut data = b"two\nthree\n".repeat(8192);
        data.extend_from_slice(b"two\n");
        assert_eq!(unique_span(&data), b"two\nthree\n");
        data.pop();
        assert_eq!(unique_span(&data), data);
        // Repeating bytes at an offset inside a row do not repeat whole rows.
        let mut shifted = b"before\nafter".repeat(512);
        shifted.extend_from_slice(b"before\n");
        assert_eq!(unique_span(&shifted), shifted);
    }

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
                let status = grep(
                    &bytes[..],
                    Finder::new("ab"),
                    Mode::Number,
                    false,
                    &mut actual,
                )
                .unwrap();
                assert_eq!(status, u8::from(expected.is_empty()));
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn anchored_line_numbers_survive_every_read_boundary() {
        let data = b"xab\nabx\nabab\nab\n\nab ab\ncab\nab";
        for (pattern, expected) in [
            ("^ab", "2:abx\n3:abab\n4:ab\n6:ab ab\n8:ab\n"),
            ("ab$", "1:xab\n3:abab\n4:ab\n6:ab ab\n7:cab\n8:ab\n"),
            ("^ab$", "4:ab\n8:ab\n"),
        ] {
            for i in 0..=data.len() {
                let mut search = Search::default();
                let finder = Finder::new(search.literal(pattern).unwrap());
                let mut actual = vec![];
                chunks(data[..i].chain(&data[i..]), |buf| {
                    search.scan(buf, &finder, Mode::Number, &mut actual)
                })
                .unwrap();
                assert_eq!(actual, expected.as_bytes());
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
    fn empty_records_match_scalar_across_vectors_and_short_reads() {
        let data = (0usize..8192)
            .map(|i| {
                if i.wrapping_mul(7919) % 19 < 12 {
                    b'\n'
                } else {
                    b'x'
                }
            })
            .collect::<Vec<_>>();
        let dense = [b'\n'; 8192];
        for input in [&data[..], &dense[..]] {
            for start in 0..16 {
                for size in [0, 1, 15, 16, 17, 31, 63, 4079, 4080, 4081, 8159, 8160, 8161] {
                    let buf = &input[start..start + size];
                    for prev in [false, true] {
                        let lines = buf.iter().filter(|&&x| x == b'\n').count();
                        let empty = buf.windows(2).filter(|p| *p == b"\n\n").count()
                            + usize::from(prev && buf.first() == Some(&b'\n'));
                        assert_eq!(newline_pairs(buf, prev), (lines, empty));
                    }
                }
            }
        }
        for i in (0..=data.len()).step_by(127) {
            let mut out = vec![];
            let input = data[..i].chain(&data[i..]);
            let expected = data
                .split_inclusive(|&c| c == b'\n')
                .filter(|s| *s == b"\n")
                .count();
            assert_eq!(
                stream_rows("grep", input, Rows::Empty, false, &mut out)
                    .unwrap()
                    .unwrap(),
                0
            );
            assert_eq!(out, format!("{expected}\n").as_bytes());
        }
    }

    #[test]
    fn numbered_scans_count_an_unmatched_final_record() {
        for buf in [b"".as_slice(), b"\n", b"a\nb", b"a\n\n", b"last"] {
            assert_eq!(records_in_chunk(buf), split(buf).count() as u64);
        }
        let mut search = Search {
            index: i32::MAX as u64,
            ..Search::default()
        };
        search
            .scan(
                b"last",
                &Finder::new("absent"),
                Mode::Index,
                &mut Vec::new(),
            )
            .unwrap();
        assert_eq!(search.index, i32::MAX as u64 + 1);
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
        assert!(grep(input, Finder::new("first"), Mode::Wc, false, &mut output).is_err());
        assert!(output.is_empty());
        for fields in [true, false] {
            let input = (&b"one two\n"[..]).chain(Broken);
            assert!(awk_total(input, fields, &mut output).unwrap().is_err());
            assert!(output.is_empty());
        }
        for mode in [None, Some(Mode::Index), Some(Mode::Print)] {
            let input = (&b"long record\n"[..]).chain(Broken);
            assert!(awk_lengths(input, 3, mode, &mut output).unwrap().is_err());
            assert!(output.is_empty());
        }
        let input = (&b"\n\n"[..]).chain(Broken);
        assert!(
            stream_rows("grep", input, Rows::Empty, false, &mut output)
                .unwrap()
                .is_err()
        );
        assert!(output.is_empty());
    }

    #[test]
    fn write_error_propagates() {
        let mut out = &mut [0; 1][..];
        assert!(
            grep(
                &b"abc\n"[..],
                Finder::new("a"),
                Mode::Print,
                false,
                &mut out
            )
            .is_err()
        );
    }
}
