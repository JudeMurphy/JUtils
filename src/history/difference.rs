//! `git diff` without starting Git. First the files that differ between commits, the index and the
//! working tree, then what the command shows of them. None leaves the whole call to the selected Git
//! before any output, also when that one would write its index.
use super::edits::Edits;
use super::entries::{Entries, LINK};
use super::patch::patch;
use super::picture::{Content, Row, columns, content, picture, text};
use super::places::Places;
use super::state::{Kind, linked};
use super::status::{Call, Caller, Change, Inside, Tree, blob, front, open, shared, whole};
use super::*;
use crate::files::privacy::private;
use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The answer waits until all files are read.
const TOTAL: usize = 32 << 20;
/// What the texts in work at the same time may take, each line with its place in the lists. Git
/// needs less for more than that.
const ROOM: usize = 64 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Show {
    /// The lines that changed and so many around them.
    Text(usize),
    Stat,
    Names,
    /// Names behind the letter for the kind of change.
    Kinds,
    /// Nothing, unless a new line has a mistake that Git reports.
    Check,
    /// Only the exit code.
    Nothing,
}

/// The words behind `git diff`.
pub(crate) struct Form<'a> {
    folder: PathBuf,
    show: Show,
    /// The exit code says whether something differs.
    code: bool,
    /// The index instead of the files.
    staged: bool,
    /// Git looks for a new file among those that are gone.
    renames: bool,
    /// Commits, and without `--` also paths.
    words: Vec<&'a str>,
    paths: Option<Vec<&'a str>>,
    /// So many words stand in front of the last option.
    early: usize,
}

/// None for everything else than the forms known here.
pub(crate) fn form<'a>(args: &[&'a str]) -> Option<Form<'a>> {
    let (folder, _, rest) = front(args);
    let ["diff", rest @ ..] = rest else {
        return None;
    };
    let (rest, paths) = match rest.iter().position(|word| *word == "--") {
        Some(at) => (&rest[..at], Some(rest[at + 1..].to_vec())),
        None => (rest, None),
    };
    let (mut code, mut staged, mut renames) = (false, false, true);
    let (mut words, mut early, mut shows) = (Vec::new(), 0, Vec::new());
    let mut around = None;
    for &word in rest {
        let lines = word.strip_prefix("-U").or(word.strip_prefix("--unified="));
        match word {
            "-p" | "-u" | "--patch" => around = around.or(Some(3)),
            _ if let Some(lines) = lines => {
                let digits = lines.len() < 5 && lines.bytes().all(|b| b.is_ascii_digit());
                around = Some(lines.parse().ok().filter(|_| digits)?);
            }
            "--stat" => shows.push(Show::Stat),
            "--name-only" => shows.push(Show::Names),
            "--name-status" => shows.push(Show::Kinds),
            "--check" => shows.push(Show::Check),
            "--quiet" => shows.push(Show::Nothing),
            "--exit-code" => code = true,
            "--cached" | "--staged" => staged = true,
            "--no-renames" => renames = false,
            "--no-color" | "--no-ext-diff" => {}
            _ if word.starts_with('-') => return None,
            _ => {
                words.push(word);
                continue;
            }
        }
        early = words.len();
    }
    if shows.is_empty() || around.is_some() {
        shows.push(Show::Text(around.unwrap_or(3)));
    }
    let show = shows[0];
    shows.iter().all(|other| *other == show).then_some(Form {
        folder,
        show,
        code: code || show == Show::Nothing,
        staged,
        renames,
        words,
        paths,
        early,
    })
}

/// A file as a commit or the index has it: its mode and its object.
type Stored = (u32, Id);

/// The new side of a file.
#[derive(Clone, Copy, PartialEq)]
enum New {
    Gone,
    Stored(Stored),
    /// In the working tree, with its row in the index.
    Local(usize, Change),
}

/// A file that differs, or that only its content can tell about.
pub(super) struct Pair {
    old: Option<Stored>,
    new: New,
}

