//! Many files on a few threads, in turns with other programs that do the same.
//!
//! The kernel checks for the whole machine one after another who may open a file. Threads and
//! programs that ask at the same time wait for each other, and that costs more than the check:
//! 30 searches at once take three times as long as the same searches in turns. Next to programs
//! that take no turns it is the other way round, so a search looks how fast it gets on. There
//! every thread gets the same share, so a search has more of them there.
use std::{
    collections::VecDeque,
    fs::{File, TryLockError},
    ops::{ControlFlow, Range},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, Scope},
    time::{Duration, Instant},
};

/// More threads than this make a search slower.
pub(crate) const THREADS: usize = 4;
/// Next to programs that take no turns ripgrep has 12 threads. A search has so many more there.
const MORE: usize = 20;
/// Such files are left to the usual threads, because each one needs memory for a whole file.
const HUGE: usize = 4 << 20;
/// A file with less than this comes with one read, as it was at one moment.
pub(crate) const SMALL: usize = 64 << 10;

/// So many files come before the first turn. A small search never waits for a large one.
const FIRST: isize = 32;
/// Files between two looks at the clock.
const STEP: isize = 64;
const TURN: Duration = Duration::from_millis(4);
/// A small file takes 16 to 29 µs in a turn, and 150 to 215 next to eight programs that open files
/// without turns.
const SLOW: Duration = Duration::from_micros(100);
/// A single slow turn can have waited for a processor. So many one after another did not, and
/// neither did one that took this many times as long. Each turn costs 20 ms next to a crowd, so a
/// search must not need many of them to see it.
const CROWD: u32 = 2;
const FAR: u32 = 2;
/// Searches that start together are in each other's way for so long.
const SETTLED: Duration = Duration::from_millis(25);
/// Files between two tries to take turns again, and the time until all are back in the line.
const WITHOUT: isize = 4096;
/// Files between two looks at their size.
const LOOK: isize = 512;
const BACK: Duration = Duration::from_millis(30);
/// A stopped program keeps its turn. Nobody waits longer than this for it.
const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 500 });
/// Every Mac has these files, everybody can read them and nobody else locks them.
static PLACES: Places = [
    Place::at("/usr/bin/grep"),
    Place::at("/usr/bin/sed"),
    Place::at("/usr/bin/awk"),
    Place::at("/usr/bin/tr"),
    Place::at("/usr/bin/uniq"),
];
/// A search has this place while it knows that turns do not help. Then nobody waits for one.
const MARK: usize = 4;

type Places = [Place; MARK + 1];

pub(crate) struct Place {
    path: &'static str,
    /// Requests that nobody waits for any more. While there is one, a stopped program is there.
    late: AtomicIsize,
}

impl Place {
    const fn at(path: &'static str) -> Self {
        Self {
            path,
            late: AtomicIsize::new(0),
        }
    }
}

#[derive(Default)]
pub(crate) struct Turn {
    files: [Option<Arc<File>>; MARK + 1],
    /// The place, the start of the turn, the work until then and the files opened since. None
    /// between two turns.
    since: Option<(usize, Instant, Work, u32)>,
    /// From then on a slow turn counts.
    settled: Option<Instant>,
    /// How many places its files are for.
    count: u32,
    /// So many slow turns came one after another.
    slow: u32,
    marked: bool,
    /// This search has more threads.
    wide: bool,
    /// So many more files come one at a time.
    single: isize,
    /// So many more files come before the next try to take turns.
    out: isize,
}

impl Turn {
    fn file(&mut self, places: &'static Places, i: usize) -> Option<&Arc<File>> {
        let file = &mut self.files[i];
        if file.is_none() {
            *file = File::open(places[i].path).ok().map(Arc::new);
        }
        file.as_ref()
    }

    /// How many files may be opened before the next look. None if one thread at a time goes on.
    /// So many places are open to a search with files of this `size`: the time to read a larger
    /// one is not spent in the queue.
    fn next(&mut self, places: &'static Places, size: impl FnOnce() -> usize) -> Option<isize> {
        const ALL: isize = isize::MAX / 2;
        if self.out > 0 {
            self.count = at_once(size());
            return self.without();
        }
        let settled = *self.settled.get_or_insert_with(|| Instant::now() + SETTLED);
        if let Some((_, start, before, files)) = &mut self.since {
            *files += STEP as u32;
            let (time, files) = (start.elapsed(), *files);
            if time < TURN {
                return Some(STEP);
            }
            let now = work();
            let kernel = now.kernel.saturating_sub(before.kernel);
            let user = now.user.saturating_sub(before.user);
            // The time went to a slow disk or a hard pattern. Turns do not help there.
            if kernel < time / 2 {
                self.end();
                return Some(ALL);
            }
            // Others open files without turns. Who stands in a line gets less than its share.
            let counts = user < kernel && Instant::now() > settled;
            let time = if counts { time } else { Duration::ZERO };
            if self.crowd(time, SLOW * files * self.count) {
                // The mark comes first, so that the next search in the line sees it.
                let mark = self.file(places, MARK);
                let marked = mark.is_some_and(|file| file.try_lock().is_ok());
                self.end();
                self.marked = marked;
                return self.without();
            }
            self.end();
            // The next program needs a moment to come.
            thread::sleep(Duration::from_micros(20));
        }
        if self.end() {
            self.settled = Some(Instant::now() + BACK);
        }
        self.count = at_once(size());
        if self.crowded(places) {
            return self.without();
        }
        let count = self.count as usize;
        let first = std::process::id() as usize % count;
        let all = (first..count).chain(0..first);
        let all: Vec<_> = all.filter(|&i| self.file(places, i).is_some()).collect();
        let Some(&own) = all.first() else {
            return Some(ALL);
        };
        let file = |i: usize| self.files[i].as_ref().unwrap();
        let free = all.into_iter().find(|&i| file(i).try_lock().is_ok());
        let queued = free.is_none();
        if queued && !wait(file(own), &places[own].late) {
            return None;
        }
        let place = free.unwrap_or(own);
        if queued && self.crowded(places) {
            let _ = self.files[place].as_ref().map(|file| file.unlock());
            return self.without();
        }
        self.since = Some((place, Instant::now(), work(), 0));
        Some(STEP)
    }

