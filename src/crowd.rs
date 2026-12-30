//! Many files on a few threads, in turns with other programs that do the same.
//!
//! The kernel checks for the whole machine one after another who may open a file. Threads and
//! programs that ask at the same time wait for each other, and that costs more than the check:
//! 30 searches at once take three times as long as the same searches in turns.
use std::{
    fs::File,
    ops::{ControlFlow, Range},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicIsize, Ordering},
        mpsc,
    },
    thread::{self, Scope},
    time::{Duration, Instant},
};

/// More threads than this make a search slower.
pub(crate) const THREADS: usize = 4;
/// A file with less than this comes with one read, as it was at one moment.
pub(crate) const SMALL: usize = 64 << 10;

/// So many files come before the first turn. A small search never waits for a large one.
const FIRST: isize = 32;
/// Files between two looks at the clock.
const STEP: isize = 64;
const TURN: Duration = Duration::from_millis(4);
/// A stopped program keeps its turn. Nobody waits longer than this for it.
const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 500 });
/// Every Mac has this file, everybody can read it and nobody else locks it.
const PLACE: &str = "/usr/bin/grep";

#[derive(Default)]
pub(crate) struct Turn {
    place: Option<Arc<File>>,
    /// The start of the turn and the time in the kernel until then. None between two turns.
    since: Option<(Instant, Duration)>,
    /// Others did not let this program in. From now on one thread at a time goes on.
    crowd: bool,
}

impl Turn {
    /// How many files may be opened before the next look.
    fn next(&mut self, place: &str) -> isize {
        const ALL: isize = isize::MAX / 2;
        if self.place.is_none() {
            self.place = File::open(place).ok().map(Arc::new);
        }
        let Some(place) = &self.place else {
            return ALL;
        };
        if let Some((start, before)) = self.since {
            let time = start.elapsed();
            if time < TURN {
                return STEP;
            }
            self.since = None;
            let _ = place.unlock();
            // The time went to a slow disk or a hard pattern. Turns do not help there.
            if kernel() - before < time / 2 {
                return ALL;
            }
            // The next program needs a moment to come.
            thread::sleep(Duration::from_micros(20));
        }
        if place.try_lock().is_err() && !wait(place) {
            self.crowd = true;
            return 0;
        }
        self.since = Some((Instant::now(), kernel()));
        STEP
    }
}

/// The time that this program has spent in the kernel.
fn kernel() -> Duration {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage fills the value for the calling process.
    let time = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init().ru_stime
    };
    Duration::new(time.tv_sec as u64, time.tv_usec as u32 * 1000)
}

pub(crate) struct Turns {
    left: AtomicIsize,
    place: &'static str,
    turn: Mutex<Turn>,
}

impl Turns {
    pub(crate) fn new() -> Self {
        Self::at(PLACE)
    }

    fn at(place: &'static str) -> Self {
        Self {
            left: FIRST.into(),
            place,
            turn: Mutex::default(),
        }
    }

    /// Comes before a file or folder is opened. The answer has to live until it is read.
    pub(crate) fn take(&self) -> Option<MutexGuard<'_, Turn>> {
        let given = || self.left.fetch_sub(1, Ordering::Relaxed) > 0;
        if given() {
            return None;
        }
        let mut turn = self.turn.lock().unwrap();
        // Another thread asked at the same time and was faster.
        if given() {
            return None;
        }
        if !turn.crowd {
            self.left
                .store(turn.next(self.place) - 1, Ordering::Relaxed);
        }
        turn.crowd.then_some(turn)
    }

    /// Nothing is opened for a while.
    pub(crate) fn pause(&self) {
        // Whoever has this lock is about to take a turn or did not get one.
        if let Ok(mut turn) = self.turn.try_lock()
            && turn.since.take().is_some()
            && let Some(place) = &turn.place
        {
            self.left.store(0, Ordering::Relaxed);
            let _ = place.unlock();
        }
    }
}

/// A program that starts at this moment has a copy of the file. So closing it is not enough.
impl Drop for Turns {
    fn drop(&mut self) {
        self.pause();
    }
}

