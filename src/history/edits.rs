//! Which lines Git adds and removes between two texts.
//! The shortest change is not always Git's answer: it sets lines aside that are too common, and it
//! stops searching when the texts differ too much. Only the same choices give the same lines.
use std::collections::HashMap;
use std::ops::Range;

/// Lines that come more often than this are common in a text of any length.
const COMMON: usize = 1024;
/// How far Git looks around a common line.
const WINDOW: usize = 100;
/// Equal lines in a row that make a place worth a cut.
const RUN: isize = 20;
/// Changes that Git always tries before it takes a cut that may not be the best.
const PATIENCE: isize = 256;

/// About the square root.
fn root(mut n: usize) -> usize {
    let mut root = 1;
    while n > 0 {
        root <<= 1;
        n >>= 2;
    }
    root
}

/// Lines with their end, so the last one without an end differs from the same text with one.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let end = memchr::memchr(b'\n', rest).map_or(rest.len(), |end| end + 1);
        let (line, next) = rest.split_at(end);
        rest = next;
        (!line.is_empty()).then_some(line)
    })
}

/// The number of lines in a text that has no counterpart.
pub(super) fn all(text: &[u8]) -> usize {
    lines(text).count()
}

/// A text with its changed lines.
pub(super) struct Side<'a> {
    pub(super) lines: Vec<&'a [u8]>,
    /// Equal lines of both texts have the same number.
    numbers: Vec<u32>,
    pub(super) changed: Vec<bool>,
}

/// The lines that Git removes from the old text and those that it adds in the new one.
pub(super) struct Edits<'a> {
    pub(super) old: Side<'a>,
    pub(super) new: Side<'a>,
}

impl<'a> Edits<'a> {
    pub(super) fn new(old: &'a [u8], new: &'a [u8]) -> Self {
        let mut numbers = HashMap::new();
        // How often each different line comes in the old and in the new text.
        let mut known: Vec<[usize; 2]> = Vec::new();
        let mut read = |text, side: usize| {
            let lines: Vec<&'a [u8]> = lines(text).collect();
            let number = |line| {
                let number = *numbers.entry(line).or_insert_with(|| {
                    known.push([0; 2]);
                    known.len() - 1
                });
                known[number][side] += 1;
                number as u32
            };
            Side {
                numbers: lines.iter().copied().map(number).collect(),
                changed: vec![false; lines.len()],
                lines,
            }
        };
        let mut texts = [read(old, 0), read(new, 1)];
        let [old, new] = texts.each_ref().map(|text| &text.numbers[..]);
        let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let (old, new) = (&old[start..], &new[start..]);
        let end = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let sides = [&old[..old.len() - end], &new[..new.len() - end]];
        // The places of the lines that the search compares. All others there have changed.
        let kept = [0, 1].map(|side| {
            let most = root(texts[side].lines.len()).min(COMMON);
            let kinds: Vec<_> = sides[side]
                .iter()
                .map(|&line| match known[line as usize][1 - side] {
                    0 => Kind::Alone,
                    n if n >= most => Kind::Common,
                    _ => Kind::Usual,
                })
                .collect();
            let keep = |at: &usize| match kinds[*at] {
                Kind::Alone => false,
                Kind::Usual => true,
                Kind::Common => !lost(&kinds, *at),
            };
            (0..kinds.len()).filter(keep).collect::<Vec<_>>()
        });
        let lines = [0, 1].map(|side| {
            kept[side]
                .iter()
                .map(|&at| sides[side][at])
                .collect::<Vec<_>>()
        });
        let sizes = sides.map(<[u32]>::len);
        let [old, new] = lines.each_ref().map(Vec::as_slice);
        let mut search = Search {
            old,
            new,
            reach: [(); 2].map(|()| vec![0; old.len() + new.len() + 3]),
            zero: new.len() as isize + 1,
            patience: PATIENCE.max(root(old.len() + new.len() + 3) as isize),
        };
        for side in 0..2 {
            let changed = &mut texts[side].changed;
            changed[start..start + sizes[side]].fill(true);
            kept[side].iter().for_each(|at| changed[start + at] = false);
        }
        search.changes(|side, lines| {
            for at in &kept[side][lines] {
                texts[side].changed[start + at] = true;
            }
        });
        let [old, new] = texts;
        Self { old, new }
    }
}

