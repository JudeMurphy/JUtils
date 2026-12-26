//! A deliberately small grep grammar. Other expressions belong to BSD grep.
use crate::files::{self, Outcome};
use aho_corasick::AhoCorasick;
use std::{fs::File, io::Write};

pub(crate) fn run(
    args: &[&str],
    out: &mut impl Write,
    c: bool,
    original: &mut Option<File>,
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
    let data = crate::records::read_text(original.insert(files::regular(path)?))?;
    if !c && std::str::from_utf8(&data).is_err() {
        return None;
    }
    let invert = flags.contains('v');
    let count = flags.contains('c');
    let number = flags.contains('n');
    Some((|| {
        let mut hits = 0;
        for (index, row) in crate::records::split(&data).enumerate() {
            let text = row.strip_suffix(b"\n").unwrap_or(row);
            let found = if anchored {
                matcher.find_overlapping_iter(text).any(|m| {
                    let (start, end) = anchors[m.pattern().as_usize()];
                    (!start || m.start() == 0) && (!end || m.end() == text.len())
                })
            } else {
                matcher.is_match(text)
            };
            if found == invert {
                continue;
            }
            hits += 1;
            if !count {
                if number {
                    write!(out, "{}:", index + 1)?;
                }
                out.write_all(text)?;
                out.write_all(b"\n")?;
            }
        }
        if count {
            writeln!(out, "{hits}")?;
        }
        Ok(u8::from(hits == 0))
    })())
}
