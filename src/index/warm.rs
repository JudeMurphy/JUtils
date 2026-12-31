//! Private to one Index. Keeps what the last syntax query read.
use super::*;
use crate::crowd::{Files, THREADS, Turns};
use std::{collections::HashMap, ops::ControlFlow};

// Build the trigram filter only when the task asks a second, different question.
// A missing bit proves absence. A collision always falls back to exact search.
struct Grams(Box<[u64; 64]>);
impl Grams {
    fn bit(s: &[u8]) -> (usize, u64) {
        let n = (s[0] as usize * 251 + s[1] as usize) * 251 + s[2] as usize;
        ((n >> 6) & 63, 1 << (n & 63))
    }
    fn new(bytes: &[u8]) -> Self {
        let mut bits = Box::new([0; 64]);
        for window in bytes.windows(3) {
            let (i, mask) = Self::bit(window);
            bits[i] |= mask;
        }
        Self(bits)
    }
    fn absent(&self, terms: &[String]) -> bool {
        terms.iter().all(|s| {
            // Keyword queries may match words separated by arbitrary text.
            s.split_whitespace().any(|word| {
                word.as_bytes().windows(3).any(|triple| {
                    let (i, mask) = Self::bit(triple);
                    self.0[i] & mask == 0
                })
            })
        })
    }
}

struct Entry<T> {
    /// Taken before the bytes were read. While it is the same, they are the ones of the file.
    stamp: Option<Stamp>,
    grams: Option<Grams>,
    bytes: Vec<u8>,
    result: T,
    cost: usize,
}

#[derive(Default)]
pub(super) struct Memo<T> {
    root: String,
    terms: Vec<String>,
    files: HashMap<PathBuf, Box<Entry<T>>>,
}

type Checked<T> = io::Result<Result<(Box<Entry<T>>, bool), &'static str>>;

/// Answers that are made in advance hold no more new memory than this and one per thread.
const HELD: usize = 2 << 20;

/// What stays for the next question: a 1,024th of the memory of this Mac, 32 to 256 MiB.
fn room() -> usize {
    // SAFETY: sysconf only reads two numbers.
    let size = |name| usize::try_from(unsafe { libc::sysconf(name) }).unwrap_or(0);
    let memory = size(libc::_SC_PHYS_PAGES).saturating_mul(size(libc::_SC_PAGESIZE));
    (memory >> 10).clamp(32 << 20, 256 << 20)
}

/// The answer of a file whose bytes are the ones of `row`.
fn again<T: Default>(
    path: &Path,
    mut row: Box<Entry<T>>,
    changed_terms: Option<&[String]>,
    visit: &impl Fn(&Path, &[u8]) -> io::Result<(T, usize)>,
) -> Checked<T> {
    let Some(keys) = changed_terms else {
        return Ok(Ok((row, true)));
    };
    if row.bytes.len() <= 128 << 10
        && !keys.is_empty()
        && row
            .grams
            .get_or_insert_with(|| Grams::new(&row.bytes))
            .absent(keys)
    {
        row.result = T::default();
        row.cost = 0;
        return Ok(Ok((row, true)));
    }
    (row.result, row.cost) = visit(path, &row.bytes)?;
    Ok(Ok((row, false)))
}

fn check<T: Default>(
    path: &Path,
    old: Option<Box<Entry<T>>>,
    changed_terms: Option<&[String]>,
    buf: &mut Vec<u8>,
    visit: &impl Fn(&Path, &[u8]) -> io::Result<(T, usize)>,
) -> Checked<T> {
    let mut stamp = None;
    if let Some(reason) = project::stamped(path, buf, |file| stamp = Stamp::open(file))? {
        return Ok(Err(reason));
    }
    // Reopen with O_NOFOLLOW_ANY and verify bytes even with unchanged size and time.
    if let Some(mut row) = old
        && row.bytes == *buf
    {
        row.stamp = stamp;
        return again(path, row, changed_terms, visit);
    }
    if let Some(reason) = project::excluded(buf) {
        return Ok(Err(reason));
    }
    let (result, cost) = visit(path, buf)?;
    let row = Entry {
        stamp,
        grams: None,
        bytes: buf.to_vec(),
        result,
        cost,
    };
    Ok(Ok((Box::new(row), false)))
}

/// The answer of a file that is as it was, without opening it.
fn known<T: Default>(
    path: &Path,
    old: &mut Option<Box<Entry<T>>>,
    changed_terms: Option<&[String]>,
    visit: &impl Fn(&Path, &[u8]) -> io::Result<(T, usize)>,
) -> Option<Checked<T>> {
    let stamp = old.as_ref()?.stamp?;
    (Stamp::of(path) == Some(stamp)).then(|| again(path, old.take().unwrap(), changed_terms, visit))
}

