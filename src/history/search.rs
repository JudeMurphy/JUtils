//! `git log -S TEXT` and `git log -G PATTERN`: which commits can have such a change?
//! Git looks at one commit after the other. Here several threads look for them, and Git gets only
//! these. It decides once more about each of them and writes them. One too many costs a moment, one
//! too few would be an error, so everything that is not certain stays in the list. When the form
//! of a commit is known here, Git only says which of the uncertain ones are hits, and the search
//! writes them itself.
use super::entries::LINK;
use super::graph::Graph;
use super::picture::Attributes;
use super::reader::{Object, Reader, Store, all};
use super::*;
use crate::lines::Texts;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::ffi::{CStr, CString};
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::io::{Seek, Write};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

/// Threads of a search when enough processors have nothing to do, and when all of them are busy.
/// Then each more thread takes time from others for texts that nobody needs in the end.
const THREADS: usize = 8;
const FEW: usize = 1;
/// Git alone is soon through the history of smaller files.
const SMALL: u64 = 64 << 10;
/// So many commits are looked through first, and mostly twice as many each time after that.
const FIRST: usize = 4;
const MOST: usize = 1 << 16;
/// While a Git starts, the search gets through so many bytes of folders and texts. Each commit
/// takes as long as some of them.
const START: usize = 24 << 20;
const EACH: usize = 24 << 10;
/// So often the writer looks if somebody still reads.
const LOOK: Duration = Duration::from_millis(2);
/// When Git has to look again at a quarter of so many commits it is sooner there itself.
const DENSE: usize = 32;
/// The names of more commits do not fit into the arguments of a program.
const NAMES: usize = 4000;
/// Git itself takes longer histories, those with more texts, and commits with more files or
/// parents.
const COMMITS: usize = 1 << 20;
const FILES: usize = 1 << 20;
const TEXTS: usize = 1 << 21;
pub(super) const PARENTS: usize = 1000;
/// From so many new files times lost ones on Git can write a warning, also for a commit that it
/// does not show.
const RENAMES: usize = 1_000_000;
/// The bytes for the changed files of some commits. A few folders that hold each other can stand
/// for more than any memory has room for.
const ROOM: usize = 128 << 20;

#[derive(Clone, Copy)]
enum What<'a> {
    Text(&'a str),
    Lines(&'a str),
}

pub(crate) struct Form<'a> {
    folder: PathBuf,
    /// The arguments up to the name of the command.
    start: &'a [&'a str],
    /// How Git writes a commit, and how many.
    options: Vec<&'a str>,
    /// The same when it is known here.
    style: Option<Style<'a>>,
    what: What<'a>,
    count: Option<usize>,
    reverse: bool,
    from: Option<&'a str>,
    /// The arguments from `--` on.
    paths: &'a [&'a str],
}

impl Form<'_> {
    /// Whether the search writes the commits itself.
    pub(crate) fn own(&self) -> bool {
        self.style.is_some()
    }
}

/// Arguments that change how a commit is written, and not which ones. Git ends with an error at a
/// value that it does not know, also when there is nothing to write. So only good ones count.
fn writes(arg: &str) -> bool {
    const WHOLE: &str = " --oneline --pretty --abbrev-commit --no-abbrev-commit --no-color --color \
        -p -u --patch -s --no-patch --stat --shortstat --numstat --summary --raw --name-only \
        --name-status --no-decorate --no-ext-diff --pickaxe-all ";
    let among = |all: &str, word: &str| !word.contains(' ') && all.contains(&format!(" {word} "));
    let number =
        |text: &str| (1..=4).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    let Some((option, value)) = arg.split_once('=') else {
        return among(WHOLE, arg);
    };
    match option {
        // `%S` is the name of the start by which a commit was reached. The others name branches and
        // tags, and one that moves during the search is no longer at the commits that were found.
        "--format" | "--pretty" if value.contains('%') => {
            // A sign can stand before the name.
            let plain = value
                .replace("%+", "%")
                .replace("%-", "%")
                .replace("% ", "%");
            let names = ["%S", "%d", "%D", "%(decorate", "%(describe"];
            !names.iter().any(|name| plain.contains(name))
        }
        "--format" | "--pretty" => among(" oneline short medium full fuller raw ", value),
        "--date" if value.starts_with("format:") => true,
        "--date" => among(
            " short iso iso-strict rfc relative human raw unix default ",
            value,
        ),
        "--color" => among(" always never auto ", value),
        "--decorate" => among(" auto no ", value),
        "--abbrev" => number(value),
        "--stat" => value.split(',').count() <= 3 && value.split(',').all(number),
        _ => false,
    }
}

