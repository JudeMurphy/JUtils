//! Ordered parallel passes over the complete lines of one large regular file.
use crate::crowd::OnCrash;
use memchr::{memchr, memchr_iter, memrchr};
use std::{
    fs::{File, Metadata},
    io::{self, Write},
    os::unix::fs::FileExt,
    sync::{Condvar, Mutex},
};

// Below this size starting the threads costs more than they save.
pub(crate) const MIN: u64 = 2 << 20;
// The longest record, with its newline, that checked text may contain.
const RECORD: usize = 32 << 20;
// Results kept private while a later line can still turn out to be unsafe.
pub(crate) const STAGED: usize = 16 << 20;

/// Decides whether a run of complete lines is safe to handle here.
pub(crate) type Check<'a> = &'a (dyn Fn(&[u8]) -> bool + Sync);
/// Two totals added up over all regions, such as matches and words.
pub(crate) type Totals = [u64; 2];

struct Region {
    totals: Totals,
    bytes: Vec<u8>,
}

// Positional reads leave the shared offset alone, so a declined file can still
// be handed to the native tool.
fn fill(file: &File, buf: &mut Vec<u8>, from: usize, at: u64, len: usize) -> Option<()> {
    if buf.len() < from + len {
        buf.resize(from + len, 0);
    }
    file.read_exact_at(&mut buf[from..from + len], at).ok()
}

// Region i owns every line that starts inside it, including a tail that runs
// over the end. A line start directly follows a newline or the start of the file.
fn rows<'a>(
    file: &File,
    buf: &'a mut Vec<u8>,
    at: u64,
    end: u64,
    size: u64,
    bounded: bool,
) -> Option<&'a [u8]> {
    let from = at.saturating_sub(1);
    let mut len = (end - from) as usize;
    fill(file, buf, 0, from, len)?;
    let start = if at == 0 {
        0
    } else {
        match memchr(b'\n', &buf[..len]) {
            // A newline in the last byte starts a line of the next region.
            Some(i) if i + 1 < len => i + 1,
            _ => return Some(&[]),
        }
    };
    let mut step = 4096;
    while buf[len - 1] != b'\n' && from + (len as u64) < size {
        let n = step.min((size - from) as usize - len);
        fill(file, buf, len, from + len as u64, n)?;
        if let Some(i) = memchr(b'\n', &buf[len..len + n]) {
            len += i + 1;
            break;
        }
        len += n;
        step *= 2;
        if bounded && step > 2 * RECORD {
            return None;
        }
    }
    if bounded && len > RECORD {
        let last = memrchr(b'\n', &buf[start..len - 1]).map_or(start, |i| start + i + 1);
        if len - last > RECORD {
            return None;
        }
    }
    Some(&buf[start..len])
}

/// The complete lines at the start of the file, for questions that rarely need more.
pub(crate) fn head(file: &File) -> Option<Vec<u8>> {
    let mut buf = vec![0; 128 << 10];
    let len = file.read_at(&mut buf, 0).ok()?;
    buf.truncate(memrchr(b'\n', &buf[..len]).map_or(0, |i| i + 1));
    Some(buf)
}

/// Run `work` on every region and write the results in file order. It gets
/// whole lines and, if `numbered`, the number of lines before them, and returns
/// its totals. None means that nothing was written.
pub(crate) fn run(
    file: &File,
    meta: &Metadata,
    check: Option<Check>,
    numbered: bool,
    work: impl Fn(&[u8], u64, &mut Vec<u8>) -> Totals + Sync,
    out: &mut impl Write,
) -> Option<io::Result<Totals>> {
    if check.is_none() {
        return stream(file, meta.len(), numbered, &work, out);
    }
    let mut staged = Vec::new();
    let mut size = 0;
    let mut dense = false;
    let mut totals = [0; 2];
    let done = pass(file, meta.len(), check, numbered, &work, |region| {
        add(&mut totals, region.totals);
        size += region.bytes.len();
        dense = size > STAGED;
        if !region.bytes.is_empty() {
            staged.push(region.bytes);
        }
        Ok((!dense).then(Vec::new))
    });
    match done {
        Some(Err(e)) => return Some(Err(e)),
        Some(Ok(())) if crate::diff::unchanged(file, meta) => {
            for bytes in staged {
                if let Err(e) = out.write_all(&bytes) {
                    return Some(Err(e));
                }
            }
            return Some(Ok(totals));
        }
        // Too much to hold back. Check the complete file first, then stream it.
        _ if dense => (),
        _ => return None,
    }
    drop(staged);
    pass(
        file,
        meta.len(),
        check,
        false,
        &|_: &[u8], _, _: &mut Vec<u8>| [0; 2],
        |region| Ok(Some(region.bytes)),
    )?
    .ok()?;
    if !crate::diff::unchanged(file, meta) {
        return None;
    }
    stream(file, meta.len(), numbered, &work, out)
}

fn stream(
    file: &File,
    size: u64,
    numbered: bool,
    work: &(impl Fn(&[u8], u64, &mut Vec<u8>) -> Totals + Sync),
    out: &mut impl Write,
) -> Option<io::Result<Totals>> {
    let mut totals = [0; 2];
    let mut written = false;
    let done = pass(file, size, None, numbered, work, |region| {
        add(&mut totals, region.totals);
        written |= !region.bytes.is_empty();
        out.write_all(&region.bytes)?;
        Ok(Some(region.bytes))
    });
    match done {
        None if written => Some(Err(io::Error::other("file changed while reading"))),
        done => done.map(|done| done.map(|()| totals)),
    }
}

fn add(sum: &mut Totals, more: Totals) {
    sum[0] += more[0];
    sum[1] += more[1];
}