/// The most columns of an indentation and the most empty lines that Git counts, and how far it
/// moves a group of lines to a better place.
const INDENT: isize = 200;
const BLANKS: isize = 20;
const SLIDE: usize = 100;

/// The columns in front of the first sign of a line, -1 for an empty line.
fn indent(line: &&[u8]) -> isize {
    let mut columns = 0;
    for b in *line {
        match b {
            b' ' => columns += 1,
            b'\t' => columns += 8 - columns % 8,
            b'\r' | b'\n' => {}
            _ => return columns,
        }
        if columns >= INDENT {
            return INDENT;
        }
    }
    -1
}

/// Changed lines can often stand at several places with the same result: when the line behind them
/// is their first one. These are the steps to the place that Git shows. A group is a run of changed
/// lines, often an empty one, at the start, at the end or between two unchanged lines.
impl Side<'_> {
    fn group(&self, start: usize) -> Range<usize> {
        let more = self.changed.iter().skip(start);
        start..start + more.take_while(|changed| **changed).count()
    }

    fn next(&self, group: &mut Range<usize>) -> Option<()> {
        let more = group.end < self.lines.len();
        *group = self.group(more.then_some(group.end + 1)?);
        Some(())
    }

    fn back(&self, group: &mut Range<usize>) -> Option<()> {
        let end = group.start.checked_sub(1)?;
        let before = self.changed[..end].iter().rev();
        *group = end - before.take_while(|changed| **changed).count()..end;
        Some(())
    }

    /// One line down, and together with the lines that it then touches.
    fn down(&mut self, group: &mut Range<usize>) -> bool {
        let Range { start, end } = *group;
        let fits = end < self.lines.len() && self.numbers[start] == self.numbers[end];
        if fits {
            self.changed[start] = false;
            self.changed[end] = true;
            *group = start + 1..self.group(end).end;
        }
        fits
    }

    fn up(&mut self, group: &mut Range<usize>) -> bool {
        let Range { start, end } = *group;
        let fits = start > 0 && self.numbers[start - 1] == self.numbers[end - 1];
        if fits {
            self.changed[start - 1] = true;
            self.changed[end - 1] = false;
            let before = self.changed[..start - 1].iter().rev();
            let more = before.take_while(|changed| **changed).count();
            *group = start - 1 - more..end - 1;
        }
        fits
    }

    /// Moves every group to its place. `other` is the other text.
    fn settle(&mut self, other: &Side<'_>) -> Option<()> {
        let mut group = self.group(0);
        // The group of the other text between the same unchanged lines.
        let mut across = other.group(0);
        loop {
            if !group.is_empty() {
                let (mut size, mut highest, mut beside);
                loop {
                    size = group.len();
                    while self.up(&mut group) {
                        other.back(&mut across)?;
                    }
                    highest = group.end;
                    beside = !across.is_empty();
                    while self.down(&mut group) {
                        other.next(&mut across)?;
                        beside |= !across.is_empty();
                    }
                    if size == group.len() {
                        break;
                    }
                }
                let best = match highest == group.end || beside {
                    true => group.end,
                    false => self.best(highest, group.end, size),
                };
                // Beside changed lines of the other text, or else at the best place.
                while group.end > best || beside && across.is_empty() {
                    if !self.up(&mut group) {
                        return None;
                    }
                    other.back(&mut across)?;
                }
            }
            if self.next(&mut group).is_none() {
                return Some(());
            }
            other.next(&mut across)?;
        }
    }

    /// The end of a group with this many lines that looks best, by the indentation around it.
    fn best(&self, highest: usize, lowest: usize, size: usize) -> usize {
        let first = highest.max(lowest.saturating_sub((size + 1).min(SLIDE)));
        let score = |end: usize| {
            let (above, below) = (self.split(end - size), self.split(end));
            (above.0 + below.0, above.1 + below.1)
        };
        let mut best = (first, score(first));
        for end in first + 1..=lowest {
            let (indent, penalty) = score(end);
            let (known, other) = best.1;
            if 60 * (indent - known).signum() + penalty - other <= 0 {
                best = (end, (indent, penalty));
            }
        }
        best.0
    }

    /// How good it looks to divide the text in front of a line: an indentation and a penalty, both
    /// better when they are small. The numbers are Git's.
    fn split(&self, at: usize) -> (isize, isize) {
        // Empty lines up to the next other one, and the indentation of that one.
        fn near<'a, 'b: 'a>(lines: impl Iterator<Item = &'a &'b [u8]>) -> (isize, isize) {
            let mut blanks = 0;
            for line in lines {
                match indent(line) {
                    -1 => blanks += 1,
                    columns => return (blanks, columns),
                }
                if blanks == BLANKS {
                    return (blanks, 0);
                }
            }
            (blanks, -1)
        }
        let own = self.lines.get(at).map_or(-1, indent);
        let (above, before) = near(self.lines[..at].iter().rev());
        let (more, after) = near(self.lines.iter().skip(at + 1));
        let below = if own == -1 { 1 + more } else { 0 };
        let blanks = above + below;
        let mut penalty = -30 * blanks + 6 * below;
        if before == -1 && above == 0 {
            penalty += 1;
        }
        if at >= self.lines.len() {
            penalty += 21;
        }
        let columns = if own == -1 { after } else { own };
        let beside = |without: isize, with: isize| if blanks == 0 { without } else { with };
        penalty += match (columns, before) {
            (-1, _) | (_, -1) => 0,
            _ if columns == before => 0,
            _ if columns > before => beside(-4, 10),
            // The start of a block, or the end of one.
            _ if after > columns => beside(24, 17),
            _ => beside(23, 17),
        };
        (columns, penalty)
    }
}

