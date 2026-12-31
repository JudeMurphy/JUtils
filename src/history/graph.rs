//! Git's commit-graph: the parents, dates and trees of commits, without their objects.
//! None for a file that is not in the usual form.
use super::status::digest;
use super::{Id, hex, opened};
use std::io::{ErrorKind, Read};
use std::ops::Range;
use std::path::Path;

/// More than a million commits.
const LARGEST: u64 = 128 << 20;
/// "No parent" in a row.
const NONE: u32 = 0x7000_0000;
const LAST: u32 = 1 << 31;

struct Layer {
    data: Vec<u8>,
    /// The commits of the files before this one, which it continues.
    below: u32,
    count: u32,
    /// Where the parts start: the numbers of names, the names, the rows and more parents.
    counts: usize,
    names: usize,
    rows: usize,
    parents: Range<usize>,
}

/// One file, or a chain of them.
#[derive(Default)]
pub(super) struct Graph(Vec<Layer>);

pub(super) struct Row {
    pub(super) tree: Id,
    pub(super) date: u64,
    /// Their numbers.
    pub(super) parents: Vec<u32>,
}

/// The inner None is a missing file.
fn whole(path: &Path) -> Option<Option<Vec<u8>>> {
    let (mut file, len) = match opened(path) {
        Ok(found) => found,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    if len > LARGEST {
        return None;
    }
    let mut data = vec![0; len as usize];
    file.read_exact(&mut data).ok()?;
    Some(Some(data))
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

impl Layer {
    /// `before` are the names of the files that it continues, the first one at the start.
    fn read(data: Vec<u8>, below: u32, before: &[Id]) -> Option<Self> {
        let end = data.len().checked_sub(20)?;
        if data.get(..6)? != b"CGPH\x01\x01" || usize::from(data[7]) != before.len() {
            return None;
        }
        // Git does not look at the sum and goes its own way through a damaged file.
        if digest(&data[..end])? != data[end..] {
            return None;
        }
        let place = |row: usize| {
            let at = data.get(12 + row * 12..20 + row * 12)?;
            usize::try_from(u64::from_be_bytes(at.try_into().ok()?)).ok()
        };
        let part = |name: &[u8; 4]| {
            let mut rows = 0..usize::from(data[6]);
            let row = rows.find(|row| data.get(8 + row * 12..12 + row * 12) == Some(name));
            let Some(row) = row else {
                return Some(0..0);
            };
            let part = place(row)?..place(row + 1)?;
            (part.start <= part.end && part.end <= end).then_some(part)
        };
        let counts = part(b"OIDF")?;
        let all = (0..256).map(|i| word(&data[counts.clone()], i * 4));
        let all = all.collect::<Option<Vec<_>>>()?;
        let count = all[255];
        let (names, rows) = (part(b"OIDL")?, part(b"CDAT")?);
        let good = all.is_sorted()
            && names.len() == count as usize * 20
            && rows.len() == count as usize * 36
            && data[part(b"BASE")?] == *before.concat()
            && below.checked_add(count).is_some_and(|all| all < NONE);
        good.then_some(())?;
        Some(Self {
            below,
            count,
            counts: counts.start,
            names: names.start,
            rows: rows.start,
            parents: part(b"EDGE")?,
            data,
        })
    }

    fn name(&self, at: u32) -> &Id {
        let start = self.names + at as usize * 20;
        self.data[start..start + 20].first_chunk().unwrap()
    }
}

impl Graph {
    /// `folder` is the one of the objects. Empty when Git has not written any.
    pub(super) fn open(folder: &Path) -> Option<Self> {
        if let Some(data) = whole(&folder.join("info/commit-graph"))? {
            return Some(Self(vec![Layer::read(data, 0, &[])?]));
        }
        let folder = folder.join("info/commit-graphs");
        let Some(chain) = whole(&folder.join("commit-graph-chain"))? else {
            return Some(Self::default());
        };
        let (mut layers, mut names, mut below) = (Vec::new(), Vec::new(), 0);
        for line in std::str::from_utf8(&chain).ok()?.lines() {
            let name = hex(line.as_bytes())?;
            let data = whole(&folder.join(format!("graph-{line}.graph")))??;
            if data.last_chunk() != Some(&name) || names.len() == 64 {
                return None;
            }
            let layer = Layer::read(data, below, &names)?;
            names.push(name);
            below += layer.count;
            layers.push(layer);
        }
        Some(Self(layers))
    }

    pub(super) fn len(&self) -> u32 {
        self.0.last().map_or(0, |layer| layer.below + layer.count)
    }

    fn layer(&self, number: u32) -> &Layer {
        let layer = self.0.iter().rfind(|layer| layer.below <= number);
        layer.expect("a number of the graph")
    }

    pub(super) fn name(&self, number: u32) -> &Id {
        let layer = self.layer(number);
        layer.name(number - layer.below)
    }

    pub(super) fn find(&self, id: &Id) -> Option<u32> {
        self.0.iter().rev().find_map(|layer| {
            let count = |byte: usize| word(&layer.data, layer.counts + byte * 4);
            let first = usize::from(id[0]);
            let mut low = first.checked_sub(1).map_or(Some(0), count)?;
            let mut high = count(first)?;
            while low < high {
                let at = low.midpoint(high);
                match layer.name(at).cmp(id) {
                    std::cmp::Ordering::Less => low = at + 1,
                    std::cmp::Ordering::Equal => return Some(layer.below + at),
                    std::cmp::Ordering::Greater => high = at,
                }
            }
            None
        })
    }

    pub(super) fn row(&self, number: u32) -> Option<Row> {
        let layer = self.layer(number);
        let start = layer.rows + (number - layer.below) as usize * 36;
        let (tree, rest) = layer.data[start..start + 36].split_first_chunk()?;
        let (first, second) = (word(rest, 0)?, word(rest, 4)?);
        let mut parents = Vec::new();
        if first != NONE {
            parents.push(first);
        }
        if second & LAST != 0 {
            let more = &layer.data[layer.parents.clone()];
            let start = (second & !LAST) as usize;
            // Git itself reads commits with more parents.
            for at in start.. {
                let parent = word(more, at.checked_mul(4)?)?;
                parents.push(parent & !LAST);
                if parent & LAST != 0 {
                    break;
                }
                if parents.len() == super::search::PARENTS {
                    return None;
                }
            }
        } else if second != NONE {
            parents.push(second);
        }
        let all = layer.below + layer.count;
        let date = u64::from(word(rest, 8)? & 3) << 32 | u64::from(word(rest, 12)?);
        parents.iter().all(|&parent| parent < all).then_some(Row {
            tree: *tree,
            date,
            parents,
        })
    }
}