    /// Whether a turn of this length was one among programs that open files without turns.
    fn crowd(&mut self, time: Duration, share: Duration) -> bool {
        self.slow = if time > share { self.slow + 1 } else { 0 };
        self.slow >= CROWD || time > share * FAR
    }

    /// Goes on without turns and with more threads. They help to open files, not to read large ones.
    fn without(&mut self) -> Option<isize> {
        if self.out == 0 {
            self.out = WITHOUT;
        }
        self.out -= LOOK;
        self.wide = self.count == 1;
        Some(LOOK)
    }

    /// Another search has the mark.
    fn crowded(&mut self, places: &'static Places) -> bool {
        let Some(mark) = self.file(places, MARK) else {
            return false;
        };
        match mark.try_lock_shared() {
            Ok(()) => mark.unlock().is_err(),
            Err(err) => matches!(err, TryLockError::WouldBlock),
        }
    }

    /// Gives back what this search has. False if it had nothing.
    fn end(&mut self) -> bool {
        self.out = 0;
        let place = self.since.take().map(|(i, ..)| i);
        let mark = std::mem::take(&mut self.marked).then_some(MARK);
        for i in [place, mark].into_iter().flatten() {
            let _ = self.files[i].as_ref().map(|file| file.unlock());
        }
        std::mem::take(&mut self.wide) || place.or(mark).is_some()
    }
}

/// So many searches with files of this size go on at the same time.
fn at_once(size: usize) -> u32 {
    match size {
        0..80_000 => 1,
        80_000..700_000 => 2,
        _ => 4,
    }
}

/// The time that this program has worked.
#[derive(Clone, Copy)]
struct Work {
    kernel: Duration,
    user: Duration,
}

fn work() -> Work {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage fills the value for the calling process.
    let usage = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init()
    };
    let time = |time: libc::timeval| Duration::new(time.tv_sec as u64, time.tv_usec as u32 * 1000);
    Work {
        kernel: time(usage.ru_stime),
        user: time(usage.ru_utime),
    }
}

pub(crate) struct Turns {
    left: AtomicIsize,
    places: &'static Places,
    turn: Mutex<Turn>,
    /// Threads that open files.
    busy: AtomicUsize,
    /// Number and size of the files since the last turn.
    read: [AtomicUsize; 2],
    more: AtomicUsize,
}

impl Turns {
    pub(crate) fn new() -> Self {
        #[cfg(test)]
        if let Some(places) = tests::OWN.get() {
            return Self::at(places);
        }
        Self::at(&PLACES)
    }

    pub(crate) fn at(places: &'static Places) -> Self {
        Self {
            left: FIRST.into(),
            places,
            turn: Mutex::default(),
            busy: AtomicUsize::new(0),
            read: Default::default(),
            more: AtomicUsize::new(0),
        }
    }

    /// So many threads more than usual can open files now.
    pub(crate) fn more(&self) -> usize {
        self.more.load(Ordering::Relaxed)
    }

    fn set(&self, turn: &Turn) {
        let more = if turn.wide { MORE } else { 0 };
        self.more.store(more, Ordering::Relaxed);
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
        if turn.single > 0 {
            turn.single -= 1;
            return Some(turn);
        }
        let size = || {
            let [count, size] = &self.read;
            let count = count.swap(0, Ordering::Relaxed);
            size.swap(0, Ordering::Relaxed) / count.max(1)
        };
        let next = turn.next(self.places, size);
        self.set(&turn);
        if let Some(left) = next {
            self.left.store(left - 1, Ordering::Relaxed);
            return None;
        }
        turn.single = STEP - 1;
        Some(turn)
    }

    /// What this turn was for is known without opening it.
    #[allow(dead_code)] // Only a batch of the standalone command has such files.
    pub(crate) fn unused(&self) {
        self.left.fetch_add(1, Ordering::Relaxed);
    }

    /// Comes after a file was read.
    pub(crate) fn note(&self, size: usize) {
        self.read[0].fetch_add(1, Ordering::Relaxed);
        self.read[1].fetch_add(size, Ordering::Relaxed);
        if size > HUGE {
            self.more.store(0, Ordering::Relaxed);
        }
    }

    /// Nothing is opened for a while.
    pub(crate) fn pause(&self) {
        // Whoever has this lock is about to take a turn or did not get one.
        if let Ok(mut turn) = self.turn.try_lock()
            && turn.end()
        {
            self.set(&turn);
            self.left.store(0, Ordering::Relaxed);
        }
    }

    /// This thread opens files until `leave`. The last one that leaves ends the turn.
    pub(crate) fn enter(&self) {
        self.busy.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn leave(&self) {
        if self.busy.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.pause();
        }
    }

    /// The time goes to a hard pattern, so turns do not help any more.
    pub(crate) fn over(&self) {
        // While the files come one at a time this thread has the lock itself.
        if let Ok(mut turn) = self.turn.try_lock() {
            turn.end();
            self.set(&turn);
            self.left.store(isize::MAX / 2, Ordering::Relaxed);
        }
    }

    /// This thread opens nothing until the answer is dropped.
    pub(crate) fn away(&self) -> Away<'_> {
        self.leave();
        Away(self)
    }
}

pub(crate) struct Away<'a>(&'a Turns);

impl Drop for Away<'_> {
    fn drop(&mut self) {
        self.0.enter();
    }
}

/// A program that starts at this moment has a copy of the file. So closing it is not enough.
impl Drop for Turns {
    fn drop(&mut self) {
        self.pause();
    }
}