impl Pair {
    /// The letter for the kind of change. None for a file that became a link, or a link that became
    /// a file.
    pub(super) fn kind(&self) -> Option<char> {
        match (self.old, self.new) {
            (None, _) => Some('A'),
            (_, New::Gone) => Some('D'),
            (Some((old, _)), New::Stored((new, _))) if (old == LINK) != (new == LINK) => None,
            _ => Some('M'),
        }
    }
}

impl Show {
    /// Whether the names of the objects on both sides are enough.
    fn known(self, pair: &Pair) -> bool {
        matches!(self, Self::Names | Self::Kinds) && !matches!(pair.new, New::Local(..))
    }
}

/// Whether Git would look for a new file among those that are gone.
pub(super) fn moved<'a>(files: impl Iterator<Item = &'a Pair> + Clone) -> bool {
    files.clone().any(|pair| pair.old.is_none()) && files.clone().any(|pair| pair.new == New::Gone)
}

/// Where the names of a folder are listed.
#[derive(Clone, Copy)]
pub(super) enum List {
    Commit(Id),
    Index(usize),
}

/// A name in a folder, with a slash at its end when it is one itself. So both lists have the same
/// order.
struct Item {
    name: String,
    file: Option<Stored>,
    list: Option<List>,
}

/// Compares a commit with another one or with the index.
pub(super) struct Compare<'a> {
    objects: &'a Objects,
    entries: &'a Entries<'a>,
    /// The tree of each folder in the index, where Git noted it.
    trees: OnceCell<Vec<Option<Id>>>,
    places: &'a Places,
    /// How many bytes of folders may still come. A few objects can stand for a tree without an end.
    left: usize,
    pub(super) files: BTreeMap<String, Pair>,
}

impl<'a> Compare<'a> {
    pub(super) fn new(
        repo: &'a Repository,
        entries: &'a Entries<'a>,
        places: &'a Places,
    ) -> Option<Self> {
        Some(Self {
            objects: repo.objects()?,
            entries,
            trees: OnceCell::new(),
            places,
            left: LARGEST,
            files: BTreeMap::new(),
        })
    }

    fn tree(&self, list: Option<List>) -> Option<Id> {
        match list? {
            List::Commit(tree) => Some(tree),
            // Mostly nothing is staged, and then nobody needs the others.
            List::Index(0) => self.entries.tree(),
            List::Index(folder) => self.trees.get_or_init(|| self.entries.trees())[folder],
        }
    }

    fn items(&mut self, list: Option<List>) -> Option<Vec<Item>> {
        let mut all = Vec::new();
        match list {
            None => {}
            Some(List::Commit(tree)) => {
                let (kind, data) = self.objects.read(&tree)?;
                if kind != TREE {
                    return None;
                }
                self.left = self.left.checked_sub(data.len())?;
                for (mode, name, id) in items(&data)? {
                    let folder = mode == FOLDER;
                    if mode == OTHER {
                        return None;
                    }
                    all.push(Item {
                        name: format!("{name}{}", if folder { "/" } else { "" }),
                        file: (!folder).then_some((mode, id)),
                        list: folder.then_some(List::Commit(id)),
                    });
                }
            }
            Some(List::Index(folder)) => {
                let entries = self.entries;
                let start = entries.folders[folder].names();
                all.extend(entries.files(folder).iter().map(|&row| {
                    let entry = entries.entry(row as usize);
                    Item {
                        name: entry.path()[start..].to_owned(),
                        file: Some((entry.mode(), entry.id())),
                        list: None,
                    }
                }));
                all.extend(entries.below(folder).iter().map(|&folder| Item {
                    name: format!("{}/", &entries.folders[folder as usize].path[start..]),
                    file: None,
                    list: Some(List::Index(folder as usize)),
                }));
            }
        }
        all.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Some(all)
    }