/// Asks in a thread of its own, because nobody can ask for a lock with a time limit.
fn wait(place: &Arc<File>) -> bool {
    if !stays() {
        return false;
    }
    let (tell, told) = mpsc::sync_channel(0);
    let place = place.clone();
    let ask = move || {
        // Nobody may listen any more. The turn ends with its last owner, so this thread gives
        // the file away.
        if place.lock().is_ok()
            && let Err(mpsc::SendError(place)) = tell.send(place)
        {
            let _ = place.unlock();
        }
    };
    let asked = thread::Builder::new().stack_size(64 << 10).spawn(ask);
    asked.is_ok() && told.recv_timeout(PATIENCE).is_ok()
}

/// A library can be unloaded while such a thread still waits, the program itself cannot.
fn stays() -> bool {
    unsafe extern "C" {
        fn _dyld_get_image_header(index: u32) -> *const libc::c_void;
    }
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: dladdr fills the value when it does not return zero. Image 0 is the program.
    unsafe {
        libc::dladdr(stays as *const libc::c_void, info.as_mut_ptr()) != 0
            && info.assume_init().dli_fbase.cast_const() == _dyld_get_image_header(0)
    }
}

/// Runs when its thread crashes, so that the others do not wait for that thread for ever.
pub(crate) struct OnCrash<F: FnMut()>(pub(crate) F);

impl<F: FnMut()> Drop for OnCrash<F> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0();
        }
    }
}

/// What a folder holds: its files, and its folders with the number of files before each.
pub(crate) struct List<F, T> {
    pub(crate) files: Vec<T>,
    pub(crate) folders: Vec<(usize, F)>,
}

impl<F, T> Default for List<F, T> {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            folders: Vec::new(),
        }
    }
}

struct Walk<F, T> {
    waiting: Vec<(usize, F)>,
    /// The folders of a list are places in this one.
    lists: Vec<List<usize, T>>,
    files: usize,
    busy: usize,
    idle: usize,
    threads: usize,
    failed: bool,
}

struct Walker<'a, F, T, L> {
    list: L,
    turns: &'a Turns,
    limit: usize,
    walk: Mutex<Walk<F, T>>,
    more: Condvar,
}

impl<F: Send, T: Send, L: Fn(F) -> Option<List<F, T>> + Sync> Walker<'_, F, T, L> {
    fn work<'s>(&'s self, scope: &'s Scope<'s, '_>) {
        let _crash = OnCrash(|| {
            let _ = self.walk.lock().map(|mut walk| walk.failed = true);
            self.more.notify_all();
        });
        let mut walk = self.walk.lock().unwrap();
        while !walk.failed && (walk.busy > 0 || !walk.waiting.is_empty()) {
            let Some((id, folder)) = walk.waiting.pop() else {
                walk.idle += 1;
                walk = self.more.wait(walk).unwrap();
                walk.idle -= 1;
                continue;
            };
            walk.busy += 1;
            drop(walk);
            let turn = self.turns.take();
            let list = (self.list)(folder);
            drop(turn);
            walk = self.walk.lock().unwrap();
            walk.busy -= 1;
            let Some(List { files, folders }) = list else {
                walk.failed = true;
                break;
            };
            walk.files += files.len();
            walk.failed |= walk.files > self.limit;
            let mut places = Vec::with_capacity(folders.len());
            for (before, folder) in folders {
                places.push((before, walk.lists.len()));
                let id = walk.lists.len();
                walk.waiting.push((id, folder));
                walk.lists.push(List::default());
            }
            walk.lists[id] = List {
                files,
                folders: places,
            };
            // This thread takes one of them itself.
            let spare = walk.waiting.len().saturating_sub(1);
            for _ in 0..spare.min(walk.idle) {
                self.more.notify_one();
            }
            while walk.threads < THREADS
                && spare > 4 * walk.threads
                && thread::Builder::new()
                    .spawn_scoped(scope, || self.work(scope))
                    .is_ok()
            {
                walk.threads += 1;
            }
        }
        self.more.notify_all();
    }
}

