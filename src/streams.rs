//! Byte-order filters shared by file reads and bounded shell pipelines.
use crate::{
    collate::Collator,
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

pub(crate) fn comm(
    cwd: &Path,
    args: &[&str],
    collator: Option<&Collator>,
    out: &mut impl Write,
) -> Outcome {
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
        if collator.is_some() && std::str::from_utf8(&bytes).is_err() {
            return None;
        }
        (bytes.is_empty() || bytes.ends_with(b"\n")).then_some(bytes)
    };
    let (left, right) = (read(a)?, read(b)?);
    let cols = [
        !mask.contains('1'),
        !mask.contains('2'),
        !mask.contains('3'),
    ];
    if let Some(collator) = collator {
        // Decide every order before the first byte. The result fits in memory.
        let mut bytes = Vec::new();
        merge(&left, &right, cols, |x, y| collator.order(x, y), &mut bytes)?.ok()?;
        return Some(out.write_all(&bytes).map(|()| 0));
    }
    merge(&left, &right, cols, |x, y| Some(x.cmp(y)), out)
}

fn merge(
    left: &[u8],
    right: &[u8],
    cols: [bool; 3],
    compare: impl Fn(&[u8], &[u8]) -> Option<Ordering>,
    out: &mut impl Write,
) -> Outcome {
    let (mut a, mut b) = (
        left.split_inclusive(|&x| x == b'\n').peekable(),
        right.split_inclusive(|&x| x == b'\n').peekable(),
    );
    let mut step = || {
        loop {
            let order = match (a.peek(), b.peek()) {
                (Some(x), Some(y)) => {
                    let Some(order) = compare(&x[..x.len() - 1], &y[..y.len() - 1]) else {
                        return Ok(None);
                    };
                    order
                }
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
        Ok(Some(0))
    };
    step().transpose()
}

/// `date -u` in the languages that call the days Sun and Mon.
const PLAIN_DATE: &str = "%a %b %e %H:%M:%S UTC %Y";

// Keep names, timezone extensions, padding modifiers and parsing with BSD date.
pub(crate) fn date(args: &[&str], out: &mut impl Write) -> Outcome {
    let format = match args {
        // The names in it are those of the locale. A host shell has checked its own.
        ["-u"] if crate::EMBEDDED || english_time() => PLAIN_DATE,
        ["-u", format] => format.strip_prefix('+')?,
        _ => return None,
    };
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

fn english_time() -> bool {
    let name = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|name| !name.is_empty());
    name.is_none_or(|name| {
        ["C", "POSIX", "C.UTF-8", "en_US.UTF-8"]
            .iter()
            .any(|own| name == *own)
    })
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
        if format != PLAIN_DATE && b == b'%' && !b"%YymdHMSFTjwu".contains(&chars.next()?) {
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
        (951782400, "at %H, be", "at 00, be"),
        (951782400, PLAIN_DATE, "Tue Feb 29 00:00:00 UTC 2000"),
        (0, PLAIN_DATE, "Thu Jan  1 00:00:00 UTC 1970"),
    ] {
        assert_eq!(utc(format, stamp).unwrap(), want.as_bytes());
    }
    assert!(utc("%Z", 0).is_none() && utc("%a", 0).is_none());
}