    /// `folder` is empty or ends with a slash.
    pub(super) fn run(&mut self, old: Option<List>, new: Option<List>, folder: &str) -> Option<()> {
        // The system takes no longer path, and each folder needs its room on the stack.
        if folder.len() > 1024 {
            return None;
        }
        if self.tree(old).is_some() && self.tree(old) == self.tree(new) {
            return Some(());
        }
        let mut old = self.items(old)?.into_iter().peekable();
        let mut new = self.items(new)?.into_iter().peekable();
        loop {
            let order = match (old.peek(), new.peek()) {
                (Some(old), Some(new)) => old.name.cmp(&new.name),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => return Some(()),
            };
            let old = if order.is_le() { old.next() } else { None };
            let new = if order.is_ge() { new.next() } else { None };
            let path = format!("{folder}{}", old.as_ref().or(new.as_ref())?.name);
            let list = |item: &Option<Item>| item.as_ref()?.list;
            let file = |item: &Option<Item>| item.as_ref()?.file;
            if path.ends_with('/') {
                if self.places.lead(&path) {
                    self.run(list(&old), list(&new), &path)?;
                }
            } else if file(&old) != file(&new) && self.places.hold(&path) {
                let pair = Pair {
                    old: file(&old),
                    new: file(&new).map_or(New::Gone, New::Stored),
                };
                self.files.insert(path, pair);
            }
        }
    }
}

/// One side of a file with its bytes.
pub(super) struct Side {
    pub(super) mode: u32,
    id: Id,
    pub(super) data: Vec<u8>,
}

/// Both sides of a file that differs, and what its attributes say about it.
pub(super) struct Both<'a> {
    pub(super) path: &'a str,
    pub(super) old: Option<Side>,
    pub(super) new: Option<Side>,
    pub(super) said: Content,
    /// Git sees by the names of the objects that the bytes are the same. It has none for a file
    /// that changed in the working tree.
    same: bool,
}

/// The files that differ, and where their bytes are.
struct Work<'a> {
    entries: &'a Entries<'a>,
    objects: &'a Objects,
    files: Vec<(String, Pair, Content)>,
    threads: usize,
    /// Somebody asks for the exit code.
    code: bool,
    /// What the files in work take now.
    taken: AtomicUsize,
}