/// Gives an answer for each number below `count`, in their order. Those that `known` has, with the
/// new memory they take, need no turn. The others are for files that `read` has to open. Without
/// `any` these are all.
pub(super) fn each<R: Send>(
    count: usize,
    turns: &Turns,
    any: bool,
    known: impl Fn(usize) -> Option<(R, usize)> + Sync,
    read: impl Fn(usize, &mut Vec<u8>) -> R + Sync,
    weight: impl Fn(&R) -> usize + Sync,
    mut give: impl FnMut(usize, R) -> io::Result<()>,
) -> io::Result<()> {
    let mut answers = Vec::new();
    answers.resize_with(count, || None);
    let size = count.div_ceil(THREADS).max(256);
    let held = AtomicUsize::new(0);
    let look = |(part, answers): (usize, &mut [Option<R>])| {
        for (i, answer) in (part * size..).zip(answers) {
            // The rest is read, where an answer waits for room.
            if held.load(Ordering::Relaxed) >= HELD {
                return;
            }
            if let Some((row, new)) = known(i) {
                held.fetch_add(new, Ordering::Relaxed);
                *answer = Some(row);
            }
        }
    };
    std::thread::scope(|scope| {
        let seen = if any { &mut answers[..] } else { &mut [] };
        let mut parts = seen.chunks_mut(size).enumerate();
        let first = parts.next();
        for part in parts {
            // The files of a thread that does not start are read.
            let _ = std::thread::Builder::new().spawn_scoped(scope, move || look(part));
        }
        first.map(look);
    });
    let mut files = Files::new();
    for (i, answer) in answers.iter().enumerate() {
        if answer.is_none() {
            files.push(i);
        }
    }
    let mut next = 0;
    let mut pass = |place: usize, row: Option<R>| -> io::Result<()> {
        for (i, answer) in (next..place).zip(&mut answers[next..place]) {
            if let Some(row) = answer.take() {
                give(i, row)?;
            }
        }
        next = place;
        row.map_or(Ok(()), |row| give(place, row))
    };
    let end = files.read(
        turns,
        |&i, buf| read(i, buf),
        weight,
        |i, row| pass(files.all[i], row).map_or_else(ControlFlow::Break, ControlFlow::Continue),
    );
    if let ControlFlow::Break(e) = end {
        return Err(e);
    }
    pass(count, None)
}

impl<T: Default + Send> Memo<T> {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The contents of a file that is as it was when they were read.
    pub(super) fn bytes(&self, path: &Path) -> Option<&[u8]> {
        let row = self.files.get(path)?;
        (row.stamp.is_some() && Stamp::of(path) == row.stamp).then_some(&row.bytes)
    }

