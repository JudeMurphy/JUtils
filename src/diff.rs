//! Exact file comparisons, single edits and isolated blank-line deletions. Decide before writing.
use crate::{
    files::{Outcome, regular_info},
    records::split,
};
use memchr::{memchr, memchr_iter, memrchr, memrchr_iter};
use std::{
    fs::{File, Metadata},
    io::{self, Write},
    os::unix::fs::{FileExt, MetadataExt},
};

const BLOCK: usize = 128 << 10;

pub fn run(args: &[&str], out: &mut impl Write) -> Outcome {
    let [opts @ .., left, right] = args else {
        return None;
    };
    let brief = matches!(
        opts,
        ["-q"] | ["-qs"] | ["-sq"] | ["-q", "-s"] | ["-s", "-q"]
    );
    let same = matches!(
        opts,
        ["-s"] | ["-qs"] | ["-sq"] | ["-q", "-s"] | ["-s", "-q"]
    );
    let unified = matches!(opts, ["-u"] | ["-u", "-L", _, "-L", _]);
    if !(brief || same || unified || opts.is_empty()) {
        return None;
    }
    let (a, ma) = regular_info(left)?;
    let (b, mb) = regular_info(right)?;
    let (len_a, len_b) = (ma.len() as usize, mb.len() as usize);
    let mut x = [0; BLOCK];
    let mut y = [0; BLOCK];
    let mut pos = 0;
    let mut prior = 0;
    let mut binary = false;
    let end = len_a.min(len_b);
    if !brief || len_a == len_b {
        while pos < end {
            let n = BLOCK.min(end - pos);
            a.read_exact_at(&mut x[..n], pos as u64).ok()?;
            b.read_exact_at(&mut y[..n], pos as u64).ok()?;
            if x[..n] != y[..n] {
                break;
            }
            if !brief {
                prior += lines(&x[..n]);
                binary |= memchr(0, &x[..n]).is_some();
            }
            pos += n;
        }
    }
    let stable = || unchanged(&a, &ma) && unchanged(&b, &mb);
    if pos == len_a && pos == len_b {
        if !stable() {
            return None;
        }
        return Some(if same {
            writeln!(out, "Files {left} and {right} are identical").map(|_| 0)
        } else {
            Ok(0)
        });
    }
    if brief {
        if !stable() {
            return None;
        }
        return Some(writeln!(out, "Files {left} and {right} differ").map(|_| 1));
    }
    if binary || len_a.abs_diff(len_b) > BLOCK {
        return None;
    }

    // Hold only the mismatching block and its context. Align the two remaining
    // tails at EOF so insertion/deletion never requires indexing the whole file.
    let start = pos.saturating_sub(16384);
    let mut remaining = end.saturating_sub(pos + BLOCK + 16384);
    let mut old = window(&a, start, len_a - remaining)?;
    let mut new = window(&b, start, len_b - remaining)?;
    if remaining == 0
        && [&old, &new]
            .iter()
            .any(|data| !data.is_empty() && !data.ends_with(b"\n"))
    {
        return None;
    }
    if remaining != 0 {
        let u = memrchr(b'\n', &old)? + 1;
        let v = memrchr(b'\n', &new)? + 1;
        if old[u..] != new[v..] {
            return None;
        }
        old.truncate(u);
        new.truncate(v);
    }
    if old == new || old.len().min(new.len()) < pos - start {
        return None;
    }
    let change = edit(&old, &new)?;
    if !single(&change) {
        if unified || start != 0 || remaining != 0 || !stable() {
            return None;
        }
        return blank_deletions(&change, out);
    }
    if start != 0 && lines(change.before) < 4 || remaining != 0 && lines(change.after) < 3 {
        return None;
    }
    let skipped = prior.checked_sub(lines(&old[..pos - start]))?;
    while remaining != 0 {
        let n = BLOCK.min(remaining);
        a.read_exact_at(&mut x[..n], (len_a - remaining) as u64)
            .ok()?;
        b.read_exact_at(&mut y[..n], (len_b - remaining) as u64)
            .ok()?;
        if x[..n] != y[..n] || memchr(0, &x[..n]).is_some() || (n == remaining && x[n - 1] != b'\n')
        {
            return None;
        }
        remaining -= n;
    }
    if !stable() {
        return None;
    }
    let titles = if let ["-u", "-L", old, "-L", new] = opts {
        Some([old.to_string(), new.to_string()])
    } else if unified {
        Some([title(left, ma.mtime())?, title(right, mb.mtime())?])
    } else {
        None
    };
    Some(change.write(skipped, titles, out).map(|_| 1))
}

