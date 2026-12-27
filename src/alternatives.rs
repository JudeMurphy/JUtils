//! A deliberately small grep grammar. Other expressions belong to BSD grep.
use crate::files::{self, Outcome};
use aho_corasick::AhoCorasick;
use memchr::{memchr, memchr_iter, memrchr};
use std::{fs::File, io::Write};

pub(crate) fn run(
    args: &[&str],
    out: &mut impl Write,
    c: bool,
    original: &mut Option<File>,
    first: bool,
) -> Outcome {
    let (&path, mut rest) = args.split_last()?;
    let mut flags = String::new();
    let mut patterns = Vec::new();
    while let [word, tail @ ..] = rest {
        if *word == "-e" {
            let (&pattern, tail) = tail.split_first()?;
            patterns.push(pattern);
            rest = tail;
        } else if let Some(opts) = word.strip_prefix('-') {
            if opts.is_empty() || !opts.bytes().all(|b| b"EFnivch".contains(&b)) {
                return None;
            }
            flags.push_str(opts);
            rest = tail;
        } else {
            break;
        }
    }
    if flags.contains('E') == flags.contains('F')
        || (!c && flags.contains('i'))
        || std::env::var_os("GREP_OPTIONS").is_some()
    {
        return None;
    }
    let mut literals = Vec::new();
    let mut anchors = Vec::new();
    if flags.contains('E') {
        let [pattern] = rest else { return None };
        if !patterns.is_empty() {
            return None;
        }
        for part in pattern.split('|') {
            let start = part.strip_prefix('^');
            let text = start.unwrap_or(part);
            let end = text.strip_suffix('$');
            let text = end.unwrap_or(text);
            if text.bytes().any(|b| b".^$[](){}*+?\\\n".contains(&b)) {
                return None;
            }
            literals.push(text);
            anchors.push((start.is_some(), end.is_some()));
        }
    } else {
        if !rest.is_empty() || patterns.is_empty() {
            return None;
        }
        literals = patterns;
    }
    if literals.len() > 128
        || literals.iter().any(|s| s.is_empty() || s.contains('\n'))
        || literals.iter().map(|p| p.len()).sum::<usize>() > 8192
    {
        return None;
    }
    let insensitive = flags.contains('i');
    let anchored = anchors.iter().any(|&(a, b)| a || b);
    let matcher = AhoCorasick::builder()
        .ascii_case_insensitive(insensitive)
        .build(&literals)
        .ok()?;
    let invert = flags.contains('v');
    // Nobody sees discarded lines, so their numbers and text do not matter.
    let count = first || flags.contains('c');
    let number = !count && flags.contains('n');
    // The first hit in the buffer names the next line to look at. A line whose
    // own hits all miss their anchors is passed over as a whole.
    let selected = |text: &[u8]| {
        matcher.find_overlapping_iter(text).any(|m| {
            let (start, end) = anchors[m.pattern().as_usize()];
            (!start || m.start() == 0) && (!end || m.end() == text.len())
        })
    };
    let scan = |rows: &[u8], before: u64, out: &mut Vec<u8>| {
        let (mut hits, mut index, mut at) = (0, before, 0);
        let mut emit = |lines: &[u8], index: &mut u64, out: &mut Vec<u8>| {
            if count && !number {
                hits += crate::records::records_in_chunk(lines);
                return;
            }
            for row in crate::records::split(lines) {
                hits += 1;
                *index += 1;
                if number {
                    crate::records::push_number(out, *index);
                }
                out.extend_from_slice(row);
                if !row.ends_with(b"\n") {
                    out.push(b'\n');
                }
            }
        };
        while at < rows.len() {
            let mut from = at;
            let (start, end) = loop {
                let Some(hit) = matcher.find(&rows[from..]) else {
                    break (rows.len(), rows.len());
                };
                let hit = from + hit.start();
                let start = memrchr(b'\n', &rows[at..hit]).map_or(at, |i| at + i + 1);
                let end = memchr(b'\n', &rows[hit..]).map_or(rows.len(), |i| hit + i + 1);
                if !anchored
                    || selected(
                        rows[start..end]
                            .strip_suffix(b"\n")
                            .unwrap_or(&rows[start..end]),
                    )
                {
                    break (start, end);
                }
                from = end;
            };
            let (chosen, skipped) = if invert {
                (&rows[at..start], &rows[start..end])
            } else {
                (&rows[start..end], &rows[at..start])
            };
            if number && !invert {
                index += memchr_iter(b'\n', skipped).count() as u64;
            }
            emit(chosen, &mut index, out);
            if number && invert {
                index += u64::from(!skipped.is_empty());
            }
            at = end;
        }
        hits
    };
    let file = original.insert(files::regular(path)?);
    let finish = |hits: u64, out: &mut dyn Write| {
        if flags.contains('c') {
            writeln!(out, "{hits}")?;
        }
        Ok(u8::from(hits == 0))
    };
    if let Some(meta) = crate::records::wide(file) {
        if meta.len() > i32::MAX as u64 && (number || count) {
            return None;
        }
        let valid = crate::records::text_check(c);
        if first {
            let rows = crate::regions::head(file)?;
            if valid(&rows) && scan(&rows, 0, &mut Vec::new()) > 0 {
                return Some(Ok(0));
            }
        }
        let work = |rows: &[u8], before, out: &mut Vec<u8>| [scan(rows, before, out), 0];
        let done = crate::regions::run(file, &meta, Some(valid), number, work, out)?;
        return Some(done.and_then(|[hits, _]| finish(hits, out)));
    }
    let data = crate::records::read_text(file)?;
    if !c && std::str::from_utf8(&data).is_err() {
        return None;
    }
    let mut found = Vec::new();
    let hits = scan(&data, 0, &mut found);
    Some(out.write_all(&found).and_then(|()| finish(hits, out)))
}
