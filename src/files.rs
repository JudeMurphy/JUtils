#[path = "privacy.rs"]
pub(crate) mod privacy;
pub(crate) mod vector;
use crate::{collate::Collator, records};
use memchr::memchr_iter;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
};

/// macOS tools behave the same with COMMAND_MODE unset or unix2003. Many apps set the latter.
pub(crate) fn standard_mode() -> bool {
    std::env::var_os("COMMAND_MODE").is_none_or(|v| v == "unix2003")
}

pub type Outcome = Option<io::Result<u8>>;
const BLOCK: usize = 128 * 1024;

pub fn regular(path: &str) -> Option<File> {
    regular_info(path).map(|(file, _)| file)
}

// A devfs alias can stat as a regular file but opening it shares the caller's offset.
#[cfg(target_os = "macos")]
pub(crate) fn on_devfs(meta: &fs::Metadata) -> Option<bool> {
    Some(meta.dev() == devfs()?)
}

#[cfg(target_os = "macos")]
pub(crate) fn devfs() -> Option<u64> {
    static DEVICE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    match DEVICE.get() {
        Some(&dev) => Some(dev),
        None => {
            let id = fs::metadata("/dev/fd").ok()?.dev();
            Some(*DEVICE.get_or_init(|| id))
        }
    }
}

pub fn regular_info(path: &str) -> Option<(File, fs::Metadata)> {
    sized(path, 8 << 20)
}

/// For reads that hold one block at a time and pass over the rest.
pub(crate) fn by_blocks(path: &str) -> Option<File> {
    sized(path, 64 << 20).map(|(file, _)| file)
}

