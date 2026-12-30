//! Private to one Index. Keeps what the last syntax query read.
use super::*;
use crate::crowd::{Files, Turns};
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
    grams: Option<Grams>,
    bytes: Vec<u8>,
    result: T,
    cost: usize,
}

#[derive(Default)]
pub(super) struct Memo<T> {
    root: String,
    terms: Vec<String>,
    files: HashMap<PathBuf, Entry<T>>,
}

type Checked<T> = io::Result<Result<(Entry<T>, bool), &'static str>>;

fn check<T: Default>(
    path: &Path,
    old: Option<Entry<T>>,
    changed_terms: Option<&[String]>,
    buf: &mut Vec<u8>,
    visit: &impl Fn(&Path, &[u8]) -> io::Result<(T, usize)>,
) -> Checked<T> {
    if let Some(reason) = project::read(path, buf)? {
        return Ok(Err(reason));
    }
    // Reopen with O_NOFOLLOW_ANY and verify bytes even with unchanged size and time.
    if let Some(mut row) = old
        && row.bytes == *buf
    {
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
        (row.result, row.cost) = visit(path, buf)?;
        return Ok(Ok((row, false)));
    }
    if let Some(reason) = project::excluded(buf) {
        return Ok(Err(reason));
    }
    let (result, cost) = visit(path, buf)?;
    Ok(Ok((
        Entry {
            grams: None,
            bytes: buf.to_vec(),
            result,
            cost,
        },
        false,
    )))
}

impl<T: Default + Send> Memo<T> {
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
        let mut budget = 32usize << 20;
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
        let mut files = Files::new();
        for path in paths {
            files.push((path, Mutex::new(old.remove(path))));
        }
        let end = files.read(
            turns,
            |(path, old), buf| {
                let old = old.lock().unwrap().take();
                check(path, old, changed_terms.as_deref(), buf, &visit)
            },
            |row| match row {
                Ok(Ok((entry, _))) => entry.bytes.capacity() + entry.cost + 1,
                _ => 1,
            },
            |i, row| {
                let done = row.map_or(Ok(()), |row| accept(files.all[i].0, row));
                done.map_or_else(ControlFlow::Break, ControlFlow::Continue)
            },
        );
        if let ControlFlow::Break(e) = end {
            return Err(e);
        }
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
            |_, bytes| {
                calls.fetch_add(1, Ordering::Relaxed);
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