/// None for everything else than the forms known here.
pub(crate) fn form<'a>(args: &'a [&'a str]) -> Option<Form<'a>> {
    let (mut folder, mut rest) = (PathBuf::from("."), args);
    loop {
        rest = match rest {
            ["-C", dir, rest @ ..] if !dir.is_empty() => {
                folder.push(dir);
                rest
            }
            ["--no-pager" | "--no-optional-locks", rest @ ..] => rest,
            ["log", rest @ ..] => {
                let start = &args[..args.len() - rest.len()];
                return words(folder, start, rest);
            }
            _ => return None,
        }
    }
}

fn words<'a>(folder: PathBuf, start: &'a [&'a str], args: &'a [&'a str]) -> Option<Form<'a>> {
    let cut = args.iter().position(|arg| *arg == "--");
    let (args, paths) = args.split_at(cut.unwrap_or(args.len()));
    let (mut options, mut what) = (Vec::new(), None);
    let (mut count, mut reverse, mut from) = (None, false, None);
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        let letter = arg.get(..2).unwrap_or_default();
        if matches!(letter, "-S" | "-G") {
            let text = match &arg[2..] {
                "" => *rest.next()?,
                text => text,
            };
            // Git puts letters and their separate accents together before it searches.
            let whole =
                |c| matches!(c, '\0'..='~' | '\u{a1}'..='\u{17f}' | '\u{2010}'..='\u{2027}');
            if text.is_empty() || what.is_some() || !text.chars().all(whole) {
                return None;
            }
            what = Some(match letter {
                "-S" => What::Text(text),
                _ => What::Lines(text),
            });
            continue;
        }
        let number = match arg {
            "-n" | "--max-count" => Some(*rest.next()?),
            _ => arg
                .strip_prefix("--max-count=")
                .or_else(|| arg.strip_prefix("-n"))
                .or_else(|| arg.strip_prefix('-').filter(|n| !n.starts_with('-'))),
        };
        let number = number.filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if let Some(number) = number {
            if count.is_some() {
                return None;
            }
            // Git takes no larger number.
            count = Some(number.parse::<i32>().ok().filter(|n| *n > 0)? as usize);
        } else if arg == "--reverse" {
            // Git turns the list around each time.
            reverse = !reverse;
        } else if writes(arg) {
            options.push(arg);
        } else if !arg.is_empty() && !arg.starts_with('-') && from.is_none() {
            from = Some(arg);
        } else {
            return None;
        }
    }
    let what = what?;
    // For Git only one of these can be true.
    let one = |option: &&&str| {
        matches!(
            **option,
            "-s" | "--no-patch" | "--name-only" | "--name-status"
        )
    };
    if options.iter().filter(one).count() > 1 {
        return None;
    }
    // Git takes the first commits of all and turns them around.
    if count.is_some() && reverse {
        return None;
    }
    let mut style = Style::default();
    let known = options
        .iter()
        .try_for_each(|option| style.add(option))
        .is_some();
    Some(Form {
        folder,
        start,
        style: (known && style.format.is_some()).then_some(style),
        options,
        what,
        count,
        reverse,
        from,
        paths,
    })
}

/// A path of the question. The first one has everything below it, too.
enum Want {
    Below(Vec<u8>, bool),
    /// What stands before a single star and behind it. For Git it goes over slashes.
    Star(Vec<u8>, Vec<u8>),
}

struct Paths(Vec<Want>);

impl Paths {
    /// `folder` is the one of the caller, seen from the top of the files.
    fn new(words: &[&str], folder: &Path) -> Option<Self> {
        let folder = folder.to_str()?;
        let path = |word: &&str| {
            let whole = match folder {
                "" => (*word).to_owned(),
                folder => format!("{folder}/{word}"),
            };
            let known = !word.is_empty() && !word.starts_with(':');
            if !known || !whole.is_ascii() || whole.contains(['?', '[', '\\']) {
                return None;
            }
            let plain = whole.strip_suffix('/').unwrap_or(&whole);
            if plain.split('/').any(|part| matches!(part, "" | "." | "..")) {
                return None;
            }
            let Some((start, end)) = whole.split_once('*') else {
                let only = plain.len() < whole.len();
                return Some(Want::Below(plain.as_bytes().to_vec(), only));
            };
            let good = !end.contains('*') && !end.ends_with('/') && !folder.contains('*');
            good.then(|| Want::Star(start.as_bytes().to_vec(), end.as_bytes().to_vec()))
        };
        words.iter().map(path).collect::<Option<_>>().map(Self)
    }

    /// For Git a submodule is a folder too when a slash ends the word.
    fn has(&self, path: &[u8], module: bool) -> bool {
        self.0.is_empty()
            || self.0.iter().any(|want| match want {
                Want::Below(want, only) => match path.strip_prefix(&want[..]) {
                    Some(rest) => rest.is_empty() && (!only || module) || rest.starts_with(b"/"),
                    None => false,
                },
                Want::Star(start, end) => {
                    path.len() >= start.len() + end.len()
                        && path.starts_with(start)
                        && path.ends_with(end)
                }
            })
    }

    fn star(&self) -> bool {
        self.0.iter().any(|want| matches!(want, Want::Star(..)))
    }

    /// Whether something below this folder can be meant.
    fn enters(&self, folder: &[u8]) -> bool {
        // One is the start of the other, up to a slash.
        let near = |want: &[u8]| {
            let same = want.iter().zip(folder).all(|(a, b)| a == b);
            same && match want.len().cmp(&folder.len()) {
                std::cmp::Ordering::Less => folder[want.len()] == b'/',
                std::cmp::Ordering::Equal => true,
                std::cmp::Ordering::Greater => want[folder.len()] == b'/',
            }
        };
        self.0.is_empty()
            || self.0.iter().any(|want| match want {
                Want::Below(want, _) => near(want),
                // Git reads each folder beside what can be meant, and ends when one is damaged.
                Want::Star(start, _) => {
                    let above = memchr::memrchr(b'/', folder).map_or(0, |end| end + 1);
                    start.iter().zip(&folder[..above]).all(|(a, b)| a == b)
                }
            })
    }

    /// Whether everything below this folder is meant.
    fn whole(&self, folder: &[u8]) -> bool {
        self.0.is_empty()
            || self.0.iter().any(|want| match want {
                Want::Below(want, _) => folder
                    .strip_prefix(&want[..])
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/")),
                Want::Star(..) => false,
            })
    }
}

const FOLDER: u32 = 0o040000;
const MODULE: u32 = 0o160000;

#[derive(Clone, Copy)]
struct Item<'a> {
    mode: u32,
    name: &'a [u8],
    id: &'a Id,
}

/// The next name of a folder. The inner None is its end.
fn item<'a>(data: &mut &'a [u8]) -> Option<Option<Item<'a>>> {
    if data.is_empty() {
        return Some(None);
    }
    let space = memchr::memchr(b' ', &data[..data.len().min(8)])?;
    let mut mode = 0;
    for &b in &data[..space] {
        mode = mode * 8 + u32::from(b.checked_sub(b'0').filter(|digit| *digit < 8)?);
    }
    let rest = &data[space + 1..];
    let end = memchr::memchr(0, rest).filter(|end| *end > 0)?;
    // Only a damaged tree has such a name, and paths would mean something else.
    if rest[..end].contains(&b'/') {
        return None;
    }
    let (id, next) = rest[end + 1..].split_first_chunk()?;
    *data = next;
    Some(Some(Item {
        // Of the rights Git keeps only the one to run a file.
        mode: match mode & 0o170000 {
            0o100000 => 0o100644 | mode & 0o100,
            LINK => LINK,
            FOLDER => FOLDER,
            _ => MODULE,
        },
        name: &rest[..end],
        id,
    }))
}

/// The order of names in a folder: as if those of folders ended with a slash.
fn order(a: &Item<'_>, b: &Item<'_>) -> std::cmp::Ordering {
    let len = a.name.len().min(b.name.len());
    let next = |item: &Item<'_>| match item.name.get(len) {
        Some(&b) => b,
        None if item.mode == FOLDER => b'/',
        None => 0,
    };
    let start = a.name[..len].cmp(&b.name[..len]);
    let end = || next(a).cmp(&next(b));
    // A folder and a file can have one name, but not in one folder.
    start.then_with(end)
}

/// The texts of a file before and after, and its path.
type Pair = (Option<Id>, Option<Id>, Box<[u8]>);

/// What a commit changes in the files of the question.
#[derive(Default)]
struct Change {
    pairs: Vec<Pair>,
    /// The state of a submodule, which has a text of its own for Git.
    module: bool,
    /// Git never takes a link for a file with another name.
    link: bool,
}

impl Change {
    fn size(&self) -> usize {
        self.pairs
            .iter()
            .map(|(_, _, path)| size_of::<Pair>() + path.len())
            .sum()
    }
}

/// The question for all commits.
struct Scope<'p> {
    paths: &'p Paths,
    finder: &'p Finder<'p>,
    /// How many bytes of `ROOM` are in use.
    used: AtomicUsize,
    /// The work since a part was written, in bytes.
    read: AtomicUsize,
    /// When the search began.
    pace: Pace,
}

struct Trees<'r, 'a, 'p> {
    reader: &'r mut Reader<'a>,
    scope: &'p Scope<'p>,
    /// Only whether there is a difference.
    first: bool,
    found: Change,
    /// How many names were read.
    names: usize,
}

impl Trees<'_, '_, '_> {
    fn tree(&mut self, id: Option<&Id>) -> Option<Option<Object>> {
        let Some(id) = id else {
            return Some(None);
        };
        let tree = self.reader.read(id)?;
        self.scope.read.fetch_add(tree.1.len(), Ordering::Relaxed);
        (tree.0 == TREE).then_some(Some(tree))
    }

    /// Compares two folders. `path` is their place, with a slash at the end.
    fn compare(
        &mut self,
        ids: [Option<&Id>; 2],
        path: &mut Vec<u8>,
        whole: bool,
        depth: usize,
    ) -> Option<()> {
        if ids[0] == ids[1] {
            return Some(());
        }
        if depth > 200 {
            return None;
        }
        let trees = [self.tree(ids[0])?, self.tree(ids[1])?];
        let mut data = [0, 1].map(|side: usize| trees[side].as_ref().map_or(&[][..], |t| &t.1));
        let mut next = [item(&mut data[0])?, item(&mut data[1])?];
        while !(self.first && self.any()) {
            self.names += 1;
            if self.names > FILES {
                return None;
            }
            let order = match &next {
                [None, None] => break,
                [Some(_), None] => std::cmp::Ordering::Less,
                [None, Some(_)] => std::cmp::Ordering::Greater,
                [Some(old), Some(new)] => order(old, new),
            };
            let now = [
                next[0].filter(|_| order.is_le()),
                next[1].filter(|_| order.is_ge()),
            ];
            for side in 0..2 {
                if let Some(before) = &now[side] {
                    next[side] = item(&mut data[side])?;
                    // Git writes them in their order.
                    if let Some(after) = &next[side]
                        && !self::order(before, after).is_lt()
                    {
                        return None;
                    }
                }
            }
            if let [Some(old), Some(new)] = &now
                && old.id == new.id
                && old.mode == new.mode
            {
                continue;
            }
            let one = now[0].or(now[1])?;
            let len = path.len();
            path.extend_from_slice(one.name);
            let ids = now.map(|item| item.map(|item| item.id));
            if one.mode == FOLDER {
                // Git has rules of its own for a star in the name of a folder and in the question.
                if one.name.contains(&b'*') && self.scope.paths.star() {
                    return None;
                }
                if whole || self.scope.paths.enters(path) {
                    let whole = whole || self.scope.paths.whole(path);
                    path.push(b'/');
                    self.compare(ids, path, whole, depth + 1)?;
                }
            } else {
                let has = |mode| now.iter().flatten().any(|item| item.mode == mode);
                let module = has(MODULE);
                if whole || self.scope.paths.has(path, module) {
                    let size = size_of::<Pair>() + path.len();
                    if self.scope.used.fetch_add(size, Ordering::Relaxed) > ROOM {
                        return None;
                    }
                    self.found.module |= module;
                    self.found.link |= has(LINK);
                    let [old, new] = ids.map(|id| id.copied());
                    self.found.pairs.push((old, new, path[..].into()));
                }
            }
            path.truncate(len);
        }
        Some(())
    }

    fn any(&self) -> bool {
        self.found.module || !self.found.pairs.is_empty()
    }
}