impl Edits<'_> {
    /// Moves the changed lines to the places where Git shows them.
    pub(super) fn settle(&mut self) -> Option<()> {
        self.old.settle(&self.new)?;
        self.new.settle(&self.old)
    }

    /// The places where the texts differ: old lines, and the new ones instead of them.
    pub(super) fn parts(&self) -> Vec<[Range<usize>; 2]> {
        let mut parts = Vec::new();
        let mut at = [0, 0];
        while at[0] <= self.old.lines.len() {
            let part = [self.old.group(at[0]), self.new.group(at[1])];
            at = [part[0].end + 1, part[1].end + 1];
            if part.iter().any(|lines| !lines.is_empty()) {
                parts.push(part);
            }
        }
        parts
    }
}

/// Added and removed lines.
pub(super) fn count(old: &[u8], new: &[u8]) -> (usize, usize) {
    let edits = Edits::new(old, new);
    let count = |side: &Side| side.changed.iter().filter(|changed| **changed).count();
    (count(&edits.new), count(&edits.old))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Not in the other text.
    Alone,
    Common,
    Usual,
}

/// A common line between lines that the other text does not have.
fn lost(kinds: &[Kind], at: usize) -> bool {
    let around = |kinds: &mut dyn Iterator<Item = &Kind>| {
        let (mut alone, mut common) = (0, 1);
        for kind in kinds.take(WINDOW) {
            match kind {
                Kind::Alone => alone += 1,
                Kind::Common => common += 1,
                Kind::Usual => break,
            }
        }
        (alone, common)
    };
    let before = around(&mut kinds[..at].iter().rev());
    let after = around(&mut kinds[at + 1..].iter());
    before.0 > 0 && after.0 > 0 && 3 * (before.1 + after.1) < before.0 + after.0
}

/// Myers' search from both ends of the texts at once.
struct Search<'a> {
    old: &'a [u32],
    new: &'a [u32],
    /// For each diagonal the farthest old line, from the start and from the end.
    reach: [Vec<isize>; 2],
    /// The place of the diagonal of the corner.
    zero: isize,
    patience: isize,
}

struct Part {
    old: Range<usize>,
    new: Range<usize>,
    /// Search until the shortest change is found.
    whole: bool,
}