impl Work<'_> {
    /// A file as it is now, and whether its entry has this content. The inner None is one that does
    /// not differ after all.
    fn local(
        &self,
        row: usize,
        change: Change,
        said: Content,
        old: Option<Stored>,
    ) -> Option<Option<(Side, bool)>> {
        let entry = self.entries.entry(row);
        let (mode, data) = content(entry, said)?;
        let id = blob(&data)?;
        // Git asks the content of a file that is as old as the index.
        let named = change == Change::Recent && (entry.mode(), entry.id()) == (mode, id);
        if old == Some((mode, id)) {
            // It writes its index when a file was only touched.
            return named.then_some(None);
        }
        Some(Some((Side { mode, id, data }, named)))
    }

    /// Whether a file differs, for an answer without its lines. Like Git this reads a file only when
    /// its kind and its size are the old ones.
    fn differs(&self, at: usize) -> Option<bool> {
        let (path, pair, said) = &self.files[at];
        let New::Local(row, change) = pair.new else {
            return Some(true);
        };
        let entry = self.entries.entry(row);
        let now = linked(entry.name())??;
        let kind = match now.kind {
            Kind::Link => LINK,
            Kind::File if now.mode & 0o100 != 0 => 0o100755,
            Kind::File => 0o100644,
            _ => return None,
        };
        let same = match pair.old {
            None => false,
            Some((mode, id)) => {
                let size = self.objects.size(&id)?;
                mode == kind && (said.ends || size as u64 == now.size)
            }
        };
        if !same {
            return Some(true);
        }
        if private(path) {
            return None;
        }
        Some(self.local(row, change, *said, pair.old)?.is_some())
    }

    /// The inner None is a file that does not differ after all.
    fn both(&self, at: usize) -> Option<Option<Both<'_>>> {
        let (path, pair, said) = &self.files[at];
        if private(path) {
            return None;
        }
        let stored = |(mode, id): Stored| {
            let data = self.objects.blob(&id, LARGEST)?;
            Some(Side { mode, id, data })
        };
        let mut named = true;
        let new = match pair.new {
            New::Gone => None,
            New::Stored(file) => Some(stored(file)?),
            New::Local(row, change) => match self.local(row, change, *said, pair.old)? {
                None => return Some(None),
                Some((side, known)) => {
                    named = known;
                    Some(side)
                }
            },
        };
        let old = match pair.old {
            None => None,
            Some(file) => Some(stored(file)?),
        };
        // A file that became a link is two changes.
        let link = |side: &Option<Side>| side.as_ref().map(|side| side.mode == LINK);
        if old.is_some() && new.is_some() && link(&old) != link(&new) {
            return None;
        }
        let id = |side: &Option<Side>| side.as_ref().map(|side| side.id);
        Some(Some(Both {
            path,
            same: named && id(&old) == id(&new),
            old,
            new,
            said: *said,
        }))
    }

    /// What `make` says about each file that differs, on several threads when there are many.
    fn each<'b, T: Send>(&'b self, make: impl Fn(Both<'b>) -> Option<T> + Sync) -> Option<Vec<T>> {
        let run = |at: Range<usize>, made: &mut Vec<(usize, T)>| {
            if let Some(both) = self.both(at.start)? {
                let sides = [&both.old, &both.new].into_iter().flatten();
                let rooms = sides.map(|side| match side.data.len() {
                    // Counting costs more than it helps.
                    small @ ..0x10000 => 33 * small,
                    large => large + 32 * memchr::memchr_iter(b'\n', &side.data).count(),
                });
                let room: usize = rooms.sum();
                if self.taken.fetch_add(room, Relaxed) + room > ROOM {
                    return None;
                }
                made.push((at.start, make(both)?));
                self.taken.fetch_sub(room, Relaxed);
            }
            Some(())
        };
        let count = self.files.len();
        let made = shared(count, 1, self.threads.min(count), || Some(()), run)?;
        let mut made: Vec<_> = made.into_iter().flatten().collect();
        made.sort_unstable_by_key(|made| made.0);
        Some(made.into_iter().map(|made| made.1).collect())
    }

    /// Whether something differs, and the answer. `size` is the usual one of a short name, or the
    /// width of the picture.
    fn answer(&self, show: Show, size: usize) -> Option<(bool, Vec<u8>)> {
        match show {
            Show::Text(around) => {
                let sum = AtomicUsize::new(0);
                let texts = self.each(|both| {
                    let name = |side: &Option<Side>| {
                        let id = side.as_ref().map_or([0; 20], |side| side.id);
                        let mut name = super::text(&id);
                        name.truncate(self.objects.short(&id, size)?);
                        Some(name)
                    };
                    let mut out = Vec::new();
                    patch(
                        &mut out,
                        &both,
                        [name(&both.old)?, name(&both.new)?],
                        around,
                    )?;
                    let all = sum.fetch_add(out.len(), Relaxed) + out.len();
                    (all <= TOTAL).then_some(out)
                })?;
                Some((!texts.is_empty(), texts.concat()))
            }
            Show::Stat => {
                let rows = self.each(|both| {
                    let sides = [both.old, both.new].map(|side| side.map(|side| side.data));
                    let sides = sides.each_ref().map(Option::as_deref);
                    Some(Row::new(both.path, both.said, sides, both.same))
                })?;
                Some((!rows.is_empty(), picture(&rows, size).into_bytes()))
            }
            Show::Check => {
                let clean = self.each(|both| clean(&both).then_some(()))?;
                Some((!clean.is_empty(), Vec::new()))
            }
            Show::Nothing => {
                // Git looks at all files here too, and writes its index when one was only touched.
                let count = self.files.len();
                let run = |at: Range<usize>, first: &mut Option<usize>| {
                    if self.differs(at.start)? {
                        first.get_or_insert(at.start);
                    }
                    Some(())
                };
                let first = shared(count, 1, self.threads.min(count), || Some(()), run)?;
                let first = first.into_iter().flatten().min();
                if let Some(at) = first {
                    // For its exit code Git reads both sides, and complains when it cannot.
                    self.both(at)?;
                }
                Some((first.is_some(), Vec::new()))
            }
            Show::Names | Show::Kinds => {
                let mut out = String::new();
                for (at, (path, pair, _)) in self.files.iter().enumerate() {
                    if !show.known(pair) && !self.differs(at)? {
                        continue;
                    }
                    if self.code {
                        self.both(at)?;
                    }
                    if show == Show::Kinds {
                        out.extend([pair.kind()?, '\t']);
                    }
                    out += path;
                    out.push('\n');
                }
                Some((!out.is_empty(), out.into_bytes()))
            }
        }
    }
}