// The shell waits for its own reads and keeps what they return, so its files have a limit.
pub(crate) fn sized(path: &str, most: u64) -> Option<(File, fs::Metadata)> {
    if (crate::SESSION || crate::EMBEDDED) && privacy::private(path) {
        return None;
    }
    if path.starts_with(['-', '+']) || path.starts_with("/dev/") {
        return None;
    }
    let mut flags = libc::O_NONBLOCK | libc::O_NOCTTY;
    if crate::EMBEDDED {
        flags |= libc::O_NOFOLLOW;
    }
    if crate::SESSION {
        // The worker only accepts physical paths under its fixed working directory.
        if std::path::Path::new(path).components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            return None;
        }
        #[cfg(target_os = "macos")]
        {
            flags |= libc::O_NOFOLLOW_ANY;
        }
        #[cfg(not(target_os = "macos"))]
        return None;
    }
    let input = if crate::EMBEDDED || crate::SESSION {
        fs::symlink_metadata(path)
    } else {
        fs::metadata(path)
    }
    .ok()?;
    if !input.is_file() {
        return None;
    }
    #[cfg(target_os = "macos")]
    if on_devfs(&input)? {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || (crate::EMBEDDED && meta.len() > most) {
        return None;
    }
    // No need to duplicate and close stdout on every input in a batch.
    let mut output = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat initializes the supplied stat on success and borrows fd 1.
    let output = unsafe {
        if libc::fstat(libc::STDOUT_FILENO, output.as_mut_ptr()) != 0 {
            return None;
        }
        output.assume_init()
    };
    if (meta.dev(), meta.ino()) == (output.st_dev as u64, output.st_ino) {
        return None;
    }
    Some((file, meta))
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
        #[cfg(target_os = "macos")]
        ("shasum", args) => crate::sha256::run(std::path::Path::new(""), args, out),
        ("date", args) => crate::streams::date(args, out),
        ("comm", args) if c => crate::streams::comm(std::path::Path::new(""), args, None, out),
        ("rev", [path]) => {
            let mut file = regular(path)?;
            if (c || records::utf8_locale())
                && let Some(meta) = records::wide(&file)
            {
                let work = |rows: &[u8], out: &mut _| {
                    crate::streams::reverse(rows, c, out).unwrap_or(Ok(0))
                };
                return records::filter(&file, &meta, Some(records::text_check(c)), work, out);
            }
            crate::streams::reverse(&records::read_text(&mut file)?, c, out)
        }
        ("diff", args) if c || (args.len() == 3 && args[0] == "-q" && records::english_utf8()) => {
            crate::diff::run(args, out)
        }
        #[cfg(target_os = "macos")]
        ("ps", args) => crate::ps::run(args, out),
        #[cfg(target_os = "macos")]
        ("ls", args) if !crate::SESSION => crate::ls::run(std::path::Path::new(""), args, c, out),
        ("ls", args)
            if (c || !crate::SESSION && records::utf8_locale())
                && [
                    "CLICOLOR",
                    "CLICOLOR_FORCE",
                    "LSCOLORS",
                    "LS_COLORS",
                    "BLOCKSIZE",
                    "LS_SAMESORT",
                ]
                .iter()
                .all(|k| env::var_os(k).is_none()) =>
        {
            let (flags, path) = match args {
                [] => ("", "."),
                [flag @ ("-t" | "-1" | "-a" | "-A" | "-1a" | "-a1" | "-1A" | "-A1")] => {
                    (*flag, ".")
                }
                [path] => ("", *path),
                [
                    flag @ ("-t" | "-1" | "-a" | "-A" | "-1a" | "-a1" | "-1A" | "-A1"),
                    path,
                ] => (*flag, *path),
                _ => return None,
            };
            let collator = collator(c)?;
            directory(path, Some(flags), collator.as_ref(), out)
        }
        (
            "find",
            [path, "-maxdepth", "1", "-type", "f", "-print"]
            | [path, "-maxdepth", "1", "-type", "f"],
        ) => directory(path, None, None, out),
        #[cfg(target_os = "macos")]
        ("find", [path, rest @ ..]) => {
            let (rest, max_depth) = match rest {
                ["-maxdepth", n, args @ ..] if !n.starts_with('0') => (args, number(n)?),
                _ => (rest, usize::MAX),
            };
            let (rest, terminator) = match rest {
                [args @ .., "-print0"] => (args, 0),
                [args @ .., "-print"] => (args, b'\n'),
                _ => (rest, b'\n'),
            };
            let (pattern, kind) = match rest {
                ["-name", p, "-type", k] | ["-type", k, "-name", p] => (*p, *k),
                ["-name", p] => (*p, ""),
                ["-type", k] if !k.is_empty() => ("*", *k),
                [] => ("*", ""),
                _ => return None,
            };
            let kind = match kind {
                "" if rest.len() <= 2 => None,
                "f" => Some(libc::DT_REG),
                "d" => Some(libc::DT_DIR),
                "l" => Some(libc::DT_LNK),
                _ => return None,
            };
            find_named(path, pattern, kind, max_depth, terminator, out)
        }
        // Classes and invalid text have their own rules in a UTF-8 locale.
        #[cfg(target_os = "macos")]
        ("tr", _)
            if !c
                && args
                    .iter()
                    .all(|s| s.is_ascii() && !s.contains(':') || s.len() == 1)
                && fs::metadata("/dev/fd/0").ok()?.is_file()
                && records::verified_utf8_locale() =>
        {
            use std::os::fd::AsFd;
            translate(args, io::empty(), &mut io::sink())?.ok()?;
            let mut file = File::from(io::stdin().as_fd().try_clone_to_owned().ok()?);
            if file.stream_position().ok()? != 0 {
                return None;
            }
            let result = if let Some(meta) = records::wide(&file) {
                let work = |rows: &[u8], out: &mut _| translate(args, rows, out).unwrap_or(Ok(0));
                records::filter(&file, &meta, Some(records::text_check(false)), work, out)?
            } else {
                use std::os::unix::fs::FileExt;
                let mut data = vec![0; file.metadata().ok()?.len() as usize];
                file.read_exact_at(&mut data, 0).ok()?;
                std::str::from_utf8(&data).ok()?;
                translate(args, &data[..], out)?
            };
            Some(result.and_then(|n| file.seek(SeekFrom::End(0)).map(|_| n)))
        }
        ("tr", _) if c && fs::metadata("/dev/fd/0").ok()?.is_file() => {
            use std::os::fd::AsFd;
            // Refuse unsupported arguments before touching the shared input.
            translate(args, io::empty(), &mut io::sink())?.ok()?;
            let mut file = File::from(io::stdin().as_fd().try_clone_to_owned().ok()?);
            if let Some(meta) = records::wide(&file)
                && file.stream_position().is_ok_and(|at| at == 0)
            {
                let work = |rows: &[u8], out: &mut _| translate(args, rows, out).unwrap_or(Ok(0));
                let result = records::filter(&file, &meta, None, work, out)?;
                // Leave the shared offset where a reader up to the end would.
                return Some(result.and_then(|n| file.seek(SeekFrom::End(0)).map(|_| n)));
            }
            translate(args, io::stdin().lock(), out)
        }
        ("cat", ["-n", path]) => {
            let file = regular(path)?;
            if let Some(meta) = records::wide(&file) {
                return records::numbered(&file, &meta, None, out);
            }
            let mut prefix = records::LineNumber::new(1);
            let mut start = true;
            Some(
                blocks(file, |buf| {
                    for row in records::split(buf) {
                        if start {
                            out.write_all(prefix.next())?;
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
        ("wc", args) if c && !crate::SESSION && !wc_keeps(args) => None,
        ("wc", ["-l", names @ ..]) if names.len() > 1 => {
            line_totals(std::path::Path::new(""), names, out)
        }
        ("wc", [path]) if c && !path.starts_with('-') => {
            word_count(regular(path)?, "-lwc", path, false, out)
        }
        ("wc", ["-w", path]) if c => word_count(regular(path)?, "-w", path, false, out),
        ("wc", [flag @ ("-l" | "-c" | "-lc" | "-cl"), path]) => {
            file_count(by_blocks(path)?, flag, path, out)
        }
        ("wc", ["-l"]) if fs::metadata("/dev/fd/0").ok()?.is_file() => {
            Some(count(io::stdin().lock(), "-l", None, out))
        }
        ("head" | "tail", _) => excerpt(tool == "tail", args, out),
        ("sed", ["-n", scripts @ .., path])
            if scripts.first() == Some(&"-e")
                || scripts.first().is_some_and(|s| s.contains(';')) =>
        {
            ranges(scripts, path, out)
        }
        ("sed", ["-n", range, path])
            if range.as_bytes().first().is_some_and(u8::is_ascii_digit) =>
        {
            let (start, end) = sed_range(range)?;
            let mut f = by_blocks(path)?;
            Some(print_range(&mut f, start, end, out))
        }
        (
            "grep" | "pwd" | "basename" | "dirname" | "readlink" | "realpath" | "stat" | "rg"
            | "nl",
            _,
        ) => records::run(tool, args, out, None, c),
        ("cut", [flag, ..]) if flag.starts_with("-b") => records::run(tool, args, out, None, c),
        _ if c => records::run(tool, args, out, None, c),
        _ => None,
    }
}

// BSD sed executes every matching p for the current line before advancing.
fn ranges(mut scripts: &[&str], path: &str, out: &mut impl Write) -> Outcome {
    let mut events = Vec::new();
    let repeated = scripts.first() == Some(&"-e");
    while !scripts.is_empty() {
        if repeated {
            scripts = scripts.strip_prefix(&["-e"])?;
        } else if scripts.len() != 1 {
            return None;
        }
        let (script, rest) = scripts.split_first()?;
        for part in script.split(';') {
            let (first, last) = sed_range(part)?;
            if events.len() >= 256 {
                return None;
            }
            events.push((first, 1i32));
            events.push((last + 1, -1));
        }
        scripts = rest;
    }
    events.sort_unstable();
    let (mut file, meta) = regular_info(path)?;
    let mut active = 0;
    let mut edits = events.into_iter().peekable();
    let mut line = 1;
    // Consume up to the next change in multiplicity. A partial last row keeps its number.
    let mut span = |rows: &[u8]| {
        while let Some((_, delta)) = edits.next_if(|&(at, _)| at == line) {
            active += delta;
        }
        let &(next, _) = edits.peek()?;
        let mut bytes = 0;
        // Bound lookahead even when the shell supplies a whole file.
        for block in rows.chunks(BLOCK) {
            let first = line;
            bytes += line_range(block, &mut line, first, next - 1).len();
            if line == next {
                break;
            }
        }
        Some((bytes, active))
    };
    // Small and shell-embedded reads already fit in one bounded snapshot.
    if crate::EMBEDDED || meta.len() <= BLOCK as u64 {
        let data = records::read_text(&mut file)?;
        let mut rows = data.as_slice();
        while !rows.is_empty() {
            let Some((n, copies)) = span(rows) else {
                break;
            };
            if let Err(e) = write_copies(&rows[..n], copies, out) {
                return Some(Err(e));
            }
            rows = &rows[n..];
        }
        return Some(Ok(0));
    }
    let mut selected = Vec::new();
    let mut spans = Vec::new();
    // Store each selected byte once, even for overlapping ranges. A split
    // record keeps its line number and repeat count until its LF arrives.
    #[cfg(target_os = "macos")]
    let mut advance_io = file_read_ahead(&file, meta.len());
    let valid = records::checked_blocks((&file).take(meta.len()), true, |rows| {
        #[cfg(target_os = "macos")]
        advance_io(rows.len());
        let mut rows = rows;
        while !rows.is_empty() {
            let Some((n, copies)) = span(rows) else {
                break;
            };
            let row = &rows[..n];
            rows = &rows[n..];
            if copies > 0 {
                if selected.len() + row.len() > records::MAX_TEXT as usize
                    || selected.try_reserve(row.len()).is_err()
                {
                    return Ok(false);
                }
                if spans.last().is_none_or(|&(_, n)| n != copies) {
                    spans.push((selected.len(), copies));
                }
                selected.extend_from_slice(row);
            }
        }
        Ok(true)
    })
    .ok()?;
    if !valid || !crate::diff::unchanged(&file, &meta) {
        return None;
    }
    spans.push((selected.len(), 0));
    for pair in spans.windows(2) {
        let (start, copies) = pair[0];
        let bytes = &selected[start..pair[1].0];
        if let Err(e) = write_copies(bytes, copies, out) {
            return Some(Err(e));
        }
    }
    Some(Ok(0))
}

fn write_copies(bytes: &[u8], copies: i32, out: &mut impl Write) -> io::Result<()> {
    match copies {
        0 => Ok(()),
        1 => out.write_all(bytes),
        _ => records::split(bytes)
            .try_for_each(|row| (0..copies).try_for_each(|_| out.write_all(row))),
    }
}

// A cached read can take just as long as a cold one under contention.
// Use the process's own disk traffic only as a hint. Concurrent I/O may
// affect the counter, so never use it to decide which bytes to read.
#[cfg(target_os = "macos")]
fn disk_bytes_read() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
    // SAFETY: the flavor matches the buffer. Success initializes the v2 fields.
    unsafe {
        let status = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast(),
        );
        (status == 0).then(|| info.assume_init().ri_diskio_bytesread)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn file_read_ahead(file: &File, size: u64) -> impl FnMut(usize) + '_ {
    disk_read_ahead(file, size, false)
}

#[cfg(target_os = "macos")]
fn disk_read_ahead(file: &File, size: u64, backward: bool) -> impl FnMut(usize) + '_ {
    use std::os::fd::AsRawFd;
    range_read_ahead(size, backward, disk_bytes_read, move |hint| {
        // SAFETY: file and hint outlive fcntl. No hint replaces a read.
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_RDADVISE, &raw const hint) >= 0 }
    })
}

#[cfg(target_os = "macos")]
fn range_read_ahead(
    size: u64,
    backward: bool,
    mut disk: impl FnMut() -> Option<u64>,
    mut advise: impl FnMut(libc::radvisory) -> bool,
) -> impl FnMut(usize) {
    let before = if size >= 1 << 20 { disk() } else { None };
    let window = if backward { 1 << 20 } else { 16 << 20 };
    let (mut offset, mut end) = (0, 0);
    move |read| {
        let Some(start) = before else { return };
        offset += read as u64;
        if end == size || offset >= size || offset + window / 2 < end {
            return;
        }
        if end == 0 && disk().is_none_or(|now| now <= start) {
            end = size;
            return;
        }
        // A tail can stop after any block. Don't prefetch more than we've consumed.
        let from = end.max(offset);
        let ahead = if backward { window.min(offset) } else { window };
        let next = size.min(offset + ahead);
        let ok = advise(libc::radvisory {
            ra_offset: (if backward { size - next } else { from }) as libc::off_t,
            ra_count: (next - from) as i32,
        });
        end = if ok { next } else { size };
    }
}

pub(crate) fn sed_range(s: &str) -> Option<(usize, usize)> {
    let range = s.strip_suffix('p')?;
    let (start, end) = range.split_once(',').unwrap_or((range, range));
    let (start, end) = (number(start)?, number(end)?);
    (start <= end).then_some((start, end))
}

pub(crate) fn translate(args: &[&str], input: impl Read, out: &mut impl Write) -> Outcome {
    match args {
        ["-d", "\\r\\n" | "\\n\\r"] => Some(
            blocks(input, |buf| {
                let mut from = 0;
                for at in memchr::memchr2_iter(b'\r', b'\n', buf) {
                    out.write_all(&buf[from..at])?;
                    from = at + 1;
                }
                out.write_all(&buf[from..])
            })
            .map(|_| 0),
        ),
        ["a-z", "A-Z"]
        | ["A-Z", "a-z"]
        | ["[:lower:]", "[:upper:]"]
        | ["[:upper:]", "[:lower:]"] => Some(
            blocks(input, |buf| {
                if matches!(args[0], "a-z" | "[:lower:]") {
                    buf.make_ascii_uppercase();
                } else {
                    buf.make_ascii_lowercase();
                }
                out.write_all(buf)
            })
            .map(|_| 0),
        ),
        ["-d", set] => {
            let byte = translation_byte(set)?;
            Some(
                blocks(input, |buf| {
                    let mut start = 0;
                    for hit in memchr_iter(byte, buf) {
                        out.write_all(&buf[start..hit])?;
                        start = hit + 1;
                    }
                    out.write_all(&buf[start..])
                })
                .map(|_| 0),
            )
        }
        [from, to] => {
            let (a, b) = (translation_byte(from)?, translation_byte(to)?);
            Some(
                blocks(input, |buf| {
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
        _ => None,
    }
}

fn translation_byte(s: &str) -> Option<u8> {
    Some(match s {
        "\\r" => b'\r',
        "\\n" => b'\n',
        "\\t" => b'\t',
        "\\000" => 0,
        s if literal(s) => s.as_bytes()[0],
        _ => return None,
    })
}

fn literal(s: &str) -> bool {
    s.len() == 1 && !matches!(s, "-" | "[" | "\\")
}

pub fn blocks(
    input: impl Read,
    mut consume: impl FnMut(&mut [u8]) -> io::Result<()>,
) -> io::Result<()> {
    scan_blocks(input, |buf| consume(buf).map(|_| true)).map(|_| ())
}

// A validator may stop before EOF to delegate the untouched output to the host.
pub fn scan_blocks(
    input: impl Read,
    consume: impl FnMut(&mut [u8]) -> io::Result<bool>,
) -> io::Result<bool> {
    scan_buffer(input, &mut [0; BLOCK], consume)
}

fn scan_buffer(
    mut input: impl Read,
    buf: &mut [u8],
    mut consume: impl FnMut(&mut [u8]) -> io::Result<bool>,
) -> io::Result<bool> {
    loop {
        match input.read(buf) {
            Ok(0) => return Ok(true),
            Ok(n) => {
                if !consume(&mut buf[..n])? {
                    return Ok(false);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

// The carry crosses both vectors and reads. Besides space, default awk fields
// split on tab and LF, while C-locale wc also splits on VT, FF and CR.
pub(crate) fn word_counts<const AWK: bool>(buf: &[u8], prev_space: &mut bool) -> (u64, u64) {
    let controls = if AWK { 2 } else { 5 };
    let (mut words, mut lines) = (0u64, 0u64);
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    let (blocks, buf) = buf.as_chunks::<16>();
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        // SAFETY: NEON is baseline on Apple Silicon. Each load spans exactly one block.
        unsafe {
            let mut last = vdupq_n_u8(if *prev_space { 255 } else { 0 });
            // Each lane increments at most once per vector, so it cannot overflow.
            for group in blocks.chunks(255) {
                let mut starts = vdupq_n_u8(0);
                let mut breaks = vdupq_n_u8(0);
                for block in group {
                    let bytes = vld1q_u8(block.as_ptr());
                    let spaces = vorrq_u8(
                        vceqq_u8(bytes, vdupq_n_u8(b' ')),
                        vcltq_u8(vsubq_u8(bytes, vdupq_n_u8(9)), vdupq_n_u8(controls)),
                    );
                    let prev = vextq_u8::<15>(last, spaces);
                    starts = vsubq_u8(starts, vbicq_u8(prev, spaces));
                    breaks = vsubq_u8(breaks, vceqq_u8(bytes, vdupq_n_u8(b'\n')));
                    last = spaces;
                }
                words += u64::from(vaddlvq_u8(starts));
                lines += u64::from(vaddlvq_u8(breaks));
            }
            *prev_space = vgetq_lane_u8::<15>(last) != 0;
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64. The 16-byte loads allow unaligned input.
        unsafe {
            for block in blocks {
                let bytes = _mm_loadu_si128(block.as_ptr().cast());
                let spaces = _mm_or_si128(
                    _mm_cmpeq_epi8(bytes, _mm_set1_epi8(32)),
                    _mm_and_si128(
                        _mm_cmpgt_epi8(bytes, _mm_set1_epi8(8)),
                        _mm_cmpgt_epi8(_mm_set1_epi8(9 + controls as i8), bytes),
                    ),
                );
                let mask = _mm_movemask_epi8(spaces) as u16;
                let starts = ((mask << 1) | u16::from(*prev_space)) & !mask;
                words += u64::from(starts.count_ones());
                let lf = _mm_cmpeq_epi8(bytes, _mm_set1_epi8(10));
                lines += u64::from(_mm_movemask_epi8(lf).count_ones());
                *prev_space = mask & 0x8000 != 0;
            }
        }
    }
    for &byte in buf {
        let space = byte == b' ' || byte.wrapping_sub(b'\t') < controls;
        words += u64::from(*prev_space && !space);
        lines += u64::from(byte == b'\n');
        *prev_space = space;
    }
    (words, lines)
}

/// In the C locale macOS wc prints one byte for a character such as `é` in a name.
pub(crate) fn wc_keeps(names: &[&str]) -> bool {
    names.iter().all(|name| name.is_ascii())
}

pub(crate) fn line_totals(cwd: &std::path::Path, names: &[&str], out: &mut impl Write) -> Outcome {
    let mut lines = Vec::with_capacity(names.len());
    let mut total = 0u64;
    for &name in names {
        if name.starts_with(['-', '+']) || name.is_empty() {
            return None;
        }
        let f = regular(cwd.join(name).to_str()?)?;
        let mut n = 0u64;
        blocks(f, |buf| {
            n += memchr_iter(b'\n', buf).count() as u64;
            Ok(())
        })
        .ok()?;
        total += n;
        lines.push(n);
    }
    Some((|| {
        for (n, name) in lines.into_iter().zip(names) {
            writeln!(out, " {n:7} {name}")?;
        }
        writeln!(out, " {total:7} total")?;
        Ok(0)
    })())
}

pub(crate) fn file_count(file: File, flag: &str, path: &str, out: &mut impl Write) -> Outcome {
    if flag == "-c" {
        let bytes = file.metadata().ok()?.len();
        return Some(writeln!(out, " {bytes:7} {path}").map(|_| 0));
    }
    Some(count(file, flag, Some(path), out))
}

// In its UTF-8 locales BSD wc also splits words at every byte 0xA0.
pub(crate) fn word_count(
    mut file: File,
    flag: &str,
    path: &str,
    utf8: bool,
    out: &mut impl Write,
) -> Outcome {
    let check = |rows: &[u8]| memchr::memchr(0xa0, rows).is_none();
    let Some(meta) = records::wide(&file) else {
        if utf8 {
            let mut data = Vec::new();
            file.read_to_end(&mut data).ok()?;
            if !check(&data) {
                return None;
            }
            return Some(count(&data[..], flag, Some(path), out));
        }
        return Some(count(file, flag, Some(path), out));
    };
    let work = |rows: &[u8], _, _: &mut Vec<u8>| {
        // Every region starts a line, so no word runs into it.
        let (words, lines) = word_counts::<false>(rows, &mut true);
        [words, lines]
    };
    let totals = crate::regions::run(
        &file,
        &meta,
        utf8.then_some(&check),
        false,
        work,
        &mut io::sink(),
    )?;
    Some(totals.and_then(|[words, lines]| {
        if flag == "-w" {
            writeln!(out, " {words:7} {path}")?;
        } else {
            writeln!(out, " {lines:7} {words:7} {:7} {path}", meta.len())?;
        }
        Ok(0)
    }))
}

pub(crate) fn count(
    input: impl Read,
    flag: &str,
    path: Option<&str>,
    out: &mut impl Write,
) -> io::Result<u8> {
    let mut n = 0u64;
    let mut bytes = 0u64;
    let mut words = 0u64;
    let count_words = flag.contains('w');
    let mut prev_space = true;
    blocks(input, |buf| {
        bytes += buf.len() as u64;
        if count_words {
            let (w, l) = word_counts::<false>(buf, &mut prev_space);
            words += w;
            n += l;
        } else {
            n += vector::newlines(buf);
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

fn print_range(input: impl Read, start: usize, end: usize, out: &mut impl Write) -> io::Result<u8> {
    // BSD sed reads through EOF even after the last match. Keep the same buffer
    // for both phases and preserve the drain's interrupted-read handling.
    let mut input = input;
    let mut buf = [0; BLOCK];
    let mut line = 1;
    loop {
        match input.read(&mut buf) {
            Ok(0) => return Ok(0),
            Ok(n) if line <= end => out.write_all(line_range(&buf[..n], &mut line, start, end))?,
            Ok(_) => (),
            Err(e) if line > end && e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn shared_cold_ranges_request_one_bounded_read_ahead() {
    // Replay the two counter samples without depending on a real cache miss.
    let run = |mib: u64, samples: &[Option<u64>], supported, backward| {
        let size = mib << 20;
        let mut calls = Vec::new();
        let mut samples = samples.iter().copied();
        let mut advance = range_read_ahead(
            size,
            backward,
            || samples.next().unwrap(),
            |hint| {
                calls.push((hint.ra_offset, hint.ra_count));
                supported
            },
        );
        for _ in 0..size / BLOCK as u64 {
            advance(BLOCK);
        }
        drop(advance);
        calls
    };
    let first = BLOCK as i64;
    let cold = [Some(8192), Some(8192 + BLOCK as u64)];
    let scan = |size, samples, supported| run(size, samples, supported, false);
    let back = run(4, &cold, true, true);
    assert_eq!(back[0], ((4 << 20) - 2 * first, BLOCK as i32));
    assert_eq!(back.last().unwrap().0, 0);
    for pair in back.windows(2) {
        assert_eq!(pair[0].0, pair[1].0 + i64::from(pair[1].1));
        assert!(pair[1].1 > 0 && pair[1].1 <= 1 << 20);
    }
    assert!(run(4, &[Some(0), Some(0)], true, true).is_empty());
    assert_eq!(scan(4, &cold, true), [(first, (4 << 20) - BLOCK as i32)]);
    // Thirty readers of a warm log can delay the first block without any disk I/O.
    assert!(scan(48, &[Some(8192), Some(8192)], true).is_empty());
    assert!(scan(48, &[None], true).is_empty());
    assert!(scan(48, &[Some(8192), None], true).is_empty());
    assert_eq!(scan(48, &cold, false), [(first, 16 << 20)]);
    assert_eq!(
        scan(48, &cold, true),
        [
            (first, 16 << 20),
            (first + (16 << 20), 8 << 20),
            (first + (24 << 20), 8 << 20),
            (first + (32 << 20), 8 << 20),
            (first + (40 << 20), (8 << 20) - BLOCK as i32),
        ]
    );
}

#[cfg(test)]
#[derive(Default)]
struct ReadProbe {
    data: io::Cursor<Vec<u8>>,
    reads: usize,
    bytes: usize,
    fail: bool,
}

#[cfg(test)]
impl Read for ReadProbe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        let n = self.data.read(buf)?;
        self.bytes += n;
        if n == 0 && self.fail {
            return Err(io::Error::other("late read error"));
        }
        Ok(n)
    }
}

#[cfg(test)]
impl Seek for ReadProbe {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.data.seek(pos)
    }
}

#[cfg(test)]
#[test]
fn sed_range_reads_one_block_then_checks_eof() {
    for fail in [false, true] {
        let mut input = ReadProbe {
            data: io::Cursor::new(b"line\n".repeat(16_000)),
            fail,
            ..ReadProbe::default()
        };
        let mut out = Vec::new();
        assert_eq!(print_range(&mut input, 10, 40, &mut out).is_err(), fail);
        assert_eq!(out, b"line\n".repeat(31));
        assert_eq!(input.reads, 2);
    }
}

pub(crate) fn excerpt_lines(tail: bool, flags: &[&str]) -> Option<usize> {
    match flags {
        [] => Some(10),
        // BSD tail interprets a leading zero as octal.
        ["-n", n] if !tail || !n.starts_with('0') => number(n),
        [short] if !short.starts_with("-0") => number(short.strip_prefix('-')?),
        _ => None,
    }
}

pub(crate) fn preview(
    tail: bool,
    args: &[&str],
    width: usize,
    c: bool,
    out: &mut impl Write,
) -> Outcome {
    if tail
        && c
        && width <= SHORT_PREFIX
        && let Some((&path, flags)) = args.split_last()
        && let Some(lines @ 1..=128) = excerpt_lines(true, flags)
    {
        use std::os::unix::fs::FileExt;
        let (file, meta) = regular_info(path)?;
        #[cfg(target_os = "macos")]
        let mut advice = None;
        #[cfg(target_os = "macos")]
        let mut pending = 0;
        let read = |buf: &mut [u8], pos, wide| {
            #[cfg(target_os = "macos")]
            if buf.len() == BLOCK {
                let advance =
                    advice.get_or_insert_with(|| disk_read_ahead(&file, pos + BLOCK as u64, true));
                if wide {
                    advance(pending);
                    pending = 0;
                }
                pending += BLOCK;
            }
            file.read_exact_at(buf, pos)
        };
        let result = tail_columns(meta.len(), read, lines, width, out);
        return crate::diff::unchanged(&file, &meta).then_some(result);
    }
    let mut cut = Prefix {
        out,
        width,
        left: width,
        c,
    };
    let status = excerpt(tail, args, &mut cut)?;
    // BSD cut adds a newline at EOF only after reaching the last column.
    Some(status.and_then(|code| {
        if cut.left == 0 {
            cut.out.write_all(b"\n")?;
        }
        Ok(code)
    }))
}

struct Prefix<'a, W> {
    out: &'a mut W,
    width: usize,
    left: usize,
    c: bool,
}

impl<W: Write> Write for Prefix<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let ascii = self.c || bytes.is_ascii();
        if !self.c && memchr::memchr(0, bytes).is_some() {
            return Err(io::Error::other("delegate binary input"));
        }
        for row in records::split(bytes) {
            let line = records::body(row);
            let (take, columns) = if ascii {
                let n = self.left.min(line.len());
                (n, n)
            } else {
                // A multibyte character crossing a block boundary needs the regular reader.
                let text = std::str::from_utf8(line).map_err(io::Error::other)?;
                let end = records::character_prefix(text, self.left);
                (end, text[..end].chars().count())
            };
            self.out.write_all(&line[..take])?;
            self.left -= columns;
            if row.len() != line.len() {
                self.out.write_all(b"\n")?;
                self.left = self.width;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn excerpt(tail: bool, args: &[&str], out: &mut impl Write) -> Outcome {
    let (&path, flags) = args.split_last()?;
    if let ["-c", n] = flags {
        if tail && n.starts_with('0') {
            return None;
        }
        let bytes = number(n)? as u64;
        let mut f = by_blocks(path)?;
        let copied = if tail {
            f.seek(SeekFrom::End(0))
                .and_then(|len| f.seek(SeekFrom::Start(len.saturating_sub(bytes))))
                .and_then(|_| io::copy(&mut f, out))
        } else {
            io::copy(&mut f.take(bytes), out)
        };
        return Some(copied.map(|_| 0));
    }
    let end = excerpt_lines(tail, flags)?;
    let f = &mut by_blocks(path)?;
    // For short excerpts, avoid reading 128 KiB just to return a few lines.
    Some(if end <= 128 {
        window(f, tail, 1, end, out, &mut [0; 8192])
    } else {
        window(f, tail, 1, end, out, &mut [0; BLOCK])
    })
}

// Skip whole blocks in bulk. If both ends are known, walk from the closer one.
fn tail_offset(block: &[u8], left: &mut usize) -> Option<usize> {
    let mut breaks = memchr_iter(b'\n', block);
    if *left > 128 {
        let count = breaks.clone().count();
        if count < *left {
            *left -= count;
            return None;
        }
        if count - *left < *left {
            return breaks.nth(count - *left).map(|i| i + 1);
        }
    }
    for i in breaks.rev() {
        *left -= 1;
        if *left == 0 {
            return Some(i + 1);
        }
    }
    None
}

// Start at EOF. Ordinary tail reuses the final buffer when streaming the rest.
fn backward_blocks(
    len: u64,
    align: bool,
    mut read: impl FnMut(&mut [u8], u64) -> io::Result<()>,
    buf: &mut [u8],
    mut visit: impl FnMut(&[u8], bool, bool) -> io::Result<bool>,
) -> io::Result<Option<Vec<u8>>> {
    let mut pos = len;
    let mut wide = None;
    while pos > 0 {
        // Grow only when the suffix spans more than one block.
        let width = wide.as_ref().map_or(buf.len(), Vec::len);
        if pos < len && width < BLOCK && pos > width as u64 {
            // Grow the second preview read to a page boundary. Rounding down
            // can miss the newline just before a page-sized suffix.
            let extra = if align { pos as usize % 16384 } else { 0 };
            wide = Some(vec![0; (width * 4 + extra).min(BLOCK).min(pos as usize)]);
        }
        let buf = wide.as_deref_mut().unwrap_or(buf);
        let n = pos.min(buf.len() as u64) as usize;
        pos -= n as u64;
        read(&mut buf[..n], pos)?;
        if visit(&buf[..n], pos == 0, pos + n as u64 == len)? {
            break;
        }
    }
    Ok(wide)
}

pub(crate) fn window(
    f: &mut (impl Read + Seek),
    tail: bool,
    start: usize,
    mut end: usize,
    out: &mut impl Write,
    buf: &mut [u8],
) -> io::Result<u8> {
    if tail {
        let len = f.seek(SeekFrom::End(0))?;
        let read = |buf: &mut [u8], pos| {
            f.seek(SeekFrom::Start(pos))?;
            f.read_exact(buf)
        };
        let mut wide = backward_blocks(len, false, read, buf, |block, first, last| {
            if last && block.ends_with(b"\n") {
                end += 1;
            }
            let at = tail_offset(block, &mut end);
            if at.is_some() || first {
                out.write_all(&block[at.unwrap_or(0)..])?;
                return Ok(true);
            }
            Ok(false)
        })?;
        scan_buffer(f, wide.as_deref_mut().unwrap_or(buf), |chunk| {
            out.write_all(chunk).map(|()| true)
        })?;
    } else {
        let mut line = 1;
        loop {
            let n = f.read(buf)?;
            if n == 0 {
                break;
            }
            out.write_all(line_range(&buf[..n], &mut line, start, end))?;
            if line > end {
                break;
            }
        }
    }
    Ok(0)
}

const SHORT_PREFIX: usize = 1024;

fn tail_columns(
    len: u64,
    mut read: impl FnMut(&mut [u8], u64, bool) -> io::Result<()>,
    mut lines: usize,
    width: usize,
    out: &mut impl Write,
) -> io::Result<u8> {
    // Fill from the right. Each noninitial block is wider than the largest prefix,
    // so a line starting near a boundary needs bytes from only the next block.
    let mut answer = vec![0; lines * (width + 1)];
    let mut cursor = answer.len();
    let mut carry = [0; SHORT_PREFIX];
    let mut kept = 0;
    let mut terminated = false;
    let gap = std::cell::Cell::new(0);
    let fetch = |buf: &mut [u8], pos| read(buf, pos, gap.get() == 2);
    backward_blocks(len, true, fetch, &mut [0; 8192], |block, first, last| {
        let mut end = block.len();
        let starts = memchr_iter(b'\n', block).rev().map(|i| i + 1);
        for start in starts.chain(first.then_some(0)) {
            if !last || start != block.len() {
                let here = (end - start).min(width);
                let next = kept.min(width - here);
                if terminated || here + next == width {
                    cursor -= 1;
                    answer[cursor] = b'\n';
                }
                cursor -= next;
                answer[cursor..cursor + next].copy_from_slice(&carry[..next]);
                cursor -= here;
                answer[cursor..cursor + here].copy_from_slice(&block[start..start + here]);
                lines -= 1;
                if lines == 0 {
                    return Ok(true);
                }
            }
            terminated = true;
            kept = 0;
            end = start.saturating_sub(1);
        }
        // Two full blocks without a line break justify wider reads on a cold file.
        if gap.get() < 2 && block.len() == BLOCK {
            gap.set(if end == block.len() { gap.get() + 1 } else { 0 });
        }
        kept = end.min(width);
        carry[..kept].copy_from_slice(&block[..kept]);
        Ok(false)
    })?;
    out.write_all(&answer[cursor..])?;
    Ok(0)
}

#[cfg(test)]
#[test]
fn preview_reads_a_multi_block_tail_once() {
    for last in [b"".as_slice(), b"\n"] {
        let mut log = vec![b'x'; 4 * BLOCK];
        // The second prefix straddles the first read boundary.
        let split = log.len() - 8192 - 2 + last.len();
        log[split..split + 5].copy_from_slice(b"\nabcd");
        log.extend_from_slice(last);
        let mut input = ReadProbe {
            data: io::Cursor::new(log),
            ..ReadProbe::default()
        };
        let mut out = Vec::new();
        let len = input.data.get_ref().len() as u64;
        let read = |buf: &mut [u8], pos, wide| {
            assert_eq!(wide, input.bytes >= 49152 + 2 * BLOCK);
            if buf.len() == BLOCK {
                assert_eq!(pos % 16384, 0);
            }
            input.seek(SeekFrom::Start(pos))?;
            input.read_exact(buf)
        };
        tail_columns(len, read, 2, 3, &mut out).unwrap();
        assert_eq!(out, b"xxx\nabc\n");
        assert_eq!(input.bytes, input.data.get_ref().len());
    }
}

#[cfg(test)]
#[test]
fn five_32k_lines_need_no_extra_block_to_find_the_previous_newline() {
    let mut row = vec![b'x'; 32768];
    *row.last_mut().unwrap() = b'\n';
    let mut input = ReadProbe {
        data: io::Cursor::new(row.repeat(16)),
        ..ReadProbe::default()
    };
    let len = input.data.get_ref().len() as u64;
    let mut out = Vec::new();
    window(&mut input, true, 1, 5, &mut out, &mut [0; 8192]).unwrap();
    assert_eq!(out, row.repeat(5));
    assert!(input.bytes <= 208 * 1024, "{} bytes", input.bytes);
    input.bytes = 0;
    let read = |buf: &mut [u8], pos, _| {
        input.seek(SeekFrom::Start(pos))?;
        input.read_exact(buf)
    };
    out.clear();
    tail_columns(len, read, 5, 3, &mut out).unwrap();
    assert_eq!(out, b"xxx\n".repeat(5));
    assert!(input.bytes <= 176 * 1024, "{} bytes", input.bytes);
}

#[cfg(test)]
#[test]
fn frequent_breaks_keep_tail_reads_local() {
    let mut line = vec![b'x'; BLOCK];
    line[BLOCK - 1] = b'\n';
    let log = line.repeat(6);
    let read = |buf: &mut [u8], pos: u64, wide: bool| {
        assert!(!wide);
        let start = pos as usize;
        buf.copy_from_slice(&log[start..start + buf.len()]);
        Ok(())
    };
    let mut out = Vec::new();
    tail_columns(log.len() as u64, read, 5, 3, &mut out).unwrap();
    assert_eq!(out, b"xxx\n".repeat(5));
}

#[cfg(test)]
#[test]
fn tail_reuses_the_first_block_and_bounds_reads_for_long_records() {
    for size in [4 * BLOCK + 1, 4096] {
        let mut input = ReadProbe {
            data: io::Cursor::new(vec![b'x'; size]),
            ..ReadProbe::default()
        };
        let mut out = Vec::new();
        window(&mut input, true, 1, 5, &mut out, &mut [0; 8192]).unwrap();
        assert_eq!(&out, input.data.get_ref());
        if size <= 8192 {
            assert_eq!(input.bytes, size);
        } else {
            assert!(input.reads <= 12, "{} reads", input.reads);
        }
    }
}

#[cfg(test)]
#[test]
fn dense_tail_counts_from_either_end_and_reports_a_late_error() {
    let mut input = ReadProbe {
        data: io::Cursor::new(b"a\nbb\n".repeat(256)),
        ..ReadProbe::default()
    };
    for n in [128, 129, 255, 256, 511, 512, 513] {
        let mut out = Vec::new();
        window(&mut input, true, 1, n, &mut out, &mut [0; 2048]).unwrap();
        let data = input.data.get_ref();
        let len = data
            .split_inclusive(|&b| b == b'\n')
            .rev()
            .take(n)
            .map(<[u8]>::len)
            .sum::<usize>();
        assert_eq!(out, &data[data.len() - len..], "{n}");
    }
    input.fail = true;
    assert!(window(&mut input, true, 1, 512, &mut io::sink(), &mut [0; 512]).is_err());
}

/// What `tail` leaves of the text before a pipe.
#[allow(dead_code)] // A worker has no pipe.
pub(crate) fn tail_of<'a>(args: &[&str], text: &'a [u8]) -> Option<&'a [u8]> {
    let (unit, count) = match args {
        [] => ("-n", "10"),
        [unit @ ("-n" | "-c"), count] => (*unit, *count),
        [word] if word.starts_with("-n") || word.starts_with("-c") => word.split_at(2),
        [word] if word.starts_with('+') => ("-n", *word),
        [word] if !word.starts_with("-+") => ("-n", word.strip_prefix('-')?),
        _ => return None,
    };
    let (from_start, count) = match count.strip_prefix('+') {
        Some(count) => (true, count),
        None => (false, count),
    };
    // A leading zero means octal.
    let n = number(count).filter(|_| !count.starts_with('0'))?;
    let start = match (unit, from_start) {
        ("-c", true) => n - 1,
        ("-c", false) => text.len().saturating_sub(n),
        (_, true) if n == 1 => 0,
        (_, true) => memchr_iter(b'\n', text)
            .nth(n - 2)
            .map_or(text.len(), |i| i + 1),
        (_, false) => memchr::memrchr_iter(b'\n', text.strip_suffix(b"\n").unwrap_or(text))
            .nth(n - 1)
            .map_or(0, |i| i + 1),
    };
    Some(&text[start.min(text.len())..])
}

// Only blocks straddling a range boundary need individual offsets.
pub(crate) fn line_range<'a>(
    buf: &'a [u8],
    line: &mut usize,
    start: usize,
    end: usize,
) -> &'a [u8] {
    if *line > end {
        return &[];
    }
    if end - *line >= 128 {
        let after = *line + vector::newlines(buf) as usize;
        if after < start || (*line >= start && after <= end) {
            *line = after;
            return if after < start { &[] } else { buf };
        }
    }
    let mut from = if *line >= start { 0 } else { buf.len() };
    for i in memchr_iter(b'\n', buf) {
        *line += 1;
        if *line == start {
            from = i + 1;
        }
        if *line > end {
            return &buf[from..=i];
        }
    }
    &buf[from..]
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn trailing_slash_find_stays_native() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree.rs");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("child.rs"), "").unwrap();
    let root = format!("{}/", tree.display());
    let mut out = Vec::new();
    assert_eq!(
        find_named(&root, "*.rs", None, usize::MAX, b'\n', &mut out)
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(out, format!("{root}\n{root}child.rs\n").as_bytes());
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(tree, &link).unwrap();
    assert!(find_named(&format!("{}/", link.display()), "*", None, 2, 0, &mut out).is_none());
}

#[cfg(target_os = "macos")]
fn find_named(
    path: &str,
    pattern: &str,
    kind: Option<u8>,
    max_depth: usize,
    terminator: u8,
    out: &mut impl Write,
) -> Outcome {
    let key = pattern
        .strip_prefix('*')
        .or_else(|| pattern.strip_suffix('*'))
        .unwrap_or(pattern);
    // BSD find prints the root as supplied, then uses one separator for children.
    // Open the stripped path so O_NOFOLLOW still checks the last component.
    let root_path = path.strip_suffix('/').unwrap_or(path);
    if path.starts_with(['-', '!', '('])
        || root_path.is_empty()
        || root_path.ends_with('/')
        || pattern.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-+".contains(&b))
    {
        return None;
    }
    let mut walk = Walk {
        pattern: pattern.as_bytes(),
        kind,
        max_depth,
        terminator,
        path: path.as_bytes().to_vec(),
        output: Vec::new(),
    };
    if kind.is_none_or(|k| k == libc::DT_DIR)
        && walk.matches(root_path.rsplit('/').next()?.as_bytes())
    {
        walk.emit()?;
    }
    walk.path.truncate(root_path.len());
    let root = std::ffi::CString::new(root_path).ok()?;
    walk.directory(libc::AT_FDCWD, &root, 0)?;
    Some(out.write_all(&walk.output).map(|_| 0))
}

#[cfg(target_os = "macos")]
struct Walk<'a> {
    pattern: &'a [u8],
    kind: Option<u8>,
    max_depth: usize,
    terminator: u8,
    path: Vec<u8>,
    output: Vec<u8>,
}

#[cfg(target_os = "macos")]
impl Walk<'_> {
    fn matches(&self, name: &[u8]) -> bool {
        match self.pattern {
            [b'*', suffix @ ..] => name.ends_with(suffix),
            [prefix @ .., b'*'] => name.starts_with(prefix),
            exact => name == exact,
        }
    }

    fn emit(&mut self) -> Option<()> {
        if self.output.len() + self.path.len() + 1 > 32 << 20 {
            return None;
        }
        self.output.extend_from_slice(&self.path);
        self.output.push(self.terminator);
        Some(())
    }

    // Walk in physical readdir order. Keep the parent open and never change cwd
    // or follow a directory replaced by a symlink. All failures discard output.
    fn directory(&mut self, parent: i32, name: &std::ffi::CStr, depth: usize) -> Option<()> {
        if depth > 64 {
            return None;
        }
        let flags = libc::O_RDONLY
            | libc::O_DIRECTORY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | libc::O_NOCTTY;
        // SAFETY: name is terminated and the caller keeps parent open. fdopendir
        // takes ownership on success. The stream closes even if visiting fails.
        unsafe {
            let fd = libc::openat(parent, name.as_ptr(), flags);
            if fd < 0 {
                return None;
            }
            let stream = libc::fdopendir(fd);
            if stream.is_null() {
                libc::close(fd);
                return None;
            }
            let result = self.entries(stream, fd, depth);
            if libc::closedir(stream) != 0 {
                return None;
            }
            result
        }
    }

    // Caller must keep stream open and exclusively owned, with fd its backing descriptor.
    unsafe fn entries(&mut self, stream: *mut libc::DIR, fd: i32, depth: usize) -> Option<()> {
        // A readable directory can still deny searching its children.
        // SAFETY: directory() owns the stream and descriptor throughout this
        // call. Each d_name is terminated and valid until the next readdir on
        // this stream. Descending into children uses separate streams.
        unsafe {
            if libc::faccessat(fd, c".".as_ptr(), libc::X_OK, libc::AT_EACCESS) != 0 {
                return None;
            }
            let errno = libc::__error();
            let base = self.path.len();
            loop {
                *errno = 0;
                let entry = libc::readdir(stream);
                if entry.is_null() {
                    return (*errno == 0).then_some(());
                }
                let raw = (&raw const (*entry).d_name).cast::<u8>();
                let bytes = std::slice::from_raw_parts(raw, (*entry).d_namlen as usize + 1);
                let name = std::ffi::CStr::from_bytes_with_nul_unchecked(bytes);
                let kind = (*entry).d_type;
                if matches!(name.to_bytes(), b"." | b"..") {
                    continue;
                }
                if kind == libc::DT_UNKNOWN {
                    return None;
                }
                let selected = self.kind.is_none_or(|k| k == kind) && self.matches(name.to_bytes());
                if !selected && kind != libc::DT_DIR {
                    continue;
                }
                self.path.push(b'/');
                self.path.extend_from_slice(name.to_bytes());
                if selected {
                    self.emit()?;
                }
                if kind == libc::DT_DIR && depth + 1 < self.max_depth {
                    self.directory(fd, name, depth + 1)?;
                }
                self.path.truncate(base);
            }
        }
    }
}

/// The order of names: None for that of their bytes. A host shell has checked its locale.
pub(crate) fn collator(c: bool) -> Option<Option<Collator>> {
    if c {
        return Some(None);
    }
    let own = if crate::EMBEDDED {
        Collator::english()
    } else {
        Collator::new()
    };
    own.map(Some)
}

fn directory(
    path: &str,
    flags: Option<&str>,
    collator: Option<&Collator>,
    out: &mut impl Write,
) -> Outcome {
    let ls = flags.is_some();
    let timed = flags == Some("-t");
    if crate::SESSION && privacy::private(path) {
        return None;
    }
    let mut times = Vec::<(i64, i64)>::new();
    if crate::SESSION
        && std::path::Path::new(path).components().any(|part| {
            !matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return None;
    }
    #[cfg(not(target_os = "macos"))]
    if timed || crate::SESSION {
        return None;
    }
    // BSD ls enables -A by default for the superuser.
    let hidden = flags.is_none_or(|f| f.contains(['a', 'A']) || unsafe { libc::geteuid() == 0 });
    if path.starts_with(['-', '!', '('])
        || path.ends_with('/')
        || (!crate::SESSION && !fs::symlink_metadata(path).ok()?.is_dir())
    {
        return None;
    }
    // Darwin's readdir already buffers multiple entries. Copy just the selected
    // names into one buffer, keeping offsets valid across reallocations.
    let mut names = Vec::with_capacity(512);
    let mut bytes = Vec::with_capacity(8192);
    if flags.is_some_and(|f| f.contains('a')) {
        bytes.extend_from_slice(b".\n..\n");
        names.extend([0..1, 2..4]);
    }
    #[cfg(not(target_os = "macos"))]
    for entry in fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if (!hidden && name.as_bytes().starts_with(b"."))
            || (!ls && !entry.file_type().ok()?.is_file())
        {
            continue;
        }
        if names.len() == 65536 {
            return None;
        }
        let start = bytes.len();
        bytes.extend_from_slice(name.as_bytes());
        names.push(start..bytes.len());
        bytes.push(b'\n');
    }
    // SAFETY: opendir receives a terminated path. This function exclusively
    // owns the stream until closedir below. Each entry is used only until
    // the next readdir, and d_namlen excludes the terminating NUL.
    #[cfg(target_os = "macos")]
    unsafe {
        let stream = if crate::SESSION {
            use std::os::fd::AsRawFd;
            let dir = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
                .open(path)
                .ok()?;
            // fdopendir takes ownership only on success.
            let ptr = libc::fdopendir(dir.as_raw_fd());
            if !ptr.is_null() {
                std::mem::forget(dir);
            }
            ptr
        } else {
            let dir = std::ffi::CString::new(path).ok()?;
            libc::opendir(dir.as_ptr())
        };
        if stream.is_null() {
            return None;
        }
        let errno = libc::__error();
        let valid = loop {
            *errno = 0;
            let entry = libc::readdir(stream);
            if entry.is_null() {
                break *errno == 0;
            }
            let raw_name = (&raw const (*entry).d_name).cast::<u8>();
            let name = std::slice::from_raw_parts(raw_name, (*entry).d_namlen as usize);
            if name == b"." || name == b".." || (!hidden && name.starts_with(b".")) {
                continue;
            }
            if crate::SESSION && privacy::component(name) {
                // A successful ls must never silently omit entries.
                libc::closedir(stream);
                return Some(Err(io::Error::other("listing includes private paths")));
            }
            if timed {
                let mut st: libc::stat = std::mem::zeroed();
                if libc::fstatat(
                    libc::dirfd(stream),
                    raw_name.cast(),
                    &mut st,
                    libc::AT_SYMLINK_NOFOLLOW,
                ) != 0
                {
                    break false;
                }
                times.push((st.st_mtime, st.st_mtime_nsec));
            }
            if !ls {
                match (*entry).d_type {
                    libc::DT_REG => (),
                    libc::DT_UNKNOWN => {
                        // Use the directory descriptor, even if the parent moved.
                        let mut stat: libc::stat = std::mem::zeroed();
                        if libc::fstatat(
                            libc::dirfd(stream),
                            raw_name.cast(),
                            &mut stat,
                            libc::AT_SYMLINK_NOFOLLOW,
                        ) != 0
                        {
                            break false;
                        }
                        if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
                            continue;
                        }
                    }
                    _ => continue,
                }
            }
            if names.len() == 65536 {
                break false;
            }
            let start = bytes.len();
            bytes.extend_from_slice(name);
            names.push(start..bytes.len());
            bytes.push(b'\n');
        };
        if libc::closedir(stream) != 0 || !valid {
            return None;
        }
    }
    if let Some(collator) = collator {
        let texts: Vec<_> = names.iter().map(|name| &bytes[name.clone()]).collect();
        // Two names can contradict each other, so judge all of them together.
        if texts.iter().any(|name| name.contains(&b'\n')) || !collator.certain(&texts.concat()) {
            return None;
        }
        let mut order = collator.sorted(&texts)?;
        if timed {
            // A stable sort keeps the collation order of equal times.
            order.sort_by_key(|&i| std::cmp::Reverse(times[i]));
        }
        names = order.into_iter().map(|i| names[i].clone()).collect();
    } else if timed {
        let mut rows: Vec<_> = times.into_iter().zip(names).collect();
        rows.sort_unstable_by_key(|(time, range)| {
            (std::cmp::Reverse(*time), &bytes[range.clone()])
        });
        names = rows.into_iter().map(|(_, range)| range).collect();
    } else if ls {
        names.sort_unstable_by_key(|a| std::ffi::OsStr::from_bytes(&bytes[a.clone()]));
    }
    Some((|| {
        let prefix = format!("{path}/");
        for name in names {
            if !ls {
                out.write_all(prefix.as_bytes())?;
            }
            out.write_all(&bytes[name.start..=name.end])?;
        }
        Ok(0)
    })())
}

#[test]
fn word_counts_match_bytes_across_blocks() {
    let mut data = Vec::new();
    for a in 0..=255 {
        for b in 0..=255 {
            data.extend([a, b, b' ', b, b'\n']);
        }
    }
    data.extend_from_slice(b"x x");
    fn check<const AWK: bool>(data: &[u8], space: fn(&u8) -> bool) {
        let words = data.split(space).filter(|s| !s.is_empty()).count() as u64;
        let lines = data.iter().filter(|&&x| x == 10).count() as u64;
        for size in [1, 15, 16, 17, 4079, 4080, 4081, BLOCK] {
            let mut carry = true;
            let mut sum = (0, 0);
            for bytes in data.chunks(size) {
                let (w, l) = word_counts::<AWK>(bytes, &mut carry);
                sum.0 += w;
                sum.1 += l;
            }
            assert_eq!(sum, (words, lines));
            assert!(!carry);
        }
    }
    check::<false>(&data, |x| matches!(x, 9..=13 | 32));
    check::<true>(&data, |x| matches!(x, 9 | 10 | 32));
}