    pub(super) fn scan(
        &mut self,
        root: &str,
        terms: &[&str],
        paths: &[PathBuf],
        turns: &Turns,
        visit: impl Fn(&Path, &[u8]) -> io::Result<(T, usize)> + Sync,
        mut emit: impl FnMut(&Path, Result<(&T, &[u8]), &'static str>) -> io::Result<()>,
    ) -> io::Result<(usize, usize)> {
        let mut old = std::mem::take(&mut self.files);
        if self.root != root {
            old.clear();
            self.root = root.to_owned();
        }
        let changed_terms = if self.terms != terms {
            self.terms = terms.iter().map(|s| s.to_string()).collect();
            Some(self.terms.clone())
        } else {
            None
        };
        self.files.reserve(old.len());
        // A process with one answer has no next question.
        let once = crate::stamp::ONCE.load(Ordering::Relaxed);
        let mut budget = if once { 0 } else { room() };
        let (mut reused, mut rescanned) = (0, 0);
        let mut accept = |p: &Path, row: Checked<T>| -> io::Result<()> {
            match row? {
                Ok((entry, hit)) => {
                    if hit {
                        reused += 1;
                    } else {
                        rescanned += 1;
                    }
                    emit(p, Ok((&entry.result, &entry.bytes)))?;
                    let cost = entry.bytes.capacity()
                        + entry.cost
                        + p.as_os_str().len()
                        + 160
                        + size_of_val(&entry.stamp)
                        + usize::from(entry.grams.is_some()) * 512;
                    if let Some(left) = budget.checked_sub(cost) {
                        budget = left;
                        self.files.insert(p.to_owned(), entry);
                    }
                }
                Err(reason) => emit(p, Err(reason))?,
            }
            Ok(())
        };
        let terms = changed_terms.as_deref();
        let any = !old.is_empty();
        let old: Vec<_> = (paths.iter())
            .map(|path| Mutex::new(old.remove(path)))
            .collect();
        each(
            paths.len(),
            turns,
            any,
            |i| {
                let row = known(&paths[i], &mut old[i].lock().unwrap(), terms, &visit)?;
                let new = match &row {
                    Ok(Ok((entry, false))) => entry.cost,
                    _ => 0,
                };
                Some((row, new))
            },
            |i, buf| {
                let old = old[i].lock().unwrap().take();
                check(&paths[i], old, terms, buf, &visit)
            },
            |row| match row {
                Ok(Ok((entry, _))) => entry.bytes.capacity() + entry.cost + 1,
                _ => 1,
            },
            |i, row| accept(&paths[i], row),
        )?;
        Ok((reused, rescanned))
    }
}

#[test]
fn only_changed_files_are_searched_again() {
    use std::fs;
    let dir = tempfile::tempdir_in("target").unwrap();
    let paths: Vec<_> = (0..65)
        .map(|i| {
            let p = dir.path().join(format!("{i}.rs"));
            fs::write(&p, "fn first() {}\n").unwrap();
            p
        })
        .collect();
    let mut memo = Memo::default();
    let calls = AtomicUsize::new(0);
    let mut scan = |q: &str| {
        memo.scan(
            ".",
            &[q],
            &paths,
            &Turns::new(),
            |path, bytes| {
                calls.fetch_add(1, Ordering::Relaxed);
                // Another program writes when this one has read the file.
                if bytes.starts_with(b"fn early") {
                    fs::write(path, "fn later() {}\n").unwrap();
                }
                Ok((bytes[3], 1))
            },
            |_, row| {
                let (&letter, bytes) = row.unwrap();
                assert_eq!(letter, bytes[3]);
                Ok(())
            },
        )
        .unwrap()
    };
    assert_eq!(scan("a"), (0, 65));
    assert_eq!(scan("a"), (65, 0));
    let stamp = fs::metadata(&paths[3]).unwrap().modified().unwrap();
    fs::write(&paths[3], "fn other() {}\n").unwrap();
    File::open(&paths[3]).unwrap().set_modified(stamp).unwrap();
    assert_eq!(scan("a"), (64, 1));
    assert_eq!(calls.load(Ordering::Relaxed), 66);
    assert_eq!(scan("b"), (0, 65));
    fs::write(&paths[7], "fn early() {}\n").unwrap();
    assert_eq!(scan("b"), (64, 1));
    assert_eq!(scan("b"), (64, 1));
    assert_eq!(scan("b"), (65, 0));
    // Only the new file has to be opened.
    fs::write(&paths[5], "fn third() {}\n").unwrap();
    assert_eq!(memo.bytes(&paths[4]), Some(&b"fn first() {}\n"[..]));
    assert_eq!(memo.bytes(&paths[5]), None);
    let mut opens = |path: &&PathBuf| {
        let old = &mut memo.files.remove(*path);
        known(path, old, None, &|_, _| unreachable!()).is_none()
    };
    let open: Vec<_> = paths.iter().filter(|path| opens(path)).collect();
    assert_eq!(open, [&paths[5]]);
}

#[test]
fn a_mac_with_much_memory_keeps_a_large_project() {
    let dir = tempfile::tempdir_in("target").unwrap();
    let text = "fn one() {}\n".repeat(160_000);
    let paths: Vec<_> = (0..20)
        .map(|i| dir.path().join(format!("{i:02}.rs")))
        .collect();
    for path in &paths {
        std::fs::write(path, &text).unwrap();
    }
    let mut memo = Memo::default();
    let mut scan = |q: &str| {
        let visit = |_: &Path, _: &[u8]| Ok(((), 0));
        memo.scan(".", &[q], &paths, &Turns::new(), visit, |_, _| Ok(()))
            .unwrap();
        memo.files.len()
    };
    // 37 MiB, more than the 32 that every Mac keeps.
    let kept = paths.len().min(room() / (text.len() + 1024));
    assert!(kept >= 17);
    assert_eq!((scan("a"), scan("b")), (kept, kept));
}

#[test]
fn answers_in_advance_have_a_limit() {
    for (size, asks, opens) in [
        (0, 1000..=1000, 334..=334),
        // Four threads and two answers of each.
        (HELD / 2, 1..=12, 992..=999),
    ] {
        let (asked, opened) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let mut next = 0;
        each(
            1000,
            &Turns::new(),
            true,
            |i| {
                asked.fetch_add(1, Ordering::Relaxed);
                (i % 3 > 0).then_some((i, size))
            },
            |i, _| {
                opened.fetch_add(1, Ordering::Relaxed);
                i
            },
            |_| 1,
            |i, row| {
                assert_eq!((i, row), (next, next));
                next += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(next, 1000);
        assert!(asks.contains(&asked.into_inner()));
        assert!(opens.contains(&opened.into_inner()));
    }
}

#[test]
fn different_terms_never_hide_literal_or_keyword_hits() {
    let data = "fn café_summer() { greet(); }\nfn direct() {}\n";
    let grams = Grams::new(data.as_bytes());
    for term in [
        "café",
        "greet",
        "summer direct",
        "fn",
        "",
        "é",
        "() {",
        "fn direct",
    ] {
        assert!(!grams.absent(&["no_such_term".into(), term.into()]));
    }
    assert!(grams.absent(&["never_present".into()]));
}