/// The names of objects are evenly spread, so a part of one is as good as a sum of it.
#[derive(Default)]
struct Start(u64);

impl Hasher for Start {
    fn write(&mut self, bytes: &[u8]) {
        if let Some(start) = bytes.first_chunk() {
            self.0 = u64::from_ne_bytes(*start);
        }
    }
    fn write_usize(&mut self, _: usize) {}
    fn finish(&self) -> u64 {
        self.0
    }
}

type Known<T> = HashMap<Id, T, BuildHasherDefault<Start>>;

/// A commit of the history, by its number in the order in which they were found.
struct Node {
    id: Id,
    tree: Id,
    date: u64,
    above: Above,
    parents: Vec<u32>,
    /// Known after a look at its files: what it changes, and the first parent with the same ones.
    change: Option<(Change, Option<usize>)>,
    seen: bool,
}

/// The parents as they stand in the graph or in the commit.
enum Above {
    Rows(Vec<u32>),
    Names(Vec<Id>),
}

/// Newest first, and equal dates in the order in which they came.
#[derive(Default)]
struct Queue(BinaryHeap<(u64, Reverse<u32>, u32)>, u32);

impl Queue {
    fn push(&mut self, date: u64, node: u32) {
        self.0.push((date, Reverse(self.1), node));
        self.1 += 1;
    }
    fn pop(&mut self) -> Option<u32> {
        self.0.pop().map(|(_, _, node)| node)
    }
    fn next(&self) -> Option<u32> {
        self.0.peek().map(|&(_, _, node)| node)
    }
}

const NOBODY: u32 = u32::MAX;

struct History {
    graph: Graph,
    /// The number here of each row of the graph, and those of other commits.
    rows: Vec<u32>,
    names: Known<u32>,
    /// Where a shallow clone ends. For Git these are first commits.
    last: Known<()>,
    all: Vec<Node>,
}

impl History {
    fn open(repo: &Repository) -> Option<Self> {
        // A graph can have more than the clone, and Git does not read it there.
        let graph = match repo.last[..] {
            [] => Graph::open(&repo.objects()?.folder)?,
            _ => Graph::default(),
        };
        Some(Self {
            rows: vec![NOBODY; graph.len() as usize],
            graph,
            names: Known::default(),
            last: repo.last.iter().map(|id| (*id, ())).collect(),
            all: Vec::new(),
        })
    }

    fn node(&mut self, reader: &mut Reader<'_>, id: &Id) -> Option<u32> {
        match self.graph.find(id) {
            Some(row) => self.row(row),
            None => self.name(reader, id),
        }
    }

    fn add(&mut self, id: Id, tree: Id, date: u64, above: Above) -> Option<u32> {
        let number = self.all.len();
        if number == COMMITS {
            return None;
        }
        self.all.push(Node {
            id,
            tree,
            date,
            above,
            parents: Vec::new(),
            change: None,
            seen: false,
        });
        Some(number as u32)
    }

    fn row(&mut self, row: u32) -> Option<u32> {
        let known = self.rows[row as usize];
        if known != NOBODY {
            return Some(known);
        }
        let found = self.graph.row(row)?;
        let id = *self.graph.name(row);
        let number = self.add(id, found.tree, found.date, Above::Rows(found.parents))?;
        self.rows[row as usize] = number;
        Some(number)
    }

    fn name(&mut self, reader: &mut Reader<'_>, id: &Id) -> Option<u32> {
        if let Some(&known) = self.names.get(id) {
            return Some(known);
        }
        let object = reader.read(id)?;
        if object.0 != COMMIT {
            return None;
        }
        let commit = Commit::read(*id, object.1.clone())?;
        if commit.parents.len() > PARENTS {
            return None;
        }
        let tree = hex(commit.data.strip_prefix(b"tree ")?.get(..40)?)?;
        let cut = self.last.contains_key(id);
        let parents = if cut { Vec::new() } else { commit.parents };
        let number = self.add(*id, tree, commit.date, Above::Names(parents))?;
        self.names.insert(*id, number);
        Some(number)
    }

    /// Finds the parents of a commit, and returns those that nobody had found before.
    fn climb(&mut self, reader: &mut Reader<'_>, node: u32) -> Option<std::ops::Range<u32>> {
        let start = self.all.len() as u32;
        let above = std::mem::replace(&mut self.all[node as usize].above, Above::Rows(Vec::new()));
        let parents: Option<Vec<_>> = match above {
            Above::Rows(rows) => rows.into_iter().map(|row| self.row(row)).collect(),
            Above::Names(names) => names.iter().map(|id| self.node(reader, id)).collect(),
        };
        self.all[node as usize].parents = parents?;
        Some(start..self.all.len() as u32)
    }
}

/// What a text has of that which is looked for.
#[derive(Clone, Copy, Default)]
struct Count {
    /// How often it has it, and a sum of the lines that have it.
    what: (usize, u64),
    /// For Git it is no text, or a line has it only in some locales.
    unclear: bool,
}

#[allow(clippy::large_enum_variant)] // There is one at a time.
enum Finder<'a> {
    Text(memchr::memmem::Finder<'a>),
    Lines(Pattern),
}

impl Finder<'_> {
    fn count(&self, data: &[u8]) -> Count {
        match self {
            Self::Text(text) => Count {
                what: (text.find_iter(data).count(), 0),
                unclear: false,
            },
            Self::Lines(pattern) => {
                // So far Git looks for a zero byte.
                let mut unclear = memchr::memchr(0, &data[..data.len().min(8000)]).is_some();
                let mut what = (0, 0u64);
                pattern.lines(data, |line, clear| {
                    let mut hash = std::hash::DefaultHasher::new();
                    line.hash(&mut hash);
                    what = (what.0 + 1, what.1.wrapping_add(hash.finish()));
                    unclear |= !clear;
                    true
                });
                Count { what, unclear }
            }
        }
    }

    /// Whether Git can find it in the change of two texts that have it equally often.
    fn moved(&self, old: &[u8], new: &[u8]) -> bool {
        let Self::Lines(pattern) = self else {
            return false;
        };
        let (old, new) = middle(old, new);
        let has = |text| {
            let mut found = false;
            pattern.lines(text, |_, _| {
                found = true;
                false
            });
            found
        };
        has(old) || has(new)
    }
}

/// Two texts without the lines that are the same at their start and at their end. Git never shows
/// those as changed, only others with the same words.
fn middle<'a>(old: &'a [u8], new: &'a [u8]) -> (&'a [u8], &'a [u8]) {
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let start = memchr::memrchr(b'\n', &old[..same]).map_or(0, |end| end + 1);
    let (old, new) = (&old[start..], &new[start..]);
    let pairs = old.iter().rev().zip(new.iter().rev());
    let same = pairs.take_while(|(a, b)| a == b).count();
    let (a, b) = (old.len() - same, new.len() - same);
    let begins = |text: &[u8], at: usize| at == 0 || text[at - 1] == b'\n';
    let skip = if begins(old, a) && begins(new, b) {
        0
    } else {
        memchr::memchr(b'\n', &old[a..]).map_or(same, |end| end + 1)
    };
    (&old[..a + skip], &new[..b + skip])
}

/// An extended regular expression of macOS, which Git uses for each changed line. It keeps the
/// locale that the thread has when it is compiled.
struct Expression(libc::regex_t);

// SAFETY: it does not change once it is compiled, and any thread may call regexec.
unsafe impl Send for Expression {}
// SAFETY: as above.
unsafe impl Sync for Expression {}

impl Expression {
    fn new(pattern: &CStr) -> Option<Self> {
        let mut one = std::mem::MaybeUninit::uninit();
        // The flags of Git.
        let flags = libc::REG_EXTENDED | libc::REG_NEWLINE;
        // SAFETY: the pattern ends with NUL, and regcomp fills the expression when it returns zero.
        unsafe {
            let done = libc::regcomp(one.as_mut_ptr(), pattern.as_ptr(), flags) == 0;
            done.then(|| Self(one.assume_init()))
        }
    }