/// Asks in a thread of its own, because nobody can ask for a lock with a time limit. That
/// thread and its open file stay as long as the lock does not come, so the next search of this
/// program neither asks nor waits.
fn wait(place: &Arc<File>, late: &'static AtomicIsize) -> bool {
    if late.load(Ordering::Relaxed) > 0 || !stays() {
        return false;
    }
    let (tell, told) = mpsc::sync_channel(0);
    let place = place.clone();
    let ask = move || {
        let kept = match place.lock() {
            Ok(()) => tell.send(place).err(),
            Err(_) => Some(mpsc::SendError(place)),
        };
        // Nobody listens any more. The turn ends with its last owner, so this thread gives the
        // file away.
        if let Some(mpsc::SendError(place)) = kept {
            let _ = place.unlock();
            late.fetch_sub(1, Ordering::Relaxed);
        }
    };
    let asked = thread::Builder::new().stack_size(64 << 10).spawn(ask);
    if asked.is_err() {
        return false;
    }
    let came = told.recv_timeout(PATIENCE).is_ok();
    if !came {
        late.fetch_add(1, Ordering::Relaxed);
    }
    came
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

/// The threads that read. There are more of them while `turns` allows it.
struct Crew<'a> {
    turns: &'a Turns,
    usual: usize,
    now: AtomicUsize,
}

