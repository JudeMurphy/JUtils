//! Private to one Index. The last search and last syntax query have separate budgets.
use super::*;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, mpsc},
    thread,
};

type Job = Box<dyn FnOnce(&mut Vec<u8>) + Send>;
#[derive(Default)]
pub(super) struct Pool(Vec<(mpsc::Sender<Job>, thread::JoinHandle<()>)>);

impl Pool {
    fn grow(&mut self, width: usize) -> io::Result<()> {
        while self.0.len() < width {
            let (tx, rx) = mpsc::channel::<Job>();
            let handle = thread::Builder::new()
                .name("jutils-read".into())
                .spawn(move || {
                    let mut buf = Vec::new();
                    for job in rx {
                        job(&mut buf);
                    }
                })?;
            self.0.push((tx, handle));
        }
        Ok(())
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // JCore can be unloaded as soon as its last handle closes.
        for (sender, worker) in self.0.drain(..) {
            drop(sender);
            let _ = worker.join();
        }
    }
}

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
            bytes: std::mem::take(buf),
            result,
            cost,
        },
        false,
    )))
}

impl<T: Default + Send + 'static> Memo<T> {
    pub(super) fn scan(
        &mut self,
        pool: &mut Pool,
        root: &str,
        terms: &[&str],
        paths: &[PathBuf],
        readers: usize,
        visit: impl Fn(&Path, &[u8]) -> io::Result<(T, usize)> + Sync + Send + 'static,
        mut emit: impl FnMut(&Path, Result<(&T, &[u8]), &'static str>) -> io::Result<()>,
    ) -> io::Result<(usize, usize)> {
        let mut old = std::mem::take(&mut self.files);
        if self.root != root {
            old.clear();
            self.root = root.to_owned();
        }
        let changed_terms = if self.terms != terms {
            self.terms = terms.iter().map(|s| s.to_string()).collect();
            Some(Arc::new(self.terms.clone()))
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
        let width = readers.min(thread::available_parallelism().map_or(1, usize::from));
        if paths.len() < 64 || width <= 1 {
            let mut buf = Vec::new();
            for p in paths {
                accept(
                    p,
                    check(
                        p,
                        old.remove(p),
                        changed_terms.as_deref().map(Vec::as_slice),
                        &mut buf,
                        &visit,
                    ),
                )?;
            }
        } else {
            pool.grow(width)?;
            let visit = Arc::new(visit);
            let mut pending = VecDeque::new();
            // One group per worker plus a bounded lookahead. Emit in listing order.
            fn drain<T>(
                (group, rx): (&[PathBuf], mpsc::Receiver<Vec<Checked<T>>>),
            ) -> io::Result<impl Iterator<Item = (&PathBuf, Checked<T>)>> {
                Ok(group.iter().zip(rx.recv().map_err(io::Error::other)?))
            }
            let mut result = Ok(());
            for (i, group) in paths.chunks(project::GROUP / 2).enumerate() {
                if pending.len() == width * 2 {
                    for (p, row) in drain(pending.pop_front().unwrap())? {
                        result = result.and_then(|()| accept(p, row));
                    }
                    if result.is_err() {
                        break;
                    }
                }
                let items: Vec<_> = group.iter().map(|p| (p.clone(), old.remove(p))).collect();
                let (tx, rx) = mpsc::channel();
                let visit = visit.clone();
                let keys = changed_terms.clone();
                pool.0[i % width]
                    .0
                    .send(Box::new(move |buf| {
                        let rows = items
                            .into_iter()
                            .map(|(p, prior)| {
                                check(&p, prior, keys.as_deref().map(Vec::as_slice), buf, &*visit)
                            })
                            .collect();
                        let _ = tx.send(rows);
                    }))
                    .map_err(|_| io::Error::other("project reader stopped"))?;
                pending.push_back((group, rx));
            }
            // No worker may keep reading after an error returns control to the host.
            for batch in pending {
                for (p, row) in drain(batch)? {
                    result = result.and_then(|()| accept(p, row));
                }
            }
            result?;
        }
        Ok((reused, rescanned))
    }
}

#[test]
fn readers_stay_warm_and_rescan_only_changed_files() {
    use std::fs;
    let dir = tempfile::tempdir_in("target").unwrap();
    let paths: Vec<_> = (0..65)
        .map(|i| {
            let p = dir.path().join(format!("{i}.rs"));
            fs::write(&p, "fn first() {}\n").unwrap();
            p
        })
        .collect();
    let mut pool = Pool::default();
    let mut memo = Memo::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut scan = |pool: &mut Pool, q: &str| {
        let calls = calls.clone();
        memo.scan(
            pool,
            ".",
            &[q],
            &paths,
            3,
            move |_, bytes| {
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
    assert_eq!(scan(&mut pool, "a"), (0, 65));
    let ids = |pool: &Pool| pool.0.iter().map(|w| w.1.thread().id()).collect::<Vec<_>>();
    let first = ids(&pool);
    if thread::available_parallelism().is_ok_and(|n| n.get() > 1) {
        assert!(!first.is_empty());
    }
    assert_eq!(scan(&mut pool, "a"), (65, 0));
    let stamp = fs::metadata(&paths[3]).unwrap().modified().unwrap();
    fs::write(&paths[3], "fn other() {}\n").unwrap();
    File::open(&paths[3]).unwrap().set_modified(stamp).unwrap();
    assert_eq!(scan(&mut pool, "a"), (64, 1));
    assert_eq!(calls.load(Ordering::Relaxed), 66);
    assert_eq!(scan(&mut pool, "b"), (0, 65));
    assert_eq!(ids(&pool), first);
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