    /// None for an error.
    fn matches(&self, line: &[u8]) -> Option<bool> {
        let mut place = libc::regmatch_t {
            rm_so: 0,
            rm_eo: line.len() as libc::regoff_t,
        };
        let text = line.as_ptr().cast();
        // SAFETY: with REG_STARTEND only these bytes of the line are read.
        match unsafe { libc::regexec(&self.0, text, 1, &mut place, libc::REG_STARTEND) } {
            0 => Some(true),
            libc::REG_NOMATCH => Some(false),
            _ => None,
        }
    }
}

impl Drop for Expression {
    fn drop(&mut self) {
        // SAFETY: it was compiled once, and nothing uses it after this.
        unsafe { libc::regfree(&mut self.0) };
    }
}

struct Pattern {
    /// Each matching line has one of these.
    texts: Texts,
    /// For a Git without locales.
    bytes: Expression,
    /// For one that takes the locale of its caller.
    signs: Expression,
}

impl Pattern {
    /// The empty name of a locale stands for the variables of the caller.
    fn new(pattern: &str, locale: &CStr) -> Option<Self> {
        let texts = Texts::new(&texts(pattern)?, false)?;
        let pattern = CString::new(pattern).ok()?;
        let bytes = Expression::new(&pattern)?;
        // SAFETY: the name ends with NUL, and the thread gets its own locale back. The new one
        // stays for the expression, until the program ends.
        let signs = unsafe {
            let name = locale.as_ptr();
            let locale = libc::newlocale(libc::LC_CTYPE_MASK, name, std::ptr::null_mut());
            if locale.is_null() {
                return None;
            }
            let before = libc::uselocale(locale);
            let signs = Expression::new(&pattern);
            libc::uselocale(before);
            signs?
        };
        Some(Self {
            texts,
            bytes,
            signs,
        })
    }

    /// None for a line that matches in no locale, false for one that perhaps does not in each.
    fn matches(&self, line: &[u8]) -> Option<bool> {
        let bytes = self.bytes.matches(line);
        let signs = if line.is_ascii() {
            bytes
        } else {
            self.signs.matches(line)
        };
        match (bytes, signs) {
            (Some(false), Some(false)) => None,
            _ => Some(bytes == Some(true) && signs == Some(true)),
        }
    }

    /// Calls `each` for every line that can match until it says no. True is a match in each locale.
    fn lines(&self, data: &[u8], mut each: impl FnMut(&[u8], bool) -> bool) {
        let mut rest = data;
        while let Some(at) = self.texts.find(rest) {
            let start = memchr::memrchr(b'\n', &rest[..at]).map_or(0, |end| end + 1);
            let end = memchr::memchr(b'\n', &rest[at..]).map_or(rest.len(), |end| at + end + 1);
            let line = &rest[start..end];
            // Git gives each line its end, also when the text has none there.
            let found = match line.last() {
                Some(b'\n') => self.matches(line),
                _ => self.matches(&[line, b"\n"].concat()),
            };
            if let Some(clear) = found
                && !each(line, clear)
            {
                return;
            }
            rest = &rest[end..];
        }
    }
}

/// For each alternative of the expression the longest text that all of its matches have. None when
/// there is no such text, or for a sign that can have another meaning.
fn texts(pattern: &str) -> Option<Vec<Vec<u8>>> {
    if !pattern.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return None;
    }
    let mut bytes = pattern.bytes().peekable();
    let (mut all, mut best, mut run) = (Vec::new(), Vec::new(), Vec::new());
    let mut depth = 0;
    loop {
        let b = bytes.next();
        let plain = match b {
            Some(b'\\') => Some(
                bytes
                    .next()
                    .filter(|b| b".\\/*+?()[]{}|^$-\"".contains(b))?,
            ),
            Some(b'(') => {
                depth += 1;
                None
            }
            Some(b')') if depth > 0 => {
                depth -= 1;
                None
            }
            Some(b'[') => {
                bytes.next_if_eq(&b'^');
                bytes.next_if_eq(&b']');
                loop {
                    match bytes.next()? {
                        b']' => break,
                        // The name of a class, or a sign for itself.
                        b'[' if matches!(bytes.peek(), Some(b':' | b'.' | b'=')) => return None,
                        _ => {}
                    }
                }
                None
            }
            Some(b'{' | b'}' | b')') => return None,
            Some(b'*' | b'?') => {
                run.pop();
                None
            }
            None | Some(b'.' | b'^' | b'$' | b'+' | b'|') => None,
            Some(b) => Some(b),
        };
        if let Some(b) = plain {
            // In a group there can be others in its place.
            if depth == 0 {
                run.push(b);
            }
            continue;
        }
        if run.len() > best.len() {
            best = std::mem::take(&mut run);
        }
        run.clear();
        if depth == 0 && matches!(b, None | Some(b'|')) {
            if best.len() < 2 {
                return None;
            }
            all.push(std::mem::take(&mut best));
        }
        if b.is_none() {
            return (depth == 0).then_some(all);
        }
    }
}

