//! How many lines Git adds and removes between two texts.
//! The shortest change is not always Git's answer: it sets lines aside that are too common, and it
//! stops searching when the texts differ too much. Only the same choices give the same numbers.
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

/// Added and removed lines.
pub(super) fn count(old: &[u8], new: &[u8]) -> (usize, usize) {
    let mut numbers = HashMap::new();
    // How often each different line comes in the old and in the new text.
    let mut known: Vec<[usize; 2]> = Vec::new();
    let mut read = |text, side: usize| -> Vec<u32> {
        let number = |line| {
            let number = *numbers.entry(line).or_insert_with(|| {
                known.push([0; 2]);
                known.len() - 1
            });
            known[number][side] += 1;
            number as u32
        };
        lines(text).map(number).collect()
    };
    let texts = [read(old, 0), read(new, 1)];
    let [old, new] = [&texts[0][..], &texts[1][..]];
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let sides = [&old[..old.len() - end], &new[..new.len() - end]];
    let kept = [0, 1].map(|side| {
        let most = root(texts[side].len()).min(COMMON);
        let kinds: Vec<_> = sides[side]
            .iter()
            .map(|&line| match known[line as usize][1 - side] {
                0 => Kind::Alone,
                n if n >= most => Kind::Common,
                _ => Kind::Usual,
            })
            .collect();
        let keep = |at: usize| match kinds[at] {
            Kind::Alone => false,
            Kind::Usual => true,
            Kind::Common => !lost(&kinds, at),
        };
        let lines = sides[side].iter().enumerate();
        lines
            .filter(|(at, _)| keep(*at))
            .map(|(_, line)| *line)
            .collect::<Vec<_>>()
    });
    let [old, new] = [&kept[0][..], &kept[1][..]];
    let mut search = Search {
        old,
        new,
        reach: [(); 2].map(|()| vec![0; old.len() + new.len() + 3]),
        zero: new.len() as isize + 1,
        patience: PATIENCE.max(root(old.len() + new.len() + 3) as isize),
    };
    let (added, removed) = search.changes();
    let aside = |side: usize| sides[side].len() - kept[side].len();
    (added + aside(1), removed + aside(0))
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
    fn changes(&mut self) -> (usize, usize) {
        let (mut added, mut removed) = (0, 0);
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
                added += new.len();
                removed += old.len();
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
        (added, removed)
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
