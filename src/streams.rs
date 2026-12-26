//! Byte-order filters shared by file reads and bounded shell pipelines.
use crate::{
    files::{self, Outcome},
    records,
};
use std::{cmp::Ordering, io::Write, path::Path};

pub(crate) fn reverse(data: &[u8], c: bool, out: &mut impl Write) -> Outcome {
    if !c && ((!crate::EMBEDDED && !records::utf8_locale()) || std::str::from_utf8(data).is_err()) {
        return None;
    }
    let mut scratch = Vec::new();
    Some((|| {
        for line in records::split(data) {
            let text = line.strip_suffix(b"\n").unwrap_or(line);
            scratch.clear();
            if c || text.is_ascii() {
                scratch.extend_from_slice(text);
                scratch.reverse();
            } else {
                // The whole input passed validation above. LF cannot split a scalar.
                for ch in std::str::from_utf8(text).unwrap().chars().rev() {
                    scratch.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                }
            }
            scratch.push(b'\n');
            out.write_all(&scratch)?;
        }
        Ok(0)
    })())
}

pub(crate) fn comm(cwd: &Path, args: &[&str], out: &mut impl Write) -> Outcome {
    let (mask, a, b) = match args {
        [a, b] => ("", a, b),
        [opts, a, b] if matches!(*opts, "-1" | "-2" | "-3" | "-12" | "-13" | "-23") => {
            (*opts, a, b)
        }
        _ => return None,
    };
    let read = |p: &str| {
        if p.starts_with(['-', '+']) {
            return None;
        }
        let bytes = records::read_text(&mut files::regular(cwd.join(p).to_str()?)?)?;
        (bytes.is_empty() || bytes.ends_with(b"\n")).then_some(bytes)
    };
    let (left, right) = (read(a)?, read(b)?);
    let (mut a, mut b) = (
        left.split_inclusive(|&x| x == b'\n').peekable(),
        right.split_inclusive(|&x| x == b'\n').peekable(),
    );
    let cols = [
        !mask.contains('1'),
        !mask.contains('2'),
        !mask.contains('3'),
    ];
    Some((|| {
        loop {
            let order = match (a.peek(), b.peek()) {
                (Some(x), Some(y)) => x[..x.len() - 1].cmp(&y[..y.len() - 1]),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => break,
            };
            let (col, line) = match order {
                Ordering::Less => (0, a.next()),
                Ordering::Greater => (1, b.next()),
                Ordering::Equal => {
                    b.next();
                    (2, a.next())
                }
            };
            if cols[col] {
                let tabs = cols[..col].iter().filter(|&&show| show).count();
                out.write_all(&b"\t\t"[..tabs])?;
                out.write_all(line.unwrap())?;
            }
        }
        Ok(0)
    })())
}

// Keep names, timezone extensions, padding modifiers and parsing with BSD date.
pub(crate) fn date(args: &[&str], out: &mut impl Write) -> Outcome {
    let ["-u", fmt] = args else { return None };
    let format = fmt.strip_prefix('+')?;
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let value = utc(format, seconds.try_into().ok()?)?;
    Some(
        out.write_all(&value)
            .and_then(|()| out.write_all(b"\n"))
            .map(|_| 0),
    )
}

fn utc(format: &str, seconds: libc::time_t) -> Option<Vec<u8>> {
    if format == "%s" {
        return Some(seconds.to_string().into_bytes());
    }
    if format.len() > 256 {
        return None;
    }
    let mut chars = format.bytes();
    while let Some(b) = chars.next() {
        if b == b'%' && !b"%YymdHMSFTjwu".contains(&chars.next()?) {
            return None;
        }
    }
    let fmt = std::ffi::CString::new(format).ok()?;
    let mut tm = std::mem::MaybeUninit::uninit();
    let mut result = vec![0; 1024];
    // SAFETY: gmtime_r initializes tm on success. strftime receives a terminated
    // format, the initialized UTC time and the exact writable buffer length.
    let n = unsafe {
        if libc::gmtime_r(&seconds, tm.as_mut_ptr()).is_null() {
            return None;
        }
        libc::strftime(
            result.as_mut_ptr().cast(),
            result.len(),
            fmt.as_ptr(),
            tm.as_ptr(),
        )
    };
    if n == 0 {
        return None;
    }
    result.truncate(n);
    Some(result)
}

#[test]
fn fixed_utc_formats() {
    for (stamp, format, want) in [
        (0, "%Y-%m-%dT%H:%M:%SZ", "1970-01-01T00:00:00Z"),
        (951782400, "%F %T %j", "2000-02-29 00:00:00 060"),
        (123456789, "%s", "123456789"),
    ] {
        assert_eq!(utc(format, stamp).unwrap(), want.as_bytes());
    }
    assert!(utc("%Z", 0).is_none());
}