/// Writes the commits, or returns a Git that looks only at those which can be meant. The inner
/// None: there is nothing left to write. Git gets the call as it is without an answer here.
pub(crate) fn narrow(form: &Form<'_>, program: &OsStr) -> Option<Option<Command>> {
    let pace = Pace::new();
    let vars = Variables::new(std::env::vars_os());
    if !vars.usual() {
        return None;
    }
    let git = if program == "git" {
        vars.git()?
    } else {
        "/usr/bin/git".into()
    };
    let folder = fs::canonicalize(&form.folder).ok()?;
    let paths = form.paths.strip_prefix(&["--"]).unwrap_or_default();
    let small = |path: &&str| {
        let file = fs::symlink_metadata(folder.join(path));
        file.is_ok_and(|file| file.is_file() && file.len() < SMALL)
    };
    if !paths.is_empty() && paths.iter().all(small) {
        return None;
    }
    // No setting for differences at all, as for `diff --stat`.
    let repo = Repository::open(&folder, &git, &vars, true)?;
    // Git warns about a file with attributes that it cannot read.
    for file in [
        repo.tree.join(".gitattributes"),
        repo.common.join("info/attributes"),
    ] {
        status::local(&file)?;
    }
    // It reads its index only when it meets a submodule. Rules that are nowhere else count from
    // then on, so its answer about a commit depends on the ones before, and here it does not get
    // them. The same rules in the folder count each time.
    let index = status::local(&repo.own.join("index"))?;
    let entries = match &index {
        Some(data) => Some(entries::Entries::read(data)?),
        None => None,
    };
    if let Some(entries) = &entries {
        for (at, folder) in entries.folders.iter().enumerate() {
            if let Some(place) = entries.file(at, b".gitattributes") {
                let entry = entries.entry(entries.files(at)[place] as usize);
                let file = repo.tree.join(folder.path).join(".gitattributes");
                if status::blob(&status::local(&file)??)? != entry.id() {
                    return None;
                }
            }
        }
    }
    let paths = Paths::new(paths, folder.strip_prefix(&repo.tree).ok()?)?;
    let from = form.from.unwrap_or("HEAD");
    // A file of this name would need `--`.
    if form.paths.is_empty() && !missing(&folder.join(from)) {
        return None;
    }
    let from = repo.commit(repo.named(from)?)?.id;
    let finder = match form.what {
        What::Text(text) => Finder::Text(memchr::memmem::Finder::new(text)),
        What::Lines(pattern) => Finder::Lines(Pattern::new(pattern, c"")?),
    };
    // Git shows the changed lines of a file only when these rules or its bytes make it a text.
    let rules = |entries| {
        let mut machine = system(&git, &vars)?;
        machine
            .iter_mut()
            .for_each(|file| file.set_file_name("gitattributes"));
        let xcode = Path::new(crate::git_config::apple_git()).parent()?;
        machine.push(xcode.with_file_name("etc/gitattributes"));
        Attributes::new(
            entries,
            &repo,
            &status::personal(&vars)?,
            &machine,
            repo.tree.clone(),
        )
    };
    let lines = matches!(finder, Finder::Lines(_));
    let mut rules = entries.as_ref().filter(|_| lines).and_then(rules);
    // Where nobody knows them no such hit is certain, and a count would not end the search.
    let known = rules.as_mut().is_some_and(|rules| rules.of("").is_some());
    if lines && form.count.is_some() && !known {
        return None;
    }
    let store = Store::open(repo.objects()?)?;
    let history = History::open(&repo)?;
    let words = |words: &[&str]| {
        words
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    let call = |options: &[&str], commits: &[Id]| {
        // The history was not replaced when the search began. And the list of a shallow clone stays
        // the one that the search has read, also when the clone gets deeper meanwhile. `log` reads
        // nothing else from its standard input.
        let list = repo.list.as_ref().map(File::try_clone);
        let mut args = match list {
            None => words(&["--shallow-file", ""]),
            Some(Ok(_)) => words(&["--shallow-file", "/dev/fd/0"]),
            // Without room for one more open file Git reads the list of that moment.
            Some(Err(_)) => Vec::new(),
        };
        // A branch can have the name of a commit, and Git would warn about that.
        args.extend(words(&[
            "--no-replace-objects",
            "-c",
            "core.warnAmbiguousRefs=false",
        ]));
        args.extend(words(form.start));
        args.push(match form.what {
            What::Text(text) => format!("-S{text}"),
            What::Lines(pattern) => format!("-G{pattern}"),
        });
        args.extend(words(options));
        args.extend(commits.iter().map(|id| text(id)));
        // A name could be the one of a file too.
        args.extend(words(if form.paths.is_empty() {
            &["--"]
        } else {
            form.paths
        }));
        let mut git = crate::caller::command(program, &args);
        if let Some(Ok(list)) = list {
            git.stdin(list);
        }
        git
    };
    let list = repo.list.as_ref();
    let fits = |git: &Command| {
        // macOS starts no program with more than 1 MiB of arguments and variables.
        let vars = std::env::vars_os().map(|(key, value)| key.len() + value.len());
        git.get_args().map(OsStr::len).sum::<usize>() + vars.sum::<usize>() < 512 << 10
    };
    let scope = Scope {
        paths: &paths,
        finder: &finder,
        used: AtomicUsize::new(0),
        // The first hits can be all that is wanted, so they do not wait so long.
        read: AtomicUsize::new(START / 4 * 3),
        pace,
    };
    let Some(style) = &form.style else {
        let mut hits = candidates(&store, history, from, &scope, form, rules, None)?;
        if form.reverse {
            hits.reverse();
        }
        // Behind the next option a count would make Git go on to other commits.
        let count = form.count.map(|count| format!("-{count}"));
        let way = count.as_deref().into_iter().chain(["--no-walk=unsorted"]);
        let options: Vec<_> = way.chain(form.options.iter().copied()).collect();
        let ids: Vec<_> = hits.iter().map(|hit| hit.id).collect();
        rewind(list);
        return match ids[..] {
            [] => Some(None),
            _ => (ids.len() <= NAMES).then(|| Some(call(&options, &ids))),
        };
    };
    let len = style.length(&repo)?;
    let (send, parts) = sync_channel(2);
    let (all, (done, left, good)) = std::thread::scope(|threads| {
        let writer = || write(parts, form.count, list);
        let writer = std::thread::Builder::new()
            .spawn_scoped(threads, writer)
            .ok()?;
        let mut show = |hits: &[Hit]| {
            let mut first = hits.iter().position(|hit| !hit.sure).unwrap_or(hits.len());
            let mut size = NAMES;
            if form.reverse {
                // Git cannot go on behind some of them, so all are written at once.
                (first, size) = (0, hits.len().max(1));
            }
            // The first ones do not wait for a Git that looks at the others.
            for some in hits[..first].chunks(size).chain(hits[first..].chunks(size)) {
                let row = |hit: &Hit| {
                    let row = style.write(&repo, &repo.commit(hit.id)?, len)?;
                    Some(((!hit.sure).then_some(hit.id), row))
                };
                let rows = some.iter().map(row).collect::<Option<Vec<_>>>()?;
                let open: Vec<_> = rows.iter().filter_map(|(id, _)| *id).collect();
                let git = call(&["--no-walk=unsorted", "--format=%H"], &open);
                if !open.is_empty() && !fits(&git) {
                    return None;
                }
                let git = (!open.is_empty()).then_some(git);
                let way = some[some.len() - 1].way;
                send.send(Part { rows, git, way }).ok()?;
            }
            Some(())
        };
        let some: Option<Show<'_>> = if form.reverse { None } else { Some(&mut show) };
        let last = candidates(&store, history, from, &scope, form, rules, some);
        let all = last.and_then(|mut hits| {
            if form.reverse {
                hits.reverse();
            }
            show(&hits)
        });
        drop(send);
        Some((all, writer.join().unwrap()))
    })?;
    if all.is_some() && good {
        return Some(None);
    }
    rewind(list);
    // What is written stays, and Git goes on behind it.
    let (skip, count) = (
        format!("--skip={done}"),
        form.count.map(|_| format!("-{left}")),
    );
    let way = [&skip[..]].into_iter().chain(count.as_deref());
    let options: Vec<_> = way.chain(form.options.iter().copied()).collect();
    (done > 0).then(|| Some(call(&options, &[from])))
}

/// Looks how many processors have nothing to do.
#[derive(Clone, Copy)]
struct Pace {
    host: libc::mach_port_t,
    /// How long all of them together had nothing to do until now, and how long they were there.
    before: (u32, u32),
    threads: usize,
}

impl Pace {
    fn new() -> Self {
        let mut pace = Self {
            // SAFETY: it has no conditions.
            #[allow(deprecated)]
            host: unsafe { libc::mach_host_self() },
            before: (0, 0),
            threads: 1,
        };
        pace.before = pace.ticks().map_or((0, 0), |(idle, time, _)| (idle, time));
        pace
    }

    /// In hundredths of a second, and the number of processors.
    fn ticks(&self) -> Option<(u32, u32, usize)> {
        let (mut count, mut info, mut size) = (0, std::ptr::null_mut(), 0);
        let what = libc::PROCESSOR_CPU_LOAD_INFO;
        // SAFETY: without an error there are so many numbers, in memory that is new.
        let ticks = unsafe {
            let done = libc::host_processor_info(self.host, what, &mut count, &mut info, &mut size);
            if done != libc::KERN_SUCCESS {
                return None;
            }
            let ticks = std::slice::from_raw_parts(info.cast::<u32>(), size as usize).to_vec();
            libc::munmap(info.cast(), size as usize * 4);
            ticks
        };
        // Four numbers for each processor.
        let idle = ticks.iter().skip(libc::CPU_STATE_IDLE as usize).step_by(4);
        let sum = |sum: u32, ticks: &u32| sum.wrapping_add(*ticks);
        Some((idle.fold(0, sum), ticks.iter().fold(0, sum), count as usize))
    }

    /// The threads for the next part.
    fn threads(&mut self) -> usize {
        let Some((idle, time, count)) = self.ticks() else {
            return THREADS / 2;
        };
        let (free, passed) = (
            idle.wrapping_sub(self.before.0) as usize,
            time.wrapping_sub(self.before.1) as usize,
        );
        // Before that it would be chance.
        if passed >= count.div_ceil(8) {
            let threads = share(self.threads, free * count / passed, count);
            (self.threads, self.before) = (threads, (idle, time));
        }
        self.threads
    }
}

/// How many threads come next when so many processors have nothing to do. Other searches want them
/// at the same moment, and many threads that read the same files wait for each other inside macOS.
/// So each search takes a part of what is free, and those that start together see each other before
/// they have many.
fn share(threads: usize, free: usize, count: usize) -> usize {
    (free * THREADS / count)
        .min(threads * 2)
        .clamp(FEW, THREADS)
}

/// A commit that can be meant.
struct Hit {
    id: Id,
    /// Whether it is one for certain. Otherwise Git has to say it.
    sure: bool,
    /// How many commits Git has passed with this one.
    way: usize,
}

/// Commits in their order for the one who writes them.
struct Part {
    /// The names of the uncertain ones, and how each is written.
    rows: Vec<(Option<Id>, Vec<u8>)>,
    /// It writes the names of those that are hits.
    git: Option<Command>,
    way: usize,
}

/// All Gits share one place in the list of a shallow clone, and the one before has read it.
fn rewind(list: Option<&File>) {
    let _ = list.map(|mut list| list.rewind());
}

/// The commits that this Git names. After an error the next one says it again.
fn named(git: &mut Command, list: Option<&File>) -> Option<Known<()>> {
    rewind(list);
    let said = git.output().ok().filter(|said| said.status.success())?;
    let _ = std::io::stderr().write_all(&said.stderr);
    let ids = said.stdout.split(|&b| b == b'\n').filter_map(hex);
    Some(ids.map(|id| (id, ())).collect())
}

/// Writes these commits, and `count` of them at most. Returns how many Git has passed behind those
/// that are written, how many more are wanted, and whether no Git ended with an error.
fn write(parts: Receiver<Part>, count: Option<usize>, list: Option<&File>) -> (usize, usize, bool) {
    let (mut done, mut left) = (0, count.unwrap_or(usize::MAX));
    loop {
        let mut part = match parts.recv_timeout(LOOK) {
            Ok(part) => Some(part),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return (done, left, true),
        };
        let mut hits = Known::default();
        if let Some(git) = part.as_mut().and_then(|part| part.git.as_mut()) {
            let Some(named) = named(git, list) else {
                return (done, left, false);
            };
            hits = named;
        }
        // Git would only notice that with its next commit, if there is one.
        if done > 0 && crate::caller::unread() {
            std::process::exit(0);
        }
        let Some(part) = part else { continue };
        let rows = part
            .rows
            .iter()
            .filter(|(id, _)| id.is_none_or(|id| hits.contains_key(&id)));
        let rows: Vec<_> = rows.take(left).map(|(_, row)| &row[..]).collect();
        if !rows.is_empty() && !crate::caller::written(&rows.concat()) {
            std::process::exit(128);
        }
        left -= rows.len();
        if left == 0 {
            std::process::exit(0);
        }
        if done > 0 || !rows.is_empty() {
            done = part.way;
        }
    }
}

/// Gets some commits in their order. None is the end.
type Show<'p> = &'p mut dyn FnMut(&[Hit]) -> Option<()>;

/// The commits that can be meant, in Git's order. With a count it stops when so many are certain.
/// `show` gets them as soon as they are found, all but the last ones, which are returned.
fn candidates(
    store: &Store<'_>,
    mut history: History,
    from: Id,
    scope: &Scope<'_>,
    form: &Form<'_>,
    mut rules: Option<Attributes<'_>>,
    mut show: Option<Show<'_>>,
) -> Option<Vec<Hit>> {
    let count = form.count;
    let mut pace = scope.pace;
    let mut readers: Vec<_> = (0..THREADS).map(|_| Reader::new(store)).collect();
    let first = history.node(&mut readers[0], &from)?;
    history.all[first as usize].seen = true;
    // All commits by date, and those that Git goes through.
    let (mut every, mut walk) = (Queue::default(), Queue::default());
    every.push(history.all[first as usize].date, first);
    walk.push(history.all[first as usize].date, first);
    let mut counts = Known::<Option<Count>>::default();
    let (mut found, mut certain) = (Vec::<Hit>::new(), 0);
    // The newest commit can be the only one that is wanted.
    let mut size = if count.is_some() { 1 } else { FIRST };
    // All commits up to here, those that Git passes, and the hits that it has to look at again.
    let (mut looked, mut way, mut again) = (0, 0, 0);
    let lines = matches!(scope.finder, Finder::Lines(_));
    let mut clear = |path: &[u8]| !lines || clear(&mut rules, path);
    loop {
        let mut part = Vec::new();
        // Whether Git is sooner there itself is always decided after the same commits.
        let end = if looked < DENSE {
            size.min(DENSE - looked)
        } else {
            size
        };
        while part.len() < end
            && let Some(node) = every.pop()
        {
            for new in history.climb(&mut readers[0], node)? {
                every.push(history.all[new as usize].date, new);
            }
            part.push(node);
        }
        let readers = &mut readers[..pace.threads()];
        let all_nodes = &history.all;
        // On a busy Mac a new thread waits for its turn, so there are none for a little work. And
        // trees that stand together are often made of each other, so large parts stay large.
        let step = (part.len() / 16).clamp(8, 256);
        let changes = all(readers, part.len(), step, |reader, i| {
            changes(reader, all_nodes, part[i], scope)
        })?;
        for (&node, change) in part.iter().zip(changes) {
            history.all[node as usize].change = Some(change);
        }
        // Git's own way through these commits.
        let mut shown = Vec::new();
        while let Some(node) = walk.next()
            && let Some((_, same)) = &history.all[node as usize].change
        {
            walk.pop();
            let parents = history.all[node as usize].parents.clone();
            let parents = match same {
                Some(same) => parents.get(*same..=*same).unwrap_or_default(),
                None => {
                    way += 1;
                    // Git shows no changes for a commit with several parents.
                    if parents.len() < 2 {
                        shown.push((node, way));
                    }
                    &parents
                }
            };
            for &parent in parents {
                let parent_node = &mut history.all[parent as usize];
                if !std::mem::replace(&mut parent_node.seen, true) {
                    walk.push(parent_node.date, parent);
                }
            }
        }
        let change = |node: u32| &history.all[node as usize].change.as_ref().unwrap().0;
        let changes = shown.iter().map(|&(node, _)| change(node));
        count_all(readers, changes, scope, &mut counts)?;
        // The same lines on both sides, perhaps in other places.
        let mut near = Vec::new();
        // Whether each commit can be a hit, and whether it is one for certain.
        let mut hits = Vec::new();
        for (i, &(node, _)) in shown.iter().enumerate() {
            hits.push(judge(change(node), &counts, &mut clear, |pair| {
                near.push((i, pair))
            })?);
        }
        near.retain(|(i, _)| lines && !hits[*i].0);
        let moved = all(readers, near.len(), 16, |reader, i| {
            let (_, (old, new)) = near[i];
            let texts = reader.read(&old).zip(reader.read(&new));
            Some(texts.is_none_or(|(old, new)| scope.finder.moved(&old.1, &new.1)))
        })?;
        for ((i, _), moved) in near.iter().zip(moved) {
            hits[*i].0 |= moved;
        }
        size = larger(size, readers.len() == FEW, hits.iter().any(|(hit, _)| *hit));
        for (&(node, way), &(hit, sure)) in shown.iter().zip(&hits) {
            let node = &mut history.all[node as usize];
            let (change, _) = node.change.take()?;
            scope.used.fetch_sub(change.size(), Ordering::Relaxed);
            if hit {
                let id = node.id;
                found.push(Hit { id, sure, way });
                again += usize::from(!sure);
                certain += usize::from(sure);
                if count == Some(certain) {
                    return Some(found);
                }
            }
        }
        if walk.next().is_none() {
            return Some(found);
        }
        let before = looked;
        looked += part.len();
        let dense = count.is_none() && before < DENSE && looked >= DENSE && again * 4 > looked;
        if dense {
            return None;
        }
        let Some(show) = &mut show else { continue };
        // Uncertain commits need a Git. In a small history one for all of them costs less.
        scope.read.fetch_add(part.len() * EACH, Ordering::Relaxed);
        let wait = scope.read.load(Ordering::Relaxed) < START;
        let mut now = found.len();
        if let Some(first) = found.iter().position(|hit| !hit.sure) {
            if wait {
                now = first;
            } else {
                scope.read.store(0, Ordering::Relaxed);
            }
        }
        show(&found[..now])?;
        found.drain(..now);
    }
}

/// How many commits come next. On a busy Mac each text that nobody needs in the end takes time from
/// others, and when hits keep coming the last one that is wanted can be near.
fn larger(size: usize, busy: bool, hit: bool) -> usize {
    if busy && hit { size + FIRST } else { size * 2 }.min(MOST)
}

/// Whether no rule says for this path if the file is a text, so that only its bytes decide.
fn clear(rules: &mut Option<Attributes<'_>>, path: &[u8]) -> bool {
    // Whatever the names in a history are, no rules outside of the repository are read.
    let inside = |path: &&str| !path.split('/').any(|part| part == "..");
    let path = std::str::from_utf8(path).ok().filter(inside);
    let said = path.and_then(|path| rules.as_mut()?.of(path));
    said.is_some_and(|said| said.text().is_none() && !said.driver())
}

/// Whether a commit can be a hit, and whether it is one for certain. `clear` says of a path if only
/// the bytes make it a text. `near` gets the files that have it equally often before and after.
/// None when Git can warn about too many other names.
fn judge(
    change: &Change,
    counts: &Known<Option<Count>>,
    mut clear: impl FnMut(&[u8]) -> bool,
    mut near: impl FnMut((Id, Id)),
) -> Option<(bool, bool)> {
    // How many more files are new with these bytes than gone.
    let mut more = Known::default();
    for (old, new, _) in &change.pairs {
        if let Some(id) = old.xor(*new) {
            *more.entry(id).or_insert(0isize) += if old.is_none() { 1 } else { -1 };
        }
    }
    let count = |id: &Option<Id>| id.map_or(Some(Count::default()), |id| counts[&id]);
    // The name of a commit in a submodule can be the one of a text here.
    let (mut hit, mut sure, mut known) = (change.module, false, !change.module);
    // The files that are gone, and the new ones.
    let mut alone = [Vec::new(), Vec::new()];
    for (old, new, path) in &change.pairs {
        let (Some(before), Some(after)) = (count(old), count(new)) else {
            // Git reads such a text, or says what is wrong with it.
            (hit, known) = (true, false);
            continue;
        };
        match (old, new) {
            (Some(_), Some(_)) if before.what != after.what => {
                hit = true;
                sure = sure || !before.unclear && !after.unclear && clear(path);
            }
            (Some(old), Some(new)) if before.what.0 > 0 => near((*old, *new)),
            (Some(_), Some(_)) => {}
            // These only got another name. Git never takes a link for a file.
            (Some(id), None) | (None, Some(id)) if more[id] == 0 && !change.link => {}
            (Some(_), None) => alone[0].push((before, path)),
            (None, _) => alone[1].push((after, path)),
        }
    }
    if alone[0].len() * alone[1].len() >= RENAMES {
        return None;
    }
    let found = alone.iter().flatten().any(|(count, _)| count.what.0 > 0);
    hit |= found;
    if found && known && !sure {
        // Git takes a new file for one that is gone when they are alike, but each of them only
        // once. That is no hit when both have it equally often, or when one is no text. So there is
        // one for certain when more files of a side have no such partner than the other side has
        // files that are no text.
        let (mut sums, mut odd) = (BTreeMap::new(), [0, 0]);
        for (side, files) in alone.iter().enumerate() {
            for (count, path) in files {
                if count.unclear || !clear(path) {
                    odd[side] += 1;
                } else if count.what.0 > 0 {
                    *sums.entry(count.what).or_insert(0isize) += [-1, 1][side];
                }
            }
        }
        let over = |sign: isize| sums.values().map(|sum| (sum * sign).max(0)).sum::<isize>();
        sure = over(-1) > odd[1] || over(1) > odd[0];
    }
    Some((hit, sure && known))
}

/// What a commit changes, and the first of its parents that has the same files.
fn changes(
    reader: &mut Reader<'_>,
    nodes: &[Node],
    node: u32,
    scope: &Scope<'_>,
) -> Option<(Change, Option<usize>)> {
    let node = &nodes[node as usize];
    // Without paths Git goes to every commit.
    let all = scope.paths.0.is_empty();
    let mut compare = |parent: Option<&Id>, first| {
        let mut trees = Trees {
            reader: &mut *reader,
            scope,
            first,
            found: Change::default(),
            names: 0,
        };
        trees.compare([parent, Some(&node.tree)], &mut Vec::new(), all, 0)?;
        Some((trees.any(), trees.found))
    };
    let tree = |parent: &u32| &nodes[*parent as usize].tree;
    if let [_, _, ..] = &node.parents[..] {
        for (i, parent) in node.parents.iter().enumerate().filter(|_| !all) {
            if !compare(Some(tree(parent)), true)?.0 {
                return Some((Change::default(), Some(i)));
            }
        }
        return Some((Change::default(), None));
    }
    let (any, change) = compare(node.parents.first().map(tree), false)?;
    Some((change, (!any && !all).then_some(0)))
}

/// The texts that are not known yet, with their paths. Git makes the texts of a file from each
/// other, mostly each one from the next newer one. So they come one after the other, wherever they
/// are in a pack.
fn unknown<'c>(
    changes: impl Iterator<Item = &'c Change>,
    counts: &mut Known<Option<Count>>,
) -> Option<Vec<(&'c [u8], Id)>> {
    let mut ids = Vec::new();
    for (old, new, path) in changes.flat_map(|change| &change.pairs) {
        for id in [old, new].into_iter().flatten() {
            if let std::collections::hash_map::Entry::Vacant(place) = counts.entry(*id) {
                place.insert(None);
                ids.push((&**path, *id));
            }
        }
        if counts.len() > TEXTS {
            return None;
        }
    }
    ids.sort_by_key(|(path, _)| *path);
    Some(ids)
}

