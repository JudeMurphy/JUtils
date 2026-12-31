//! Whole-line sorting of large files on several threads.
use crate::{
    collate::{self, Collator, Ranks},
    files::Outcome,
    records, regions,
};
use memchr::memchr;
use std::{
    cmp::Ordering,
    fs::{File, Metadata},
    io::Write,
    os::unix::fs::FileExt,
};

const BLOCK: usize = 1 << 20;
// About 400 MB of rows per thread at most.
const ROWS: usize = 8 << 20;

struct Row<'a> {
    // The first bytes decide most comparisons without a visit to the text.
    prefix: (u64, u64),
    key: &'a [u8],
    copies: usize,
}

pub(crate) fn prefix(key: &[u8], ranks: Option<&Ranks>) -> (u64, u64) {
    if let Some(ranks) = ranks {
        return (
            ranks.prefix(key),
            ranks.prefix(key.get(8..).unwrap_or_default()),
        );
    }
    let mut padded = [0; 16];
    let bytes = key.first_chunk::<16>().unwrap_or_else(|| {
        padded[..key.len()].copy_from_slice(key);
        &padded
    });
    let (hi, lo) = bytes.split_at(8);
    (
        u64::from_be_bytes(hi.try_into().unwrap()),
        u64::from_be_bytes(lo.try_into().unwrap()),
    )
}

// Read the file in equal slices, one thread each.
fn read(file: &File, size: usize, jobs: usize) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(size).ok()?;
    data.resize(size, 0);
    let part = size.div_ceil(jobs);
    std::thread::scope(|scope| {
        let threads: Vec<_> = data
            .chunks_mut(part)
            .enumerate()
            .map(|(i, buf)| {
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    file.read_exact_at(buf, (i * part) as u64).is_ok() && memchr(0, buf).is_none()
                })
            })
            .collect();
        threads
            .into_iter()
            .all(|thread| thread.is_ok_and(|thread| thread.join().unwrap()))
    })
    .then_some(data)
}

// A file that repeats one short block needs only that block, on one thread.
fn needed(data: &[u8], unique: bool, jobs: usize) -> (&[u8], usize) {
    let span = if unique {
        records::unique_span(data)
    } else {
        data
    };
    (span, if span.len() < data.len() { 1 } else { jobs })
}

