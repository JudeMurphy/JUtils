//! Whole-line sorting of large files on several threads.
use crate::{collate::Collator, files::Outcome, records, regions};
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
    prefix: u64,
    key: &'a [u8],
    text: &'a [u8],
    copies: usize,
}

fn prefix(key: &[u8]) -> u64 {
    let mut bytes = [0; 8];
    let n = key.len().min(8);
    bytes[..n].copy_from_slice(&key[..n]);
    u64::from_be_bytes(bytes)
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
        || collator.is_some_and(|collator| !collator.certain(&data))
    {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = &data[..];
    for left in (1..=jobs).rev() {
        let end = rest.len() / left;
        let end = memchr(b'\n', &rest[end..]).map_or(rest.len(), |i| end + i + 1);
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    // strcoll needs a NUL after every line.
    let terminated: Vec<u8> = match collator {
        Some(_) => data
            .iter()
            .map(|&b| if b == b'\n' { 0 } else { b })
            .chain([0])
            .collect(),
        None => Vec::new(),
    };
    let order = |a: &Row, b: &Row| match collator {
        Some(collator) => collator.compare(a.key, b.key),
        None => a.prefix.cmp(&b.prefix).then_with(|| a.key.cmp(b.key)),
    };
    let sorted: Option<Vec<Vec<Row>>> = std::thread::scope(|scope| {
        let threads: Vec<_> = parts
            .iter()
            .map(|part| {
                scope.spawn(|| {
                    let mut rows: Vec<_> = records::runs(part)
                        .map(|(row, copies)| {
                            let text = records::body(row);
                            let at = text.as_ptr() as usize - data.as_ptr() as usize;
                            let key = match collator {
                                Some(_) => &terminated[at..=at + text.len()],
                                None => text,
                            };
                            Row {
                                prefix: prefix(key),
                                key,
                                text,
                                copies,
                            }
                        })
                        .take(ROWS + 1)
                        .collect();
                    if rows.len() > ROWS {
                        return None;
                    }
                    rows.sort_unstable_by(order);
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
    let count = (data.len() >> 20).clamp(1, 64);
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
            let push = |bytes: &mut Vec<u8>, n| {
                bytes.reserve((row.text.len() + 1) * n);
                for _ in 0..n {
                    bytes.extend_from_slice(row.text);
                    bytes.push(b'\n');
                }
            };
            let block = (BLOCK / (row.text.len() + 1)).max(1);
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
    let done = regions::ordered(
        ranges,
        || (),
        make,
        |blocks| write(out, &blocks).map(|()| true),
    );
    Some(done?.map(|()| 0))
}