/// Whether Git reports nothing about the new lines of a file.
fn clean(both: &Both<'_>) -> bool {
    let Some(new) = &both.new else {
        return true;
    };
    if !text(both.said, [Some(&new.data[..]), None]) {
        return true;
    }
    let old = both.old.as_ref().map_or(&[][..], |old| &old.data);
    let edits = Edits::new(old, &new.data);
    let space = |b: &u8| b" \t\r\n".contains(b);
    let mistake = |line: &[u8]| {
        let body = line.strip_suffix(b"\n").unwrap_or(line);
        let start = body.iter().take_while(|b| b" \t".contains(b)).count();
        // Git ends the last line before it looks.
        let mark = line.len() >= 7
            && b"<=>|".contains(&line[0])
            && line[..7].iter().all(|b| *b == line[0])
            && line.get(7).is_none_or(space);
        body.last().is_some_and(space)
            || memchr::memmem::find(&body[..start], b" \t").is_some()
            || mark
    };
    let new = &edits.new;
    let mut lines = new.lines.iter().zip(&new.changed);
    if lines.any(|(line, changed)| *changed && mistake(line)) {
        return false;
    }
    // More empty lines at the end than before. Git does not count all of them in a short text.
    let empty = |lines: &[&[u8]]| {
        let lines = lines.iter().rev();
        lines.take_while(|line| line.iter().all(space)).count()
    };
    empty(&new.lines) <= edits.old.lines.get(1..).map_or(0, empty)
}

/// Splits the words into commits and paths, as Git does without a `--`.
fn split<'a>(call: &Call, words: &mut Vec<&'a str>, early: usize) -> Option<Vec<&'a str>> {
    let there = |word: &str| there(&call.folder.join(word));
    let mut count = 0;
    while let Some(word) = words.get(count)
        && !call.repo.no_object(word)?
    {
        // Git wants to know which of both it is.
        if there(word)? {
            return None;
        }
        count += 1;
    }
    let paths = words.split_off(count);
    // An option behind a path is an error.
    let late = !paths.is_empty() && early > count;
    let known = |path: &&str| path.contains(['*', '?']) || there(path) == Some(true);
    (!late && paths.iter().all(known)).then_some(paths)
}

/// The trees of both sides. None in the second place is the index or the working tree, and without
/// a first one the index is the old side.
fn trees(repo: &Repository, commits: &[&str], staged: bool) -> Option<[Option<Id>; 2]> {
    let commit = |word: &str| {
        let word = if word.is_empty() { "HEAD" } else { word };
        repo.commit(repo.named(word)?)
    };
    let tree = |word: &str| {
        let tree = commit(word)?.tree()?;
        // Git reads it also when nothing differs, and ends when it cannot.
        (repo.objects()?.read(&tree)?.0 == TREE).then_some(Some(tree))
    };
    let both = |one: &str, two: &str| {
        let trees = [tree(one)?, tree(two)?];
        (!staged).then_some(trees)
    };
    match commits {
        [] if staged => Some([tree("HEAD")?, None]),
        [] => Some([None; 2]),
        // This one is the folder above.
        [".."] => None,
        [one, two] => both(one, two),
        [word] => match word.split_once("..") {
            None => Some([tree(word)?, None]),
            Some((one, two)) => match two.strip_prefix('.') {
                None => both(one, two),
                Some(two) => {
                    let base = repo.base(commit(one)?.id, commit(two)?.id)?;
                    both(&super::text(&base), two)
                }
            },
        },
        _ => None,
    }
}

/// The exit code and the answer. `selected` is the program for a call that goes to Git.
pub(crate) fn read(args: &[&str], selected: &mut Option<&'static str>) -> Option<(u8, Vec<u8>)> {
    read_for(Caller::new()?, args, selected)
}