impl Search<'_> {
    /// Calls `changed` with 0 and old lines or with 1 and new ones.
    fn changes(&mut self, mut changed: impl FnMut(usize, Range<usize>)) {
        let mut parts = vec![Part {
            old: 0..self.old.len(),
            new: 0..self.new.len(),
            whole: false,
        }];
        while let Some(Part {
            mut old,
            mut new,
            whole,
        }) = parts.pop()
        {
            while !old.is_empty() && !new.is_empty() && self.old[old.start] == self.new[new.start] {
                old.start += 1;
                new.start += 1;
            }
            while !old.is_empty()
                && !new.is_empty()
                && self.old[old.end - 1] == self.new[new.end - 1]
            {
                old.end -= 1;
                new.end -= 1;
            }
            if old.is_empty() || new.is_empty() {
                changed(0, old);
                changed(1, new);
                continue;
            }
            let (at, to, whole) = self.cut(&old, &new, whole);
            parts.push(Part {
                old: old.start..at,
                new: new.start..to,
                whole: whole[0],
            });
            parts.push(Part {
                old: at..old.end,
                new: to..new.end,
                whole: whole[1],
            });
        }
    }

    /// A place in both texts to divide the search, and which of the two parts to search whole.
    /// Both sides count from their own corner: `i` old lines and `i - d` new lines on diagonal `d`.
    fn cut(
        &mut self,
        old: &Range<usize>,
        new: &Range<usize>,
        whole: bool,
    ) -> (usize, usize, [bool; 2]) {
        let (n, m) = (old.len() as isize, new.len() as isize);
        let line = |side: usize, i: isize, k: isize| match side {
            0 => (
                self.old[old.start + i as usize],
                self.new[new.start + k as usize],
            ),
            _ => (
                self.old[old.end - 1 - i as usize],
                self.new[new.end - 1 - k as usize],
            ),
        };
        let equal = |side, i, k| {
            let (old, new) = line(side, i, k);
            old == new
        };
        let place = |side, i: isize, k: isize| match side {
            0 => (old.start + i as usize, new.start + k as usize),
            _ => (old.end - i as usize, new.end - k as usize),
        };
        let zero = self.zero;
        let at = |d: isize| (zero + d) as usize;
        let (mut low, mut high) = ([0; 2], [0; 2]);
        // The order in which Git visits the diagonals decides between equal ones.
        let order = |side: usize, low: isize, high: isize| {
            (0..=(high - low) / 2).map(move |step| {
                if side == 0 {
                    high - 2 * step
                } else {
                    low + 2 * step
                }
            })
        };
        let reach = &mut self.reach;
        reach[0][at(0)] = 0;
        reach[1][at(0)] = 0;
        let mut cost = 0;
        loop {
            cost += 1;
            let mut long = false;
            for side in 0..2 {
                // One diagonal more at each end, or one less at the border of the texts.
                if low[side] > -m {
                    low[side] -= 1;
                    reach[side][at(low[side] - 1)] = -1;
                } else {
                    low[side] += 1;
                }
                if high[side] < n {
                    high[side] += 1;
                    reach[side][at(high[side] + 1)] = -1;
                } else {
                    high[side] -= 1;
                }
                for d in order(side, low[side], high[side]) {
                    let (before, after) = (reach[side][at(d - 1)], reach[side][at(d + 1)]);
                    let start = if before >= after { before + 1 } else { after };
                    let mut i = start;
                    while i < n && i - d < m && equal(side, i, i - d) {
                        i += 1;
                    }
                    long |= i - start > RUN;
                    reach[side][at(d)] = i;
                    // The same diagonal from the other corner. The sides meet on the first one when
                    // the lengths differ by an odd number, else on the second.
                    let (other, across) = (1 - side, n - m - d);
                    if (n - m) & 1 == 1 - side as isize
                        && (low[other]..=high[other]).contains(&across)
                        && i + reach[other][at(across)] >= n
                    {
                        let (old, new) = place(side, i, i - d);
                        return (old, new, [true; 2]);
                    }
                }
            }
            if whole {
                continue;
            }
            for side in 0..2 {
                if !long || cost <= PATIENCE {
                    break;
                }
                let mut best = (0, 0, 0);
                for d in order(side, low[side], high[side]) {
                    let i = reach[side][at(d)];
                    let k = i - d;
                    let gain = i + k - d.abs();
                    if gain > 4 * cost
                        && gain > best.0
                        && (RUN..n).contains(&i)
                        && (RUN..m).contains(&k)
                        && (1..=RUN).all(|back| equal(side, i - back, k - back))
                    {
                        best = (gain, i, k);
                    }
                }
                if best.0 > 0 {
                    let (old, new) = place(side, best.1, best.2);
                    return (old, new, [side == 0, side == 1]);
                }
            }
            if cost >= self.patience {
                let best = [0, 1].map(|side| {
                    let mut best = (-1, 0, 0);
                    for d in order(side, low[side], high[side]) {
                        let i = reach[side][at(d)].min(n).min(m + d);
                        if 2 * i - d > best.0 {
                            best = (2 * i - d, i, i - d);
                        }
                    }
                    best
                });
                let side = usize::from(best[0].0 <= best[1].0);
                let (old, new) = place(side, best[side].1, best[side].2);
                return (old, new, [side == 0, side == 1]);
            }
        }
    }
}