/// Counts in every text that is not known yet. The inner None is one that cannot be read here.
fn count_all<'c>(
    readers: &mut [Reader<'_>],
    changes: impl Iterator<Item = &'c Change>,
    scope: &Scope<'_>,
    counts: &mut Known<Option<Count>>,
) -> Option<()> {
    let ids = unknown(changes, counts)?;
    let step = (ids.len() / 16).clamp(16, 64);
    let found = all(readers, ids.len(), step, |reader, i| {
        let id = &ids[i].1;
        let object = match reader.store().place(id)? {
            Some(place) => reader.at(place),
            None => reader.read(id),
        };
        let text = object.filter(|object| object.0 == BLOB);
        Some(text.map(|object| {
            scope.read.fetch_add(object.1.len(), Ordering::Relaxed);
            scope.finder.count(&object.1)
        }))
    })?;
    for ((_, id), count) in ids.into_iter().zip(found) {
        counts.insert(id, count);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_forms_are_searched() {
        let known = |line: &str| form(&line.split(' ').collect::<Vec<_>>()).is_some();
        for line in [
            "log -Sword",
            "log -S word --oneline -- src",
            "--no-pager -C dir -C sub log --format=%h -Ga|b -- a b",
            "log -n 3 -Sword HEAD~2",
            "log -5 -Sword --stat --date=short",
            "log --reverse -Sword -p",
            "log -Sword --pretty=short --date=iso --color=never --decorate=no --abbrev=9 --stat=80,60",
            "log -Gab -3",
        ] {
            assert!(known(line), "{line}");
        }
        for line in [
            "log",
            "log --oneline -5",
            "log -S",
            "log -Sa -Gb",
            "log -Sa -Sb",
            "log -Sa --all",
            "log -Sa -i",
            "log -Sa --pickaxe-regex",
            "log -Sa --follow -- a",
            "log -Sa --since=1.day",
            "log -Sa --graph",
            "log -Sa -m",
            "log -Sa --format=%S",
            "log -Sa --format=%h%+S",
            "log -Sa --format=%h%d",
            "log -Sa --format=%h%-D",
            "log -Sa --format=%+(decorate:prefix=)",
            "log -Sa --format=%(describe:tags)",
            "log -Sa --decorate",
            "log -Sa --decorate=short",
            "log -Sa one two",
            "log -Sa -3 --reverse",
            "log -Sa -3 -n2",
            "log -Sa -0",
            "log -Sa -99999999999",
            // Git knows no such value and says so, also when it finds nothing.
            "log -Sa --format=x",
            "log -Sa --pretty=",
            "log -Sa --date=bogus",
            "log -Sa --color=x",
            "log -Sa --decorate=x",
            "log -Sa --abbrev=x",
            "log -Sa --stat=9,x",
            "log -Sa --stat=9,9,9,9",
            "log -Sa --name-only --name-status",
            "log -Sa --author=x",
            // The accent is a sign of its own.
            "log -Se\u{301}",
            "-c a=b log -Sa",
            "show -Sa",
        ] {
            assert!(!known(line), "{line}");
        }
    }

    /// Both are made before the first one reads it.
    #[test]
    fn each_git_gets_the_whole_list_of_a_shallow_clone() {
        let mut list = tempfile::tempfile().unwrap();
        writeln!(list, "{}", "1".repeat(40)).unwrap();
        let git = || {
            let mut git = Command::new("/bin/cat");
            git.stdin(list.try_clone().unwrap());
            git
        };
        for mut git in [git(), git()] {
            assert_eq!(named(&mut git, Some(&list)).unwrap().len(), 1);
        }
    }

    #[test]
    fn a_search_writes_some_forms_itself() {
        for (line, own) in [
            ("log -Sa", false),
            ("log -Sa --oneline", true),
            ("log -Sa --oneline --stat", false),
            ("log -Sa -p --oneline", false),
            ("log -Sa --format=%h|%ad|%as|%B --date=short", true),
            ("log -Sa --format=%h|%ad --date=iso", false),
            ("log -Sa --date=short", false),
            ("log -Sa --format=%an", false),
            ("log -Sa --pretty=format:%h", false),
            ("log -Sa --oneline --abbrev=9", false),
        ] {
            let line = line.split(' ').collect::<Vec<_>>();
            assert_eq!(form(&line).unwrap().own(), own, "{line:?}");
        }
    }

    /// Searches that start at the same moment and look at the processors in turns.
    #[test]
    fn many_searches_at_once_share_the_processors() {
        for (searches, most) in [(1, 8), (2, 6), (5, 4), (10, 3), (30, 1)] {
            let mut threads = vec![1; searches];
            for _ in 0..6 {
                let free = 32usize.saturating_sub(threads.iter().sum());
                threads
                    .iter_mut()
                    .for_each(|own| *own = share(*own, free, 32));
                assert!(threads[0] <= most, "{searches}: {threads:?}");
            }
        }
        // Alone it takes most of them soon, also on a small Mac.
        assert_eq!([1, 2, 4].map(|own| share(own, 31, 32)), [2, 4, 7]);
        assert_eq!(share(4, 7, 8), 7);
        assert_eq!(share(8, 0, 32), 1);
    }

    #[test]
    fn a_busy_mac_reads_few_commits_behind_the_last_hit() {
        for (busy, hit, want) in [
            (true, true, [4, 8, 12, 16]),
            (true, false, [4, 8, 16, 32]),
            (false, true, [4, 8, 16, 32]),
        ] {
            let sizes = std::iter::successors(Some(FIRST), |size| Some(larger(*size, busy, hit)));
            assert_eq!(sizes.take(4).collect::<Vec<_>>(), want, "{busy} {hit}");
        }
        assert_eq!(larger(MOST, true, true), MOST);
        assert_eq!(larger(MOST, false, false), MOST);
    }

    #[test]
    fn the_texts_of_a_file_are_read_one_after_the_other() {
        let pair = |(old, new, path): (u8, u8, &str)| -> Pair {
            (Some([old; 20]), Some([new; 20]), path.as_bytes().into())
        };
        let change = |pairs: [(u8, u8, &str); 2]| Change {
            pairs: pairs.map(pair).into(),
            ..Change::default()
        };
        // Two files with three texts each, the newest ones first.
        let changes = [
            change([(12, 11, "b/c"), (22, 21, "a")]),
            change([(13, 12, "b/c"), (23, 22, "a")]),
        ];
        let ids = unknown(changes.iter(), &mut Known::default()).unwrap();
        let ids: Vec<_> = ids.iter().map(|(_, id)| id[0]).collect();
        assert_eq!(ids, [22, 21, 23, 12, 11, 13]);
    }

    #[test]
    fn a_line_must_have_one_of_the_texts_of_a_pattern() {
        for (pattern, want) in [
            ("abc", "abc"),
            ("^abc$", "abc"),
            ("ab|cd", "ab cd"),
            ("abc?d", "ab"),
            ("abc*de", "ab"),
            ("abc+de", "abc"),
            ("ab.cde", "cde"),
            ("ab(xyz|q)c", "ab"),
            ("ab[a-z]cd", "ab"),
            ("a[]x]bcd", "bcd"),
            ("a[^]x]bcd", "bcd"),
            (r"a\.b", "a.b"),
            (r"\$x\(", "$x("),
        ] {
            let found = texts(pattern).map(|all| all.join(&b' '));
            assert_eq!(found.as_deref(), Some(want.as_bytes()), "{pattern}");
        }
        for pattern in [
            "",
            "a",
            "ab|",
            "ab|c",
            "(ab)",
            "ab{2}",
            r"\bab",
            r"ab\d",
            "ab[[:space:]]",
            "ab[a",
            "ab(",
            "(ab",
            "ab)",
            "a?b",
            "\u{e9}ab",
            "ab[\u{e9}]",
            "ab[\n]",
            "ab\\",
        ] {
            assert_eq!(texts(pattern), None, "{pattern}");
        }
    }

    #[test]
    fn a_line_matches_like_in_git() {
        let count = |pattern: &str, text: &str| {
            let mut lines = Vec::new();
            let pattern = Pattern::new(pattern, c"en_US.UTF-8").unwrap();
            pattern.lines(text.as_bytes(), |line, _| {
                lines.push(String::from_utf8(line.to_vec()).unwrap());
                true
            });
            lines.concat()
        };
        // Without its end the last line is another one.
        assert_eq!(count("foo$", "foo\nfoo x\n a foo\nfoo"), "foo\n a foo\nfoo");
        assert_eq!(count("^fo+", "foo\n foo\nfo x\n"), "foo\nfo x\n");
        assert_eq!(count("foo[^x]", "foo\nfoox\nfooy\n"), "fooy\n");
        // A Git without the locale of the caller sees two signs here.
        for (pattern, unclear) in [("foo.bar", true), ("foo..bar", true), ("foo.*bar", false)] {
            let text = "foo\u{e9}bar\nfoo\nbar\n";
            assert_eq!(count(pattern, text), "foo\u{e9}bar\n");
            let finder = Finder::Lines(Pattern::new(pattern, c"en_US.UTF-8").unwrap());
            assert_eq!(finder.count(text.as_bytes()).unclear, unclear, "{pattern}");
        }
    }

    #[test]
    fn equal_lines_at_both_ends_are_no_change() {
        for (old, new, want) in [
            ("a\nb\nc\n", "a\nx\nc\n", ("b\n", "x\n")),
            ("a\nb\n", "a\nb\n", ("", "")),
            ("a\nb", "a\nb\n", ("b", "b\n")),
            ("", "a\n", ("", "a\n")),
            ("ab\nc\n", "b\nc\n", ("ab\n", "b\n")),
            ("b\nc\n", "c\n", ("b\n", "")),
            ("a\na\n", "a\n", ("a\n", "")),
            ("x\nb", "yx\nb", ("x\n", "yx\n")),
        ] {
            let found = middle(old.as_bytes(), new.as_bytes());
            assert_eq!(
                found,
                (want.0.as_bytes(), want.1.as_bytes()),
                "{old:?} {new:?}"
            );
        }
    }

    #[test]
    fn paths_mean_the_same_as_in_git() {
        let paths = |words: &[&str]| Paths::new(words, Path::new("top"));
        let has = |words: &[&str], path: &str| {
            let paths = paths(words).unwrap();
            let folders = path.match_indices('/').map(|(at, _)| &path[..at]);
            let whole = folders.clone().any(|folder| paths.whole(folder.as_bytes()));
            let found = paths.has(path.as_bytes(), false);
            assert!(!whole || found, "{words:?} {path}");
            let entered = folders
                .into_iter()
                .all(|folder| paths.enters(folder.as_bytes()));
            assert!(!found || entered, "{words:?} {path}");
            found
        };
        assert!(has(&["a"], "top/a"));
        assert!(has(&["a"], "top/a/b/c"));
        assert!(!has(&["a"], "top/ab"));
        assert!(!has(&["a/"], "top/a"));
        assert!(has(&["a/"], "top/a/b"));
        assert!(has(&["x", "a/b"], "top/a/b"));
        assert!(!has(&["a/b"], "top/a"));
        let words = paths(&["a/"]).unwrap();
        assert!(words.has(b"top/a", true) && !words.has(b"top/ab", true));
        assert!(has(&["*.c"], "top/a/b.c"));
        assert!(!has(&["*.c"], "a/b.c"));
        assert!(!has(&["a/*.c"], "top/b.c"));
        for word in [
            "..", ".", "a/../b", "/a", "a//b", ":a", "a?", "*a*", "[a]", "\u{e9}", "", "*/",
        ] {
            assert!(paths(&[word]).is_none(), "{word}");
        }
    }
}