pub(crate) fn read_for(
    caller: Caller<'_>,
    args: &[&str],
    selected: &mut Option<&'static str>,
) -> Option<(u8, Vec<u8>)> {
    let form = form(args)?;
    let call = Call::new(caller, &form.folder)?;
    *selected = call.direct();
    let (repo, show, mut words) = (&call.repo, form.show, form.words);
    let paths = match form.paths {
        Some(paths) => paths,
        None => split(&call, &mut words, form.early)?,
    };
    let [old, new] = trees(repo, &words, form.staged)?;
    let index = open(&repo.own.join("index"))??;
    let data = whole(&index)?;
    let entries = &Entries::read(&data)?;
    let places = Places::new(&paths, &call.from()?, &repo.tree, "")?;
    let renames = form.renames && show != Show::Nothing;
    let mut files = BTreeMap::new();
    let mut first = || {
        let new = new.map_or(List::Index(0), List::Commit);
        if let Some(old) = old {
            let mut compare = Compare::new(repo, entries, &places)?;
            compare.run(Some(List::Commit(old)), Some(new), "")?;
            files = compare.files;
        } else if !missing(&repo.common.join("objects/info/alternates")) {
            // Git names a folder of that list that is gone, also when it needs no object.
            return None;
        }
        // Known early, this ends the look at the files too.
        (!renames || !moved(files.values())).then_some(())
    };
    let _inside = Inside::new(&call)?;
    let wanted = |row: usize| places.hold(entries.entry(row).path());
    let tree = Tree::new(entries, &index, false, false)?;
    let changes = if form.staged || new.is_some() {
        first()?;
        Vec::new()
    } else {
        tree.changes(tree.folders(wanted), first)?
    };
    for (row, change) in changes.into_iter().filter(|change| wanted(change.0)) {
        let entry = entries.entry(row);
        let path = entry.path().to_owned();
        let index = Some((entry.mode(), entry.id()));
        let old = files.get(&path).map_or(index, |pair| pair.old);
        let new = match change {
            // Neither the commit nor the working tree has this one.
            Change::Deleted if old.is_none() => {
                files.remove(&path);
                continue;
            }
            Change::Deleted => New::Gone,
            _ => New::Local(row, change),
        };
        files.insert(path, Pair { old, new });
    }
    if renames && moved(files.values()) {
        return None;
    }
    let mut attributes = None;
    let mut ready = Vec::new();
    for (path, pair) in files {
        // Git writes a part of its answer into this file before it reads it.
        if matches!((show, pair.new), (Show::Text(_), New::Local(..)))
            && call.output.is_some()
            && fs::metadata(&path)
                .ok()
                .map(|file| (file.dev(), file.ino()))
                == call.output
        {
            return None;
        }
        let mut said = Content::default();
        // For an exit code Git reads the attributes too, and can complain about them.
        if form.code || !show.known(&pair) {
            if attributes.is_none() {
                attributes = Some(call.attributes(entries)?);
            }
            // They are for files, but Git reads them for a link too and can complain.
            let found = attributes.as_mut()?.of(&path)?;
            let mode = match pair.new {
                New::Local(row, _) => entries.entry(row).mode(),
                New::Stored((mode, _)) => mode,
                New::Gone => pair.old?.0,
            };
            if mode != LINK {
                said = found;
            }
            // Another driver has other words for functions.
            if said.driver() && matches!(show, Show::Text(_)) {
                return None;
            }
        }
        ready.push((path, pair, said));
    }
    if ready.is_empty() {
        return Some((0, Vec::new()));
    }
    let work = Work {
        entries,
        objects: repo.objects()?,
        files: ready,
        threads: tree.threads,
        code: form.code,
        taken: AtomicUsize::new(0),
    };
    let size = match show {
        Show::Text(_) => repo.length()?,
        Show::Stat => columns(&call.vars)?,
        _ => 0,
    };
    let (changed, answer) = work.answer(show, size)?;
    Some((u8::from(form.code && changed), answer))
}