pub(crate) fn sort(
    file: &File,
    meta: &Metadata,
    unique: bool,
    reverse: bool,
    collator: Option<&Collator>,
    out: &mut impl Write,
) -> Outcome {
    // Rows and keys take a multiple of the text. Larger inputs keep the
    // temporary files of the native tool.
    let limit = if collator.is_some() {
        64 << 20
    } else {
        1 << 30
    };
    if meta.len() > limit {
        return None;
    }
    let jobs = regions::jobs(usize::MAX);
    let data = read(file, meta.len() as usize, jobs)?;
    // BSD sort can treat an unterminated final block differently at a 4 KiB boundary.
    if !crate::diff::unchanged(file, meta)
        || (data.len().is_multiple_of(4096) && !data.ends_with(b"\n"))
    {
        return None;
    }
    // C.UTF-8 still requires valid text, but its order needs no NUL-terminated keys.
    let collator = if collator.is_some_and(Collator::byte_order) {
        std::str::from_utf8(&data).ok()?;
        None
    } else {
        collator
    };
    let (span, jobs) = needed(&data, unique, jobs);
    let mut parts = Vec::new();
    let mut rest = span;
    for left in (1..=jobs).rev() {
        let end = rest.len() / left;
        let end = memchr(b'\n', &rest[end..]).map_or(rest.len(), |i| end + i + 1);
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    let plain = || {
        std::thread::scope(|scope| {
            let threads: Vec<_> = parts
                .iter()
                .map(|&part| scope.spawn(move || collate::plain(part)))
                .collect();
            threads.into_iter().all(|thread| thread.join().unwrap())
        })
    };
    // Plain text needs neither macOS nor a key. Different lines never compare as equal.
    let ranks = collator.and_then(Collator::ranks).filter(|_| plain());
    let collator = collator.filter(|_| ranks.is_none());
    // strcoll needs a NUL after every line. Repeated lines need one key.
    let mut keys = Vec::new();
    if let Some(collator) = collator {
        let checked: Option<Vec<_>> = std::thread::scope(|scope| {
            let threads: Vec<_> = parts
                .iter()
                .map(|part| {
                    scope.spawn(|| {
                        let mut keys = Vec::new();
                        for (row, _) in records::runs(part) {
                            keys.extend_from_slice(records::body(row));
                            keys.push(b'\n');
                        }
                        let classes = collator.classes(&keys)?;
                        keys.iter_mut()
                            .filter(|b| **b == b'\n')
                            .for_each(|b| *b = 0);
                        Some((classes, keys))
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let checked = checked?;
        if (0..2).all(|i| checked.iter().any(|(classes, _)| classes[i])) {
            return None;
        }
        keys.extend(checked.into_iter().map(|(_, keys)| keys));
    }
    let order = |a: &Row, b: &Row| match collator {
        Some(collator) => collator.compare(a.key, b.key),
        None => a.prefix.cmp(&b.prefix).then_with(|| match ranks {
            Some(ranks) => ranks.compare(a.key, b.key),
            None => a.key.cmp(b.key),
        }),
    };
    let sorted: Option<Vec<Vec<Row>>> = std::thread::scope(|scope| {
        let threads: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let mut keys = keys.get(i).map_or(&[][..], Vec::as_slice);
                scope.spawn(move || {
                    let mut rows: Vec<_> = records::runs(part)
                        .map(|(row, copies)| {
                            let text = records::body(row);
                            let key = if collator.is_some() {
                                let key;
                                (key, keys) = keys.split_at(text.len() + 1);
                                key
                            } else {
                                text
                            };
                            Row {
                                prefix: prefix(key, ranks),
                                key,
                                copies,
                            }
                        })
                        .take(ROWS + 1)
                        .collect();
                    if rows.len() > ROWS {
                        return None;
                    }
                    rows.sort_unstable_by(order);
                    if unique {
                        rows.dedup_by(|a, b| a.key == b.key);
                    }
                    Some(rows)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let sorted = sorted?;
    // Equal rows never straddle two ranges, so each range is final on its own.
    let mut splits: Vec<&Row> = sorted
        .iter()
        .flat_map(|rows| rows.iter().step_by(rows.len() / 64 + 1))
        .collect();
    splits.sort_unstable_by(|a, b| order(a, b));
    let count = (span.len() >> 20).clamp(1, 64);
    let splits: Vec<_> = (1..count)
        .filter_map(|i| splits.get(i * splits.len() / count).copied())
        .collect();
    let bound = |rows: &[Row], i: usize| match i.checked_sub(1).map(|i| splits.get(i)) {
        None => 0,
        Some(None) => rows.len(),
        Some(Some(split)) => rows.partition_point(|row| order(row, split) == Ordering::Less),
    };
    let ranges = splits.len() + 1;
    let make = |_: &mut (), i: usize| {
        let i = if reverse { ranges - 1 - i } else { i };
        let mut rows: Vec<&Row> = Vec::new();
        for part in &sorted {
            let (start, end) = (bound(part, i), bound(part, i + 1));
            rows.extend(&part[start..end.max(start)]);
        }
        // The parts are sorted already, which this sort recognizes and merges.
        rows.sort_by(|a, b| order(a, b));
        // Different lines that compare as equal have no agreed order.
        if collator.is_some()
            && rows
                .windows(2)
                .any(|pair| pair[0].key != pair[1].key && order(pair[0], pair[1]).is_eq())
        {
            return None;
        }
        if unique {
            rows.dedup_by(|a, b| a.key == b.key);
        }
        if reverse {
            rows.reverse();
        }
        let copies = |row: &Row| if unique { 1 } else { row.copies };
        // Many copies of one line become one block that is written repeatedly.
        let mut blocks: Vec<(Vec<u8>, usize)> = Vec::new();
        let mut bytes = Vec::new();
        for row in rows {
            // Input NULs were rejected by read. Only strcoll keys have a terminator.
            let text = row.key.strip_suffix(b"\0").unwrap_or(row.key);
            let push = |bytes: &mut Vec<u8>, n| {
                bytes.reserve((text.len() + 1) * n);
                for _ in 0..n {
                    bytes.extend_from_slice(text);
                    bytes.push(b'\n');
                }
            };
            let block = (BLOCK / (text.len() + 1)).max(1);
            let whole = copies(row) / block;
            if whole > 1 {
                blocks.push((std::mem::take(&mut bytes), 1));
                let mut repeated = Vec::new();
                push(&mut repeated, block);
                blocks.push((repeated, whole));
                push(&mut bytes, copies(row) % block);
            } else {
                push(&mut bytes, copies(row));
            }
        }
        blocks.push((bytes, 1));
        Some(blocks)
    };
    let write = |out: &mut dyn Write, blocks: &[(Vec<u8>, usize)]| {
        blocks
            .iter()
            .flat_map(|(bytes, n)| std::iter::repeat_n(bytes, *n))
            .try_for_each(|bytes| out.write_all(bytes))
    };
    if collator.is_some() {
        let mut staged = Vec::new();
        regions::ordered(
            ranges,
            || (),
            make,
            |blocks| {
                staged.push(blocks);
                Ok(true)
            },
        )?
        .ok()?;
        return Some(
            staged
                .iter()
                .try_for_each(|blocks| write(out, blocks))
                .map(|()| 0),
        );
    }
    let done = regions::ordered(
        ranges,
        || (),
        make,
        |blocks| write(out, &blocks).map(|()| true),
    );
    Some(done?.map(|()| 0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn byte_prefix_distinguishes_paths_inside_the_same_directory() {
        let a = super::prefix(b"src/module-0523/file.rs", None);
        let b = super::prefix(b"src/module-0734/file.rs", None);
        assert!(a < b);
    }

    #[test]
    fn a_repeated_block_is_sorted_once_on_one_thread() {
        let block = b"src/b.rs\nsrc/a.rs\n";
        let data = block.repeat(300_000);
        assert_eq!(super::needed(&data, true, 6), (&block[..], 1));
        assert_eq!(super::needed(&data, false, 6), (&data[..], 6));
        let other = [&data[..], b"src/c.rs\n"].concat();
        assert_eq!(super::needed(&other, true, 6), (&other[..], 6));
    }
}