fn window(file: &File, start: usize, end: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0; end - start];
    file.read_exact_at(&mut bytes, start as u64).ok()?;
    if memchr(0, &bytes).is_some() {
        return None;
    }
    Some(bytes)
}

pub(crate) fn unchanged(file: &File, initial: &Metadata) -> bool {
    file.read_at(&mut [0], initial.len()).ok() == Some(0)
        && file.metadata().is_ok_and(|now| {
            now.len() == initial.len()
                && now.mtime() == initial.mtime()
                && now.mtime_nsec() == initial.mtime_nsec()
                && now.ctime() == initial.ctime()
                && now.ctime_nsec() == initial.ctime_nsec()
        })
}

fn title(path: &str, seconds: i64) -> Option<String> {
    let mut time = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r writes one tm when it returns a non-null pointer.
    let t = unsafe {
        if libc::localtime_r(&seconds, time.as_mut_ptr()).is_null() {
            return None;
        }
        time.assume_init()
    };
    let year = t.tm_year.checked_add(1900)?;
    if !(1000..=9999).contains(&year) {
        return None;
    }
    Some(format!(
        "{path}\t{year}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec
    ))
}

struct Edit<'a> {
    before: &'a [u8],
    old: &'a [u8],
    new: &'a [u8],
    after: &'a [u8],
}

// Compare long equal ranges using the platform's vectorized slice comparison.
fn common(a: &[u8], b: &[u8], reverse: bool) -> usize {
    let n = a.len().min(b.len());
    let mut matched = 0;
    for size in [16384, 256, 16, 1] {
        while matched + size <= n {
            let offset = |len| {
                if reverse {
                    len - matched - size
                } else {
                    matched
                }
            };
            let i = offset(a.len());
            let j = offset(b.len());
            if a[i..i + size] != b[j..j + size] {
                break;
            }
            matched += size;
        }
    }
    matched
}

fn edit<'a>(a: &'a [u8], b: &'a [u8]) -> Option<Edit<'a>> {
    let shared = common(a, b, false);
    let start = memrchr(b'\n', &a[..shared]).map_or(0, |i| i + 1);
    let (before, a) = a.split_at(start);
    let b = &b[start..];
    let shared = common(a, b, true);
    let mut tail = shared;
    let boundary = |v: &[u8]| v.len() == tail || v[v.len() - tail - 1] == b'\n';
    if !boundary(a) || !boundary(b) {
        tail -= memchr(b'\n', &a[a.len() - tail..])? + 1;
    }
    let (old, after) = a.split_at(a.len() - tail);
    let new = &b[..b.len() - tail];
    Some(Edit {
        before,
        old,
        new,
        after,
    })
}

// With the common ends removed, BSD keeps the earliest matching rows.
// Accept only complete files with separated, single blank lines removed.
fn blank_deletions(change: &Edit<'_>, out: &mut impl Write) -> Outcome {
    if change.after.starts_with(b"\n") {
        return None;
    }
    let mut kept = split(change.new).peekable();
    let mut deleted = Vec::new();
    for (i, row) in split(change.old).enumerate() {
        if kept.next_if_eq(&row).is_none() {
            if row != b"\n" || deleted.len() == 32 || deleted.last() == Some(&i) {
                return None;
            }
            deleted.push(i + 1);
        }
    }
    if kept.next().is_some() || deleted.len() < 2 {
        return None;
    }
    let prior = lines(change.before);
    Some(
        deleted
            .into_iter()
            .enumerate()
            .try_for_each(|(n, i)| writeln!(out, "{}d{}\n< ", prior + i, prior + i - n - 1))
            .map(|_| 1),
    )
}