fn pass(
    file: &File,
    size: u64,
    check: Option<Check>,
    numbered: bool,
    work: &(impl Fn(&[u8], u64, &mut Vec<u8>) -> Totals + Sync),
    mut emit: impl FnMut(Region) -> io::Result<Option<Vec<u8>>>,
) -> Option<io::Result<()>> {
    #[derive(Default)]
    struct Count {
        regions: usize,
        lines: u64,
        failed: bool,
    }
    let span = (size / 24).clamp(256 << 10, 1 << 20);
    let count = size.div_ceil(span) as usize;
    let spare = Mutex::new(Vec::<Vec<u8>>::new());
    let counts = Mutex::new(Count::default());
    let counted = Condvar::new();
    let region = |buf: &mut Vec<u8>, i: usize| {
        let _crash = OnCrash(|| {
            let _ = counts.lock().map(|mut counts| counts.failed = true);
            counted.notify_all();
        });
        let at = i as u64 * span;
        let data = rows(file, buf, at, (at + span).min(size), size, check.is_some())
            .filter(|data| check.is_none_or(|valid| valid(data)));
        let mut before = 0;
        if numbered {
            // Regions are claimed in order, so the earlier ones are counted soon.
            let own = data.map_or(0, |data| memchr_iter(b'\n', data).count() as u64);
            let mut counts = counted
                .wait_while(counts.lock().unwrap(), |c| c.regions < i && !c.failed)
                .unwrap();
            before = counts.lines;
            counts.lines += own;
            counts.regions += 1;
            counts.failed |= data.is_none();
            counted.notify_all();
        }
        let mut bytes = spare.lock().unwrap().pop().unwrap_or_default();
        let totals = work(data?, before, &mut bytes);
        Some(Region { totals, bytes })
    };
    ordered(count, Vec::new, region, |result| {
        let Some(mut bytes) = emit(result)? else {
            return Ok(false);
        };
        bytes.clear();
        spare.lock().unwrap().push(bytes);
        Ok(true)
    })
}

pub(crate) fn jobs(count: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(6)
        .min(count)
}

/// Make `count` items on several threads and hand them over in order. None
/// means that an item could not be made or that `emit` declined one.
pub(crate) fn ordered<S, T: Send>(
    count: usize,
    state: impl Fn() -> S + Sync,
    make: impl Fn(&mut S, usize) -> Option<T> + Sync,
    mut emit: impl FnMut(T) -> io::Result<bool>,
) -> Option<io::Result<()>> {
    struct Queue<T> {
        next: usize,
        head: usize,
        stopped: bool,
        slots: Vec<Option<T>>,
    }
    let jobs = jobs(count);
    let window = 2 * jobs + 2;
    let queue = Mutex::new(Queue {
        next: 0,
        head: 0,
        stopped: false,
        slots: (0..window).map(|_| None).collect(),
    });
    let space = Condvar::new();
    let ready = Condvar::new();
    let stop = || {
        let _ = queue.lock().map(|mut q| q.stopped = true);
        space.notify_all();
        ready.notify_all();
    };
    let run = || {
        let _crash = OnCrash(stop);
        let mut state = state();
        let mut q = queue.lock().unwrap();
        loop {
            q = space
                .wait_while(q, |q| {
                    !q.stopped && q.next < count && q.next - q.head >= window
                })
                .unwrap();
            if q.stopped || q.next >= count {
                return;
            }
            let i = q.next;
            q.next += 1;
            drop(q);
            let result = make(&mut state, i);
            q = queue.lock().unwrap();
            if result.is_none() {
                q.stopped = true;
                space.notify_all();
                ready.notify_one();
                return;
            }
            q.slots[i % window] = result;
            if q.head == i {
                ready.notify_one();
            }
        }
    };
    std::thread::scope(|scope| {
        let _crash = OnCrash(stop);
        let mut consume = || {
            for _ in 0..jobs {
                std::thread::Builder::new().spawn_scoped(scope, run).ok()?;
            }
            for i in 0..count {
                let mut q = ready
                    .wait_while(queue.lock().unwrap(), |q| {
                        q.slots[i % window].is_none() && !q.stopped
                    })
                    .unwrap();
                let result = q.slots[i % window].take()?;
                q.head += 1;
                space.notify_one();
                drop(q);
                match emit(result) {
                    Ok(true) => (),
                    Ok(false) => return None,
                    Err(e) => return Some(Err(e)),
                }
            }
            Some(Ok(()))
        };
        let result = consume();
        stop();
        result
    })
}

#[test]
fn a_crash_while_reading_regions_ends_the_others() {
    use crate::crowd::tests::crashes;
    let items = |maker: bool| {
        move || {
            let crash = move |here: bool, i| assert!(here != maker || i != 70, "as intended");
            let make = |_: &mut (), i| {
                crash(true, i);
                Some(i)
            };
            let _ = ordered(
                200,
                || (),
                make,
                |i| {
                    crash(false, i);
                    Ok(true)
                },
            );
        }
    };
    let numbered = || {
        let mut file = tempfile::tempfile().unwrap();
        let lines = b"line\n".repeat(500_000);
        file.write_all(&[&lines[..], b"crash\n", &lines].concat())
            .unwrap();
        let check = |data: &[u8]| {
            assert!(
                memchr::memmem::find(data, b"crash").is_none(),
                "as intended"
            );
            true
        };
        let meta = file.metadata().unwrap();
        run(
            &file,
            &meta,
            Some(&check),
            true,
            |_, _, _| [0; 2],
            &mut Vec::new(),
        );
    };
    assert!(crashes(items(true)) && crashes(items(false)) && crashes(numbered));
}