impl Crew<'_> {
    /// The one who gives the answers starts more threads as soon as that helps.
    fn turn<T>(&self, giver: &Condvar, queue: &Mutex<T>) -> Option<MutexGuard<'_, Turn>> {
        let before = self.turns.more();
        let turn = self.turns.take();
        if self.turns.more() > before {
            // Whoever has just looked for more threads waits by now.
            drop(queue.lock());
            giver.notify_one();
        }
        turn
    }

    fn grow(&self, start: impl Fn() -> bool) {
        while self.turns.more() > 0
            && self.now.load(Ordering::Relaxed) < self.usual + self.turns.more()
            && start()
        {
            self.now.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether the thread that asks is one too many.
    fn leaves(&self) -> bool {
        let less = |now| (now > self.usual + self.turns.more()).then(|| now - 1);
        let order = Ordering::Relaxed;
        self.now.try_update(order, order, less).is_ok()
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
    stopped: bool,
    /// Number of the file, weight and answer. Each stands in the slot after the previous file
    /// with an answer. The files in between have none.
    slots: Vec<Option<(usize, usize, R)>>,
}

impl<R> Queue<R> {
    fn full(&self) -> bool {
        self.next - self.head >= WINDOW || self.held >= HELD
    }

    /// Passes over files without an answer, so that nobody has to come for them.
    fn skip(&mut self) {
        while let Some(&(i, 0, _)) = self.slots[self.head % WINDOW].as_ref() {
            self.slots[self.head % WINDOW] = None;
            self.head = i + 1;
        }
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
            stopped: false,
            slots,
        });
        let (space, ready) = (Condvar::new(), Condvar::new());
        let crew = Crew {
            turns,
            usual: threads,
            now: threads.into(),
        };
        let stop = || {
            let _ = queue.lock().map(|mut q| q.stopped = true);
            space.notify_all();
            ready.notify_one();
        };
        let work = || {
            let _crash = OnCrash(stop);
            let mut buf = Vec::new();
            turns.enter();
            let mut q = queue.lock().unwrap();
            'groups: loop {
                while !q.stopped && q.next < count && q.full() {
                    let _away = turns.away();
                    q = space.wait(q).unwrap();
                }
                if q.stopped || q.next == count || crew.leaves() {
                    break;
                }
                let group = self.claim(q.next, q.head);
                let (mut start, end) = (group.start, group.end);
                q.next = end;
                drop(q);
                for i in group {
                    let turn = crew.turn(&ready, &queue);
                    let answer = read(&self.all[i], &mut buf);
                    drop(turn);
                    let size = weight(&answer);
                    if size == 0 && i + 1 < end {
                        continue;
                    }
                    q = queue.lock().unwrap();
                    // The answer that comes next always finds room.
                    while !q.stopped && q.held >= HELD && q.head != start {
                        let _away = turns.away();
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
            turns.leave();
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
                            crew.grow(|| start(&0));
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

/// A piece of an answer that is still to come.
pub(crate) enum Part<F, T> {
    Files(Vec<T>),
    Folder(F),
    /// The thread with this number lists the folder.
    Busy(usize),
}

/// While a folder takes long, others list no more than so many files after it.
const AHEAD: usize = 4096;

/// A search that reads its first files while there are still folders to list.
struct Stream<F, T, R> {
    /// The next files, in groups.
    files: VecDeque<Vec<T>>,
    /// What comes after them, the next one last.
    rest: Vec<Part<F, T>>,
    /// Folders that a thread got.
    lists: usize,
    queue: Queue<(T, R)>,
}

impl<F, T, R> Stream<F, T, R> {
    /// The next files for one thread.
    fn claim(&mut self) -> Option<Vec<T>> {
        if self.queue.full() {
            return None;
        }
        let mut group = self.files.pop_front()?;
        while group.len() < GROUP.start
            && let Some(more) = self.files.pop_front()
        {
            group.extend(more);
        }
        let most = GROUP.end.min(self.queue.head + WINDOW - self.queue.next);
        if group.len() > most {
            self.files.push_front(group.split_off(most));
        }
        self.queue.next += group.len();
        Some(group)
    }

    /// The first folder in the order of the answer, because the files after it wait for it.
    fn take(&mut self) -> Option<(usize, F)> {
        let next = |part: &Part<F, T>| matches!(part, Part::Folder(_));
        let at = self.rest.iter().rposition(next)?;
        let ahead = self.rest[at + 1..].iter().map(|part| match part {
            Part::Files(files) => files.len(),
            _ => 1,
        });
        if ahead.sum::<usize>() > AHEAD {
            return None;
        }
        self.lists += 1;
        match std::mem::replace(&mut self.rest[at], Part::Busy(self.lists)) {
            Part::Folder(folder) => Some((self.lists, folder)),
            _ => None,
        }
    }

    /// What a folder holds takes its place.
    fn put(&mut self, id: usize, list: List<F, T>) {
        let List { mut files, folders } = list;
        let own = |part: &Part<F, T>| matches!(part, Part::Busy(busy) if *busy == id);
        let at = self.rest.iter().rposition(own).unwrap();
        let mut parts = Vec::with_capacity(2 * folders.len() + 1);
        for (before, folder) in folders.into_iter().rev() {
            if before < files.len() {
                parts.push(Part::Files(files.split_off(before)));
            }
            parts.push(Part::Folder(folder));
        }
        if !files.is_empty() {
            parts.push(Part::Files(files));
        }
        self.rest.splice(at..=at, parts);
        self.gather();
    }

    /// Takes over the files that no folder comes before.
    fn gather(&mut self) {
        let next = |part: &mut Part<F, T>| matches!(part, Part::Files(_));
        while let Some(Part::Files(files)) = self.rest.pop_if(next) {
            let mut files = files.into_iter();
            while files.len() > 0 {
                self.files
                    .push_back(files.by_ref().take(GROUP.end).collect());
            }
        }
    }

    /// Nothing is left to list or to read.
    fn over(&self) -> bool {
        self.files.is_empty() && self.rest.is_empty()
    }

    /// The next answer is there, or no more will come.
    fn ready(&self) -> bool {
        let Queue { next, head, .. } = self.queue;
        self.queue.slots[head % WINDOW].is_some() || head == next && self.over()
    }

    /// Whoever waits for room can go on. For a little of it four threads would wake up each time.
    fn room(&self) -> bool {
        let Queue {
            next, head, held, ..
        } = self.queue;
        !self.ready() || next - head <= WINDOW / 2 && held <= HELD / 2
    }
}

/// Lists folders and reads their files at the same time on a few threads. The answers come in the
/// order of one thread that goes into each folder at once, the first ones early. Those without
/// weight can be left out. `give` gets None when the next answer takes a while. When it has
/// enough, little was listed for nothing.
pub(crate) fn stream<F: Send, T: Send, R: Send, E>(
    rest: Vec<Part<F, T>>,
    turns: &Turns,
    list: impl Fn(F) -> List<F, T> + Sync,
    read: impl Fn(&T, &mut Vec<u8>) -> R + Sync,
    weight: impl Fn(&R) -> usize + Sync,
    mut give: impl FnMut(Option<(T, R)>) -> ControlFlow<E>,
) -> ControlFlow<E> {
    let list = |folder| {
        let _turn = turns.take();
        list(folder)
    };
    let mut all = Stream {
        files: VecDeque::new(),
        rest,
        lists: 0,
        queue: Queue {
            next: 0,
            head: 0,
            held: 0,
            stopped: false,
            slots: Vec::new(),
        },
    };
    all.gather();
    // A small search needs no other thread.
    let known = |all: &Stream<F, T, R>| all.files.iter().map(Vec::len).sum::<usize>();
    while all.rest.len() <= 8
        && known(&all) <= 64
        && let Some((id, folder)) = all.take()
    {
        all.put(id, list(folder));
    }
    let cores = thread::available_parallelism().map_or(1, usize::from);
    let threads = match all.rest.is_empty() {
        true => known(&all).div_ceil(64).min(THREADS).min(cores),
        false => THREADS.min(cores),
    };
    if threads > 1 {
        all.queue.slots.resize_with(WINDOW, || None);
    }
    let all = Mutex::new(all);
    // Something to do, room for its answer, the next answer.
    let (more, space, ready) = (Condvar::new(), Condvar::new(), Condvar::new());
    let crew = Crew {
        turns,
        usual: threads,
        now: threads.into(),
    };
    // Spares the rest of a group.
    let enough = AtomicBool::new(false);
    let stop = || {
        enough.store(true, Ordering::Relaxed);
        let _ = all.lock().map(|mut all| all.queue.stopped = true);
        more.notify_all();
        space.notify_all();
        ready.notify_one();
    };
    let work = || {
        let _crash = OnCrash(stop);
        let mut buf = Vec::new();
        turns.enter();
        let mut now = all.lock().unwrap();
        while !now.queue.stopped && !crew.leaves() {
            if let Some(group) = now.claim() {
                let end = now.queue.next;
                let mut start = end - group.len();
                drop(now);
                for (i, file) in (start..).zip(group) {
                    if enough.load(Ordering::Relaxed) {
                        break;
                    }
                    let turn = crew.turn(&ready, &all);
                    let answer = read(&file, &mut buf);
                    drop(turn);
                    let size = weight(&answer);
                    if size == 0 && i + 1 < end {
                        continue;
                    }
                    let mut now = all.lock().unwrap();
                    // The answer that comes next always finds room.
                    while !now.queue.stopped && now.queue.held >= HELD && now.queue.head != start {
                        let _away = turns.away();
                        now = space.wait(now).unwrap();
                    }
                    if now.queue.stopped {
                        break;
                    }
                    now.queue.held += size;
                    now.queue.slots[start % WINDOW] = Some((i, size, (file, answer)));
                    now.queue.skip();
                    if now.room() {
                        space.notify_all();
                    }
                    if now.ready() {
                        ready.notify_one();
                    }
                    start = i + 1;
                }
                now = all.lock().unwrap();
            } else if !now.queue.full()
                && let Some((id, folder)) = now.take()
            {
                drop(now);
                let found = list(folder);
                now = all.lock().unwrap();
                now.put(id, found);
                more.notify_all();
                if now.ready() {
                    ready.notify_one();
                }
            } else if now.over() {
                break;
            } else {
                let _away = turns.away();
                let what = if now.queue.full() { &space } else { &more };
                now = what.wait(now).unwrap();
            }
        }
        drop(now);
        turns.leave();
    };
    thread::scope(|scope| {
        let start = |_: &usize| thread::Builder::new().spawn_scoped(scope, work).is_ok();
        if threads <= 1 || (0..threads).filter(start).count() == 0 {
            // The only thread also writes. It must not keep a turn while nobody reads that.
            turns.pause();
            let mut now = all.lock().unwrap();
            let mut buf = Vec::new();
            loop {
                if let Some(group) = now.files.pop_front() {
                    for file in group {
                        let answer = read(&file, &mut buf);
                        give(Some((file, answer)))?;
                    }
                } else if let Some((id, folder)) = now.take() {
                    now.put(id, list(folder));
                    turns.pause();
                } else {
                    return ControlFlow::Continue(());
                }
            }
        }
        let mut give_all = || {
            let mut now = all.lock().unwrap();
            loop {
                if !now.ready() {
                    drop(now);
                    give(None)?;
                    now = all.lock().unwrap();
                    while !now.ready() {
                        assert!(!now.queue.stopped, "a reader has crashed");
                        crew.grow(|| start(&0));
                        now = ready.wait(now).unwrap();
                    }
                }
                let head = now.queue.head;
                let Some((i, size, answer)) = now.queue.slots[head % WINDOW].take() else {
                    return ControlFlow::Continue(());
                };
                // A pipe can block the writer. Leave the empty slot at the head
                // until delivery so readers cannot skip misses past the window.
                drop(now);
                give(Some(answer))?;
                now = all.lock().unwrap();
                now.queue.held -= size;
                now.queue.head = i + 1;
                now.queue.skip();
                if now.room() {
                    space.notify_all();
                }
            }
        };
        let _crash = OnCrash(stop);
        let flow = give_all();
        stop();
        flow
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// The places of a test for the searches that its thread starts.
        pub(crate) static OWN: std::cell::Cell<Option<&'static Places>> = const { std::cell::Cell::new(None) };
    }

    /// Places of its own for each test.
    pub(crate) fn places() -> (tempfile::TempDir, &'static Places) {
        let dir = tempfile::tempdir().unwrap();
        let places = ["a", "b", "c", "d", "mark"].map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, "").unwrap();
            Place::at(path.to_str().unwrap().to_owned().leak())
        });
        (dir, Box::leak(Box::new(places)))
    }

    fn nowhere() -> Turns {
        static NOWHERE: Places = [const { Place::at("/no/such/file") }; MARK + 1];
        Turns::at(&NOWHERE)
    }

    pub(crate) fn free(places: &Places) -> bool {
        places.iter().all(|place| {
            let file = File::open(place.path).unwrap();
            file.try_lock().is_ok() && file.unlock().is_ok()
        })
    }

    /// Soon, because another thread can be on its way.
    pub(crate) fn soon(mut test: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !test() {
            if start.elapsed() > Duration::from_secs(5) {
                return false;
            }
            thread::yield_now();
        }
        true
    }

    /// This process has spent some time in the kernel, so that a slow turn can be made up.
    fn has_worked() {
        while work().kernel < TURN * 25 {
            let _ = File::open("/");
        }
    }

    /// The present turn has lasted for very long, all of it in the kernel, as next to programs that
    /// open files without turns.
    fn slow(turns: &Turns) {
        has_worked();
        let mut turn = turns.turn.lock().unwrap();
        let (place, ..) = turn.since.unwrap();
        let before = Work {
            kernel: Duration::ZERO,
            user: work().user,
        };
        turn.since = Some((place, Instant::now() - TURN * 16, before, 0));
        turn.settled = Some(Instant::now());
        turns.left.store(0, Ordering::Relaxed);
    }

    /// Somebody else knows that turns do not help, as long as this file is open.
    pub(crate) fn mark(places: &Places) -> File {
        let file = File::open(places[MARK].path).unwrap();
        file.lock().unwrap();
        file
    }

    fn taken(places: &Places, i: usize) -> bool {
        let file = File::open(places[i].path).unwrap();
        let taken = file.try_lock().is_err();
        file.unlock().unwrap();
        taken
    }

    /// Between other programs a search gave up its turns after a single slow one, and went on with
    /// one thread. Ten searches took 3.0 s then, and 2.3 s now.
    #[test]
    fn one_slow_turn_is_no_crowd() {
        let ms = Duration::from_millis;
        let mut turn = Turn::default();
        for (time, crowd) in [
            (11, false),
            (10, false),
            (11, false),
            (11, true),
            (11, true),
            (0, false),
            (20, false),
            (0, false),
            (21, true),
        ] {
            assert_eq!(turn.crowd(ms(time), ms(10)), crowd, "{time}");
        }
    }

    /// 1000 small files took 4.1 s with turns next to eight such programs, and 0.9 s without.
    #[test]
    fn nobody_waits_next_to_programs_without_turns() {
        has_worked();
        let (_dir, places) = places();
        let start = || {
            let turns = Turns::at(places);
            assert!((0..=FIRST).all(|_| turns.take().is_none()));
            turns
        };
        // A Mac with much work can be too slow for this once, but not each time.
        assert!(soon(|| {
            let (first, second) = (start(), Turns::at(places));
            assert!((0..FIRST).all(|_| second.take().is_none()));
            thread::scope(|scope| {
                let next = scope.spawn(|| (0..WITHOUT).all(|_| second.take().is_none()));
                thread::sleep(PATIENCE / 5);
                slow(&first);
                assert!((0..WITHOUT).all(|_| first.take().is_none()));
                next.join().unwrap() && !taken(places, 0)
            })
        }));
        let first = start();
        slow(&first);
        assert!((0..WITHOUT).all(|_| first.take().is_none()));
        let third = start();
        assert!((1..WITHOUT).all(|_| third.take().is_none()));
        assert!(!taken(places, 0) && taken(places, MARK));
        // The first one tries again after some files, and with its mark gone the others do, too.
        // They come back one after another, so for a while a slow turn does not count.
        let old = Instant::now() - SETTLED * 10;
        first.turn.lock().unwrap().settled = Some(old);
        assert!(first.take().is_none());
        assert!(taken(places, 0) && !taken(places, MARK));
        let settled = first.turn.lock().unwrap().settled.unwrap();
        assert!((old + SETTLED..=Instant::now() + BACK).contains(&settled));
        first.pause();
        assert!(third.take().is_none());
        assert!(taken(places, 0), "there are turns again");
    }

    /// Threads wait here until so many of them have come.
    pub(crate) struct Meeting(AtomicUsize);

    impl Meeting {
        pub(crate) const fn new() -> Self {
            Self(AtomicUsize::new(0))
        }

        pub(crate) fn begun(&self) -> bool {
            self.0.load(Ordering::Relaxed) > 0
        }

        pub(crate) fn come(&self, count: usize) {
            self.0.fetch_add(1, Ordering::Relaxed);
            let here = || self.0.load(Ordering::Relaxed);
            assert!(soon(|| here() >= count), "{} of {count}", here());
        }
    }

    /// Next to four ripgreps in a loop a search took 1.6 s with four threads, and 0.7 s before
    /// there were turns. With places for three, most of ten searches still had four.
    #[test]
    fn every_search_has_more_threads_next_to_programs_without_turns() {
        has_worked();
        let (_dir, places) = places();
        let first = Turns::at(places);
        assert!((0..=FIRST).all(|_| first.take().is_none()));
        assert_eq!(first.more(), 0);
        slow(&first);
        assert!(first.take().is_none());
        assert_eq!(first.more(), MORE);
        // To read large files they would only need memory.
        let large = Turns::at(places);
        large.note(1 << 20);
        assert!((0..=FIRST).all(|_| large.take().is_none()));
        assert_eq!(large.more(), 0);
        // The others see the mark.
        let others: Vec<_> = (0..4).map(|_| Turns::at(places)).collect();
        for turns in &others {
            assert!((0..=FIRST).all(|_| turns.take().is_none()));
        }
        let more = |all: &[Turns]| all.iter().filter(|turns| turns.more() > 0).count();
        assert_eq!(more(&others), 4);
        others[0].note(HUGE + 1);
        assert_eq!(more(&others), 3);
        // Whoever opens nothing needs no more threads.
        first.pause();
        others.iter().for_each(Turns::pause);
        assert_eq!(more(&others), 0);
        assert!(first.more() == 0 && free(places));
        // With the crowd gone there are turns and the usual threads again.
        assert!(first.take().is_none());
        assert!(first.more() == 0 && taken(places, 0));
    }

    #[test]
    fn more_threads_come_next_to_a_crowd_and_leave_with_it() {
        const FILES: usize = 3000;
        for listed in [true, false] {
            let (_dir, places) = places();
            let (turns, mut mark) = (Turns::at(places), Some(mark(places)));
            let (meeting, last) = (Meeting::new(), Mutex::new(std::collections::HashSet::new()));
            let read = |&file: &usize, _: &mut Vec<u8>| {
                // The first answer comes last, so nothing but the crowd calls for more threads.
                if file == 0 || turns.more() > 0 {
                    meeting.come(THREADS * 3);
                }
                // No more looks at the clock. On a busy Mac they would find a crowd again.
                if file > 1000 {
                    turns.left.store(isize::MAX / 2, Ordering::Relaxed);
                }
                // Whoever got an older file had it before the crowd was gone.
                if file >= 1200 + WINDOW {
                    last.lock().unwrap().insert(thread::current().id());
                    thread::sleep(Duration::from_micros(50));
                }
                file
            };
            let mut got = Vec::new();
            let mut give = |file: Option<usize>| {
                // What there is goes to a slow reader, and the crowd is seen meanwhile.
                if file.is_none() {
                    thread::sleep(Duration::from_millis(20));
                }
                if file == Some(1000) {
                    // A program that another test starts now has a copy of the file.
                    mark.take().unwrap().unlock().unwrap();
                    let gone = || {
                        turns.pause();
                        turns.more() == 0
                    };
                    assert!(soon(gone), "there are still more threads");
                }
                got.extend(file);
                ControlFlow::<()>::Continue(())
            };
            let done = if listed {
                let mut files = Files::new();
                (0..FILES).for_each(|file| files.push(file));
                files.read(&turns, read, |_| 1, |_, file| give(file))
            } else {
                let list = |id: usize| match id {
                    0 => List {
                        files: Vec::new(),
                        folders: (1..=FILES / 20).map(|id| (0, id)).collect(),
                    },
                    _ => List {
                        files: (id * 20 - 20..id * 20).collect(),
                        folders: Vec::new(),
                    },
                };
                let give = |found: Option<(usize, usize)>| give(found.map(|(file, _)| file));
                stream(vec![Part::Folder(0)], &turns, list, read, |_| 1, give)
            };
            assert!(done.is_continue());
            assert!(got.iter().copied().eq(0..FILES));
            let last = last.into_inner().unwrap().len();
            assert!((1..=THREADS).contains(&last), "{last}");
        }
    }

    /// Whoever waits looks for the mark as soon as it has the place, so the mark has to be there
    /// first.
    #[test]
    fn the_mark_comes_before_the_place_is_free() {
        has_worked();
        let (_dir, places) = places();
        for _ in 0..200 {
            let turns = Turns::at(places);
            assert!((0..=FIRST).all(|_| turns.take().is_none()));
            let start = std::sync::Barrier::new(2);
            thread::scope(|scope| {
                let next = scope.spawn(|| {
                    let [place, mark] = [0, MARK].map(|i| File::open(places[i].path).unwrap());
                    start.wait();
                    let marked = soon(|| place.try_lock().is_ok()) && mark.try_lock().is_err();
                    // A program that starts at this moment has a copy of the file.
                    place.unlock().unwrap();
                    marked
                });
                start.wait();
                slow(&turns);
                assert!(turns.take().is_none());
                assert!(next.join().unwrap(), "the place was free without the mark");
            });
        }
    }

    #[test]
    fn a_start_or_a_hard_pattern_is_no_crowd() {
        for size in [0, 100_000] {
            let (_dir, places) = places();
            let turns = Turns::at(places);
            let marked = || turns.turn.lock().unwrap().marked;
            for _ in 0..FIRST {
                assert!(turns.take().is_none());
                turns.note(size);
            }
            assert!(turns.take().is_none());
            // Searches that start together are slow at first.
            slow(&turns);
            turns.turn.lock().unwrap().settled = Some(Instant::now() + SETTLED * 100);
            turns.note(size);
            assert!(turns.take().is_none() && !marked());
            while work().user < TURN * 20 {}
            slow(&turns);
            turns.turn.lock().unwrap().since.as_mut().unwrap().2 = Work {
                kernel: work().kernel - TURN * 16,
                user: Duration::ZERO,
            };
            turns.note(size);
            assert!(turns.take().is_none() && !marked());
            slow(&turns);
            assert!((0..STEP * 2).all(|_| turns.take().is_none()));
            assert!(marked() && taken(places, MARK) && !taken(places, 0));
            // A pause gives the mark back. Another search can have it then.
            turns.pause();
            assert!(!marked() && free(places));
            turns.note(size);
            assert!(turns.take().is_none());
            slow(&turns);
            let other = File::open(places[MARK].path).unwrap();
            other.try_lock().unwrap();
            assert!(turns.take().is_none());
            assert!(!marked() && !taken(places, 0));
        }
    }

    #[test]
    fn a_large_search_keeps_others_out_until_it_pauses() {
        let (_dir, places) = places();
        let (large, small) = (Turns::at(places), Turns::at(places));
        for _ in 0..FIRST {
            assert!(large.take().is_none() && small.take().is_none());
        }
        assert!(free(places), "the first files need no turn");
        assert!(large.take().is_none());
        assert!(!free(places));
        large.pause();
        assert!(small.take().is_none());
        assert!(!free(places));
        // The second search waits for the end of the turn, and only as long.
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(PATIENCE / 5);
                small.pause();
            });
            assert!(large.take().is_none());
            // The thread that asked has given the file away with the turn.
            let turn = large.turn.lock().unwrap();
            assert_eq!(Arc::strong_count(turn.files[0].as_ref().unwrap()), 1);
        });
        let copy = large.turn.lock().unwrap().files[0]
            .as_ref()
            .map(|file| file.try_clone());
        drop(large);
        assert!(free(places), "the end of a search ends its turn");
        drop(copy);
    }

    /// Each search asked and waited again, and every request kept a thread and an open file.
    #[test]
    fn a_stopped_program_holds_a_program_up_once() {
        let (_dir, places) = places();
        let stopped = File::open(places[0].path).unwrap();
        stopped.lock().unwrap();
        let start = Instant::now();
        let last = (0..30).fold(None, |_, _| {
            let turns = Turns::at(places);
            assert!((0..FIRST).all(|_| turns.take().is_none()));
            let one = (0..100).all(|_| {
                let turn = turns.take();
                // A hard pattern in such a file must not wait for this thread itself.
                turns.over();
                turn.is_some()
            });
            assert!(one, "one thread at a time goes on");
            Some(turns)
        });
        assert!((PATIENCE..PATIENCE * 20).contains(&start.elapsed()));
        assert_eq!(places[0].late.load(Ordering::Relaxed), 1);
        // The request that nobody waits for any more must not keep the turn it gets.
        stopped.unlock().unwrap();
        assert!(soon(|| places[0].late.load(Ordering::Relaxed) == 0));
        assert!(free(places));
        let last = last.unwrap();
        assert!((0..STEP).any(|_| last.take().is_none()), "it asks again");
        drop(last);
        let turns = Turns::at(places);
        assert!((0..=FIRST).all(|_| turns.take().is_none()));
        assert!(!free(places), "there are turns again");
    }

    #[test]
    fn larger_files_let_more_searches_in() {
        for (size, count) in [(0, 1), (70_000, 1), (100_000, 2), (1 << 20, 4)] {
            let (_dir, places) = places();
            let all: Vec<_> = (0..5).map(|_| Turns::at(places)).collect();
            let inside = all.iter().filter(|turns| {
                for _ in 0..FIRST {
                    assert!(turns.take().is_none());
                    turns.note(size);
                }
                turns.take().is_none()
            });
            assert_eq!(inside.count(), count, "{size}");
        }
    }

    /// The thread with the next answer always finds room for it. So it can be the last one that
    /// opens files, while the others already wait for a reader who is away.
    #[test]
    fn a_turn_ends_while_nobody_reads_the_answer() {
        let (_dir, places) = places();
        let turns = Turns::at(places);
        let mut files = Files::new();
        (0..200).for_each(|file| files.push(file));
        let last = AtomicUsize::new(0);
        let read = |&file: &usize, _: &mut Vec<u8>| {
            // The other thread has the files from 128 on and waits for room after two of them.
            assert!(file != 100 || soon(|| turns.busy.load(Ordering::Relaxed) == 1));
            last.fetch_max(if file < 128 { file } else { 0 }, Ordering::Relaxed);
            file
        };
        let weight = |&file: &usize| match file {
            0 => 1,
            1..128 => 0,
            _ => HELD,
        };
        let give = |file| {
            if file == Some(0) {
                assert!(soon(|| last.load(Ordering::Relaxed) == 127));
                assert!(soon(|| free(places)));
            }
            ControlFlow::<()>::Continue(())
        };
        assert!(
            files
                .read(&turns, read, weight, |_, file| give(file))
                .is_continue()
        );
        // The same while folders are listed: with too large answers, and with too many.
        for count in [200, 3 * WINDOW] {
            last.store(0, Ordering::Relaxed);
            let turns = Turns::at(places);
            let read = |&file: &usize, _: &mut Vec<u8>| {
                last.fetch_max(if file < 128 { file } else { 0 }, Ordering::Relaxed);
                file
            };
            let list = |()| List {
                files: (0..count).collect(),
                folders: Vec::new(),
            };
            let weight = |file: &usize| if count == 200 { weight(file) } else { 1 };
            let give = |found: Option<(usize, usize)>| give(found.map(|(file, _)| file));
            let rest = vec![Part::Folder(())];
            assert!(stream(rest, &turns, list, read, weight, give).is_continue());
        }
    }

    /// While the first match fills a pipe, even a whole window of misses must
    /// not let a reader open a later file before the writer finishes.
    #[test]
    fn a_blocked_writer_holds_the_read_window() {
        if thread::available_parallelism().map_or(true, |n| n.get() < 2) {
            return;
        }
        let turns = nowhere();
        let reads = AtomicUsize::new(0);
        let writing = AtomicBool::new(false);
        let read = |&file: &usize, _: &mut Vec<u8>| {
            // Keep one reader active until the writer has taken its first answer.
            if file == GROUP.end - 1 {
                assert!(soon(|| writing.load(Ordering::Acquire)));
            }
            reads.fetch_add(1, Ordering::Relaxed);
            file
        };
        let list = |()| List {
            files: (0..WINDOW + 2).collect(),
            folders: Vec::new(),
        };
        let weight = |file: &usize| usize::from(*file == 0 || *file > WINDOW);
        let mut hits = Vec::new();
        let give = |found: Option<(usize, usize)>| {
            if let Some((file, _)) = found {
                hits.push(file);
                if file == 0 {
                    writing.store(true, Ordering::Release);
                    assert!(soon(|| reads.load(Ordering::Relaxed) >= WINDOW
                        && turns.busy.load(Ordering::Relaxed) == 0));
                    assert_eq!(reads.load(Ordering::Relaxed), WINDOW);
                }
            }
            ControlFlow::<()>::Continue(())
        };
        assert!(stream(vec![Part::Folder(())], &turns, list, read, weight, give).is_continue());
        assert_eq!(hits, [0, WINDOW + 1]);
    }

    /// A search said nothing before it had listed every folder, and listed all of them for the
    /// first line.
    #[test]
    fn the_first_answer_does_not_wait_for_the_last_folder() {
        let (tell, told) = mpsc::channel();
        let (told, lists) = (Mutex::new(told), AtomicUsize::new(0));
        let list = |id: usize| {
            lists.fetch_add(1, Ordering::Relaxed);
            if id == 100 {
                let told = told.lock().unwrap().recv_timeout(Duration::from_secs(10));
                told.expect("an answer comes first");
                // The others go on until there is too much after this folder.
                let count = || lists.load(Ordering::Relaxed);
                while count() < (thread::sleep(Duration::from_millis(1)), count()).1 {}
            }
            List {
                files: vec![id],
                folders: match id {
                    0 => (1..100_000).map(|id| (1, id)).collect(),
                    _ => Vec::new(),
                },
            }
        };
        let mut got = Vec::new();
        let give = |found: Option<(usize, usize)>| {
            got.extend(found.map(|(file, _)| file));
            let _ = tell.send(());
            match got.len() {
                200 => ControlFlow::Break(()),
                _ => ControlFlow::Continue(()),
            }
        };
        let read = |&file: &usize, _: &mut Vec<u8>| file;
        let end = stream(vec![Part::Folder(0)], &nowhere(), list, read, |_| 1, give);
        assert!(end.is_break() && got == Vec::from_iter(0..200));
        let lists = lists.into_inner();
        assert!(lists <= 200 + WINDOW + AHEAD, "{lists}");
    }

    #[test]
    fn without_a_place_or_work_in_the_kernel_there_are_no_turns() {
        // Other tests work in the kernel all the time, so this one gets a process of its own.
        if std::env::var_os("JUTILS_TEST_ALONE").is_none() {
            let (_, module) = module_path!().split_once("::").unwrap();
            let name =
                format!("{module}::without_a_place_or_work_in_the_kernel_there_are_no_turns");
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name])
                .env("JUTILS_TEST_ALONE", "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        let turns = nowhere();
        assert!((0..10_000).all(|_| turns.take().is_none()));
        // As on a slow disk: time passes, but not in the kernel.
        let (_dir, places) = places();
        let turns = Turns::at(places);
        assert!((0..=FIRST).all(|_| turns.take().is_none()));
        assert!(!free(places));
        thread::sleep(TURN * 5);
        assert!((0..10_000).all(|_| turns.take().is_none()));
        assert!(free(places));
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
        let turns = nowhere();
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

            // The same while folders are listed, some of them slowly.
            want.retain(|file| weight(file) > 0);
            let (held, mut got) = (AtomicIsize::new(0), Vec::new());
            let done = stream(
                vec![Part::Folder(0), Part::Files(vec![usize::MAX])],
                &turns,
                |id: usize| {
                    (0..if id.is_multiple_of(every) { 20 } else { 0 })
                        .for_each(|_| thread::yield_now());
                    list(&tree[id])
                },
                |&file, _| {
                    let before = held.fetch_add(weight(&file) as isize, Ordering::Relaxed);
                    assert!(before <= ((3 + THREADS) * HELD) as isize);
                    file
                },
                weight,
                |found| {
                    if let Some((file, answer)) = found
                        && weight(&file) > 0
                    {
                        assert_eq!(file, answer);
                        held.fetch_sub(weight(&file) as isize, Ordering::Relaxed);
                        got.push(file);
                    }
                    if got.len() > end {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                },
            );
            want.truncate(if done.is_break() { end + 1 } else { usize::MAX });
            assert_eq!(got, want);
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
            let _ = Files::new().walk(0, &nowhere(), 5000, list);
        };
        let both = |bad: [usize; 3]| {
            move || {
                let folders = move |id: usize| {
                    assert_ne!(id, bad[0], "as intended");
                    let folders = [2 * id + 1, 2 * id + 2].map(|id| (0, id));
                    List {
                        files: vec![id],
                        folders: folders.into_iter().filter(|&(_, id)| id < 1000).collect(),
                    }
                };
                let read = move |&file: &usize, _: &mut Vec<u8>| assert_ne!(file, bad[1]);
                let give = move |found: Option<(usize, ())>| {
                    assert!(found.is_none_or(|(file, ())| file != bad[2]), "as intended");
                    ControlFlow::<()>::Continue(())
                };
                let rest = vec![Part::Folder(0)];
                let _ = stream(rest, &nowhere(), folders, read, |()| 1, give);
            }
        };
        for bad in [[700, 5000, 5000], [5000, 700, 5000], [5000, 5000, 700]] {
            assert!(crashes(both(bad)));
        }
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
                let _ = files.read(&nowhere(), read, |()| 1, give);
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
        files.walk(0, &nowhere(), 1000, list).unwrap();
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