/// Files in the order of the answer, in groups that one thread reads.
pub(crate) struct Files<T> {
    pub(crate) all: Vec<T>,
    ends: Vec<usize>,
}

/// Two threads in one folder wait for each other, so a group is a folder if it can be.
const GROUP: Range<usize> = 16..128;
/// How far the readers can be ahead of the answer.
pub(crate) const WINDOW: usize = 1024;
/// Answers that wait hold no more than this and one per thread.
const HELD: usize = 2 << 20;

struct Queue<R> {
    next: usize,
    head: usize,
    held: usize,
    threads: usize,
    stopped: bool,
    /// Number of the file, weight and answer. Each stands in the slot after the previous file
    /// with an answer. The files in between have none.
    slots: Vec<Option<(usize, usize, R)>>,
}

impl<R> Queue<R> {
    fn full(&self) -> bool {
        self.next - self.head >= WINDOW || self.held >= HELD
    }
}

impl<T> Files<T> {
    pub(crate) fn new() -> Self {
        Self {
            all: Vec::new(),
            ends: Vec::new(),
        }
    }

    fn end(&mut self) {
        let mut start = self.ends.last().copied().unwrap_or(0);
        while self.all.len() - start > GROUP.end {
            start += GROUP.end;
            self.ends.push(start);
        }
        if self.all.len() - start >= GROUP.start {
            self.ends.push(self.all.len());
        }
    }

    pub(crate) fn push(&mut self, file: T) {
        self.all.push(file);
        self.end();
    }

    /// Adds what is below a folder as one thread would find it that goes into each folder at
    /// once. Several threads list the folders. None when `list` gives up or for too many files.
    pub(crate) fn walk<F: Send>(
        &mut self,
        root: F,
        turns: &Turns,
        limit: usize,
        list: impl Fn(F) -> Option<List<F, T>> + Sync,
    ) -> Option<()>
    where
        T: Send,
    {
        let walker = Walker {
            list,
            turns,
            limit: limit.saturating_sub(self.all.len()),
            walk: Mutex::new(Walk {
                waiting: vec![(0, root)],
                lists: vec![List::default()],
                files: 0,
                busy: 0,
                idle: 0,
                threads: 1,
                failed: false,
            }),
            more: Condvar::new(),
        };
        thread::scope(|scope| walker.work(scope));
        let mut walk = walker.walk.into_inner().unwrap();
        self.all.reserve(walk.files);
        (!walk.failed).then(|| self.gather(&mut walk.lists, 0))
    }

    fn gather(&mut self, lists: &mut [List<usize, T>], id: usize) {
        let List { files, folders } = std::mem::take(&mut lists[id]);
        let mut files = files.into_iter();
        let mut before = 0;
        for (place, id) in folders {
            self.all.extend(files.by_ref().take(place - before));
            self.end();
            before = place;
            self.gather(lists, id);
        }
        self.all.extend(files);
        self.end();
    }

    fn claim(&self, next: usize, head: usize) -> Range<usize> {
        let group = self.ends.partition_point(|&end| end <= next);
        let end = self.ends.get(group).map_or(self.all.len(), |&end| end);
        next..end.min(head + WINDOW)
    }