fn single(change: &Edit<'_>) -> bool {
    let (old, new, after) = (change.old, change.new, change.after);
    // A matching row inside the edit or across its boundary can give BSD a
    // different alignment. Leave such cases and large rewrites to native diff.
    if !old.is_empty() && !new.is_empty() || !after.is_empty() {
        if old.len() + new.len() > 65536 || lines(old) + lines(new) > 32 {
            return false;
        }
        let first = split(after).next();
        if split(old).any(|x| Some(x) == first || split(new).any(|y| x == y))
            || split(new).any(|x| Some(x) == first)
        {
            return false;
        }
    }
    true
}

fn lines(data: &[u8]) -> usize {
    memchr_iter(b'\n', data).count()
}

fn range(out: &mut impl Write, prior: usize, size: usize, unified: bool) -> io::Result<()> {
    let start = prior + usize::from(size != 0);
    write!(out, "{start}")?;
    if unified && size != 1 {
        write!(out, ",{size}")?
    } else if !unified && size > 1 {
        write!(out, ",{}", prior + size)?
    }
    Ok(())
}

fn rows(out: &mut impl Write, prefix: &[u8], data: &[u8]) -> io::Result<()> {
    for line in split(data) {
        out.write_all(prefix)?;
        out.write_all(line)?;
    }
    Ok(())
}

impl Edit<'_> {
    fn write(
        &self,
        skipped: usize,
        titles: Option<[String; 2]>,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let prior = skipped + lines(self.before);
        let old = lines(self.old);
        let new = lines(self.new);
        if let Some([a, b]) = titles {
            let start = memrchr_iter(b'\n', self.before).nth(3).map_or(0, |i| i + 1);
            let end = memchr_iter(b'\n', self.after)
                .nth(2)
                .map_or(self.after.len(), |i| i + 1);
            let top = &self.before[start..];
            let bottom = &self.after[..end];
            let offset = prior - lines(top);
            let context = lines(top) + lines(bottom);
            write!(out, "--- {a}\n+++ {b}\n@@ -")?;
            range(out, offset, context + old, true)?;
            out.write_all(b" +")?;
            range(out, offset, context + new, true)?;
            out.write_all(b" @@\n")?;
            rows(out, b" ", top)?;
            rows(out, b"-", self.old)?;
            rows(out, b"+", self.new)?;
            rows(out, b" ", bottom)
        } else {
            range(out, prior, old, false)?;
            out.write_all(if old == 0 {
                b"a"
            } else if new == 0 {
                b"d"
            } else {
                b"c"
            })?;
            range(out, prior, new, false)?;
            writeln!(out)?;
            rows(out, b"< ", self.old)?;
            if old != 0 && new != 0 {
                out.write_all(b"---\n")?
            }
            rows(out, b"> ", self.new)
        }
    }
}

#[test]
fn isolated_deleted_lines_stay_native() {
    // The worker accepts only paths relative to its working directory.
    let dir = tempfile::tempdir_in(".").unwrap();
    let root = std::path::Path::new(dir.path().file_name().unwrap());
    let a = root.join("a");
    let b = root.join("b");
    std::fs::write(&a, b"a\n\nb\nc\n\n\nd\ne\n\nf\n").unwrap();
    std::fs::write(&b, b"a\nb\nc\n\nd\ne\nf\n").unwrap();
    let mut out = Vec::new();
    assert_eq!(
        run(&[a.to_str().unwrap(), b.to_str().unwrap()], &mut out)
            .unwrap()
            .unwrap(),
        1
    );
    assert_eq!(out, b"2d1\n< \n6d4\n< \n9d6\n< \n");

    // BSD retains the first blank in the last pair even beside a common suffix.
    std::fs::write(&a, "\n\na\n\n\né\n").unwrap();
    std::fs::write(&b, "\na\n\né\n").unwrap();
    out.clear();
    assert!(run(&[a.to_str().unwrap(), b.to_str().unwrap()], &mut out).is_none());
    assert!(out.is_empty());
}