    /// Reads the files on a few threads and gives the answers in their order. An answer without
    /// weight can be left out, but not the last one. `give` gets None when the next answer takes
    /// a while, so that it can show what it has.
    pub(crate) fn read<R: Send, E>(
        &self,
        turns: &Turns,
        read: impl Fn(&T, &mut Vec<u8>) -> R + Sync,
        weight: impl Fn(&R) -> usize + Sync,
        mut give: impl FnMut(usize, Option<R>) -> ControlFlow<E>,
    ) -> ControlFlow<E>
    where
        T: Sync,
    {
        let count = self.all.len();
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let threads = count.div_ceil(64).min(THREADS).min(cores);
        let mut slots = Vec::new();
        if threads > 1 {
            slots.resize_with(WINDOW, || None);
        }
        let queue = Mutex::new(Queue {
            next: 0,
            head: 0,
            held: 0,
            threads,
            stopped: false,
            slots,
        });
        let (space, ready) = (Condvar::new(), Condvar::new());
        let stop = || {
            let _ = queue.lock().map(|mut q| q.stopped = true);
            space.notify_all();
            ready.notify_one();
        };
        let work = || {
            let _crash = OnCrash(stop);
            let mut buf = Vec::new();
            let mut q = queue.lock().unwrap();
            'groups: loop {
                while !q.stopped && q.next < count && q.full() {
                    turns.pause();
                    q = space.wait(q).unwrap();
                }
                if q.stopped || q.next == count {
                    break;
                }
                let group = self.claim(q.next, q.head);
                let (mut start, end) = (group.start, group.end);
                q.next = end;
                drop(q);
                for i in group {
                    let turn = turns.take();
                    let answer = read(&self.all[i], &mut buf);
                    drop(turn);
                    let size = weight(&answer);
                    if size == 0 && i + 1 < end {
                        continue;
                    }
                    q = queue.lock().unwrap();
                    // The answer that comes next always finds room.
                    while !q.stopped && q.held >= HELD && q.head != start {
                        turns.pause();
                        q = space.wait(q).unwrap();
                    }
                    if q.stopped {
                        break 'groups;
                    }
                    q.held += size;
                    q.slots[start % WINDOW] = Some((i, size, answer));
                    if q.head == start {
                        ready.notify_one();
                    }
                    drop(q);
                    start = i + 1;
                }
                q = queue.lock().unwrap();
            }
            q.threads -= 1;
            if q.threads == 0 {
                turns.pause();
            }
        };
        thread::scope(|scope| {
            let start = |_: &usize| thread::Builder::new().spawn_scoped(scope, work).is_ok();
            let started = if threads > 1 {
                (0..threads).filter(start).count()
            } else {
                0
            };
            if started == 0 {
                // The only thread also writes. It must not keep a turn while nobody reads that.
                turns.pause();
                let mut buf = Vec::new();
                return (self.all.iter().enumerate())
                    .try_for_each(|(i, file)| give(i, Some(read(file, &mut buf))));
            }
            queue.lock().unwrap().threads -= threads - started;
            let mut next = 0;
            let mut give_all = || {
                while next < count {
                    let mut q = queue.lock().unwrap();
                    if q.slots[next % WINDOW].is_none() {
                        drop(q);
                        give(next, None)?;
                        q = queue.lock().unwrap();
                        while q.slots[next % WINDOW].is_none() {
                            assert!(!q.stopped, "a reader has crashed");
                            q = ready.wait(q).unwrap();
                        }
                    }
                    let (i, size, answer) = q.slots[next % WINDOW].take().unwrap();
                    let full = q.full();
                    q.held -= size;
                    next = i + 1;
                    q.head = next;
                    if full {
                        space.notify_all();
                    }
                    drop(q);
                    give(i, Some(answer))?;
                }
                ControlFlow::Continue(())
            };
            let _crash = OnCrash(stop);
            let flow = give_all();
            stop();
            flow
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn place() -> (tempfile::NamedTempFile, &'static str) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let name = file.path().to_str().unwrap().to_owned().leak();
        (file, name)
    }

    fn free(name: &str) -> bool {
        let file = File::open(name).unwrap();
        file.try_lock().is_ok() && file.unlock().is_ok()
    }

    #[test]
    fn a_large_search_keeps_others_out_until_it_pauses() {
        let (_file, name) = place();
        let (large, small) = (Turns::at(name), Turns::at(name));
        for _ in 0..FIRST {
            assert!(large.take().is_none() && small.take().is_none());
        }
        assert!(free(name), "the first files need no turn");
        assert!(large.take().is_none());
        assert!(!free(name));
        large.pause();
        assert!(small.take().is_none());
        assert!(!free(name));
        // The second search waits for the end of the turn, and only as long.
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(PATIENCE / 5);
                small.pause();
            });
            assert!(large.take().is_none());
            // The thread that asked has given the file away with the turn.
            let turn = large.turn.lock().unwrap();
            assert_eq!(Arc::strong_count(turn.place.as_ref().unwrap()), 1);
        });
        let copy = |turn: &Turn| turn.place.as_ref().unwrap().try_clone();
        let copy = copy(&large.turn.lock().unwrap());
        drop(large);
        assert!(free(name), "the end of a search ends its turn");
        drop(copy);
    }

    #[test]
    fn a_stopped_program_holds_a_search_up_once() {
        let (_file, name) = place();
        let stopped = File::open(name).unwrap();
        stopped.lock().unwrap();
        let turns = Turns::at(name);
        for _ in 0..FIRST {
            assert!(turns.take().is_none());
        }
        let start = Instant::now();
        assert!(turns.take().is_some());
        assert!((PATIENCE..PATIENCE * 20).contains(&start.elapsed()));
        let start = Instant::now();
        for _ in 0..1000 {
            assert!(turns.take().is_some(), "one thread at a time goes on");
        }
        assert!(start.elapsed() < PATIENCE);
        // The request that nobody waits for any more must not keep the turn it gets.
        stopped.unlock().unwrap();
        while Arc::strong_count(turns.turn.lock().unwrap().place.as_ref().unwrap()) > 1 {
            thread::yield_now();
        }
        assert!(free(name));
    }

    #[test]
    fn without_a_place_or_work_in_the_kernel_there_are_no_turns() {
        let turns = Turns::at("/no/such/file");
        assert!((0..10_000).all(|_| turns.take().is_none()));
        // As on a slow disk: time passes, but not in the kernel. Another test can be there.
        let (_file, name) = place();
        let gave_up = (0..50).any(|_| {
            let turns = Turns::at(name);
            assert!((0..=FIRST).all(|_| turns.take().is_none()));
            assert!(!free(name));
            thread::sleep(TURN * 5);
            assert!((0..10_000).all(|_| turns.take().is_none()));
            free(name)
        });
        assert!(gave_up);
    }

    /// The folders of a tree by number. What they hold is a file or a later folder.
    type Tree = Vec<Vec<Result<usize, usize>>>;

    fn tree(pick: &mut impl FnMut(usize) -> usize) -> Tree {
        let mut tree: Tree = vec![Vec::new(); 1 + pick(200)];
        for id in 1..tree.len() {
            let above = if pick(3) == 0 { 0 } else { pick(id) };
            tree[above].push(Err(id));
        }
        for file in 0..pick(3000) {
            let id = pick(tree.len());
            let at = pick(tree[id].len() + 1);
            tree[id].insert(at, Ok(file));
        }
        tree
    }

    fn list(entries: &[Result<usize, usize>]) -> List<usize, usize> {
        let mut list = List::default();
        for entry in entries {
            match *entry {
                Ok(file) => list.files.push(file),
                Err(folder) => list.folders.push((list.files.len(), folder)),
            }
        }
        list
    }

    fn one_by_one(tree: &Tree, id: usize, files: &mut Vec<usize>) {
        for entry in &tree[id] {
            match *entry {
                Ok(file) => files.push(file),
                Err(folder) => one_by_one(tree, folder, files),
            }
        }
    }

    #[test]
    fn answers_come_in_the_order_of_one_thread() {
        let mut seed = 11u64;
        let mut pick = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let turns = Turns::at("/no/such/file");
        for _ in 0..60 {
            let tree = tree(&mut pick);
            let mut want = vec![usize::MAX];
            one_by_one(&tree, 0, &mut want);
            let mut files = Files::new();
            files.push(usize::MAX);
            let limit = want.len();
            let walk = |files: &mut Files<usize>, limit| {
                files.walk(0, &turns, limit, |id: usize| Some(list(&tree[id])))
            };
            walk(&mut files, limit).unwrap();
            assert_eq!(files.all, want);
            if limit > 1 {
                assert!(walk(&mut Files::new(), limit - 2).is_none(), "too many");
            }
            let bad = pick(tree.len());
            let bad = |id: usize| (id != bad).then(|| list(&tree[id]));
            assert!(Files::new().walk(0, &turns, limit, bad).is_none());

            // One file in some has an answer. A few are so large that the others wait.
            let every = 1 + pick(40);
            let weight = |file: &usize| match file % every {
                0 if file.is_multiple_of(50) => HELD,
                0 => 1 + file % 100,
                _ => 0,
            };
            let held = AtomicIsize::new(0);
            let end = pick(2 * want.len());
            let mut next = 0;
            let done = files.read(
                &turns,
                |&file, _| {
                    let before = held.fetch_add(weight(&file) as isize, Ordering::Relaxed);
                    assert!(before <= ((3 + THREADS) * HELD) as isize);
                    file
                },
                weight,
                |i, file| {
                    let Some(file) = file else {
                        return ControlFlow::Continue(());
                    };
                    assert_eq!(file, want[i]);
                    assert!(i >= next && want[next..i].iter().all(|file| weight(file) == 0));
                    held.fetch_sub(weight(&file) as isize, Ordering::Relaxed);
                    next = i + 1;
                    if next > end {
                        ControlFlow::Break(next)
                    } else {
                        ControlFlow::Continue(())
                    }
                },
            );
            match done {
                ControlFlow::Continue(()) => assert_eq!(next, want.len()),
                ControlFlow::Break(last) => assert!(last > end),
            }
        }
    }

    /// Tells whether this ends with a crash of its own thread. A frozen one fails the test.
    pub(crate) fn crashes(what: impl FnOnce() + Send + 'static) -> bool {
        let (tell, told) = mpsc::channel();
        thread::spawn(move || {
            what();
            let _ = tell.send(());
        });
        match told.recv_timeout(Duration::from_secs(10)) {
            Ok(()) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the others wait for ever"),
        }
    }

    #[test]
    fn a_crash_of_one_thread_ends_the_others() {
        let list = |id: usize| {
            assert_ne!(id, 700, "as intended");
            let folders = [2 * id + 1, 2 * id + 2].map(|id| (0, id));
            Some(List {
                files: vec![id],
                folders: folders.into_iter().filter(|&(_, id)| id < 1000).collect(),
            })
        };
        let walk = move || {
            let _ = Files::new().walk(0, &Turns::at("/no/such/file"), 5000, list);
        };
        let read = |reader: bool| {
            move || {
                let mut files = Files::new();
                (0..4000).for_each(|file| files.push(file));
                let read = |&file: &usize, _: &mut Vec<u8>| {
                    assert!(!reader || file != 700, "as intended");
                };
                let give = |file, _| {
                    assert!(reader || file != 700, "as intended");
                    ControlFlow::<()>::Continue(())
                };
                let _ = files.read(&Turns::at("/no/such/file"), read, |()| 1, give);
            }
        };
        assert!(crashes(walk) && crashes(read(true)) && crashes(read(false)));
    }

    #[test]
    fn a_group_is_a_folder_if_it_can_be() {
        let mut files = Files::new();
        let sizes = [3, 40, 300, 5, 5];
        let list = |id: usize| {
            Some(List {
                files: vec![id; sizes[id]],
                folders: (id == 0)
                    .then(|| (1..5).map(|id| (3, id)))
                    .into_iter()
                    .flatten()
                    .collect(),
            })
        };
        files
            .walk(0, &Turns::at("/no/such/file"), 1000, list)
            .unwrap();
        let mut groups = Vec::new();
        let mut next = 0;
        while next < files.all.len() {
            let group = files.claim(next, next);
            next = group.end;
            groups.push(group.len());
        }
        assert_eq!(groups, [43, 128, 128, 44, 10]);
        assert_eq!(files.claim(43, 0), 43..171);
        assert_eq!(files.claim(171, 0).end, 299.min(WINDOW));
    }
}
