//! The text of `git diff` for one file.
use super::difference::Both;
use super::edits::Edits;
use super::picture::text;
use std::io::Write;

/// The line of a function or a section, as Git shows it behind the numbers of the lines.
fn title(line: &[u8]) -> Option<&[u8]> {
    let first = line.first()?;
    if !first.is_ascii_alphabetic() && !b"_$".contains(first) {
        return None;
    }
    let line = &line[..line.len().min(80)];
    let end = line.iter().rposition(|b| !b" \t\r\n".contains(b))?;
    let line = &line[..=end];
    // Git ends this line at the first sign that is broken, also at one that it has cut itself.
    let text = line.utf8_chunks().next()?.valid();
    let end = text.find(['\u{fffe}', '\u{ffff}']).unwrap_or(text.len());
    Some(&line[..end])
}

/// Without lines around a change Git leaves out the end that both texts have in common, in blocks.
fn trimmed<'a>([old, new]: [&'a [u8]; 2]) -> [&'a [u8]; 2] {
    const BLOCK: usize = 1024;
    let mut blocks = old.rchunks_exact(BLOCK).zip(new.rchunks_exact(BLOCK));
    let same = BLOCK * blocks.by_ref().take_while(|(old, new)| old == new).count();
    // The first line there can start before it.
    let rest = &old[old.len() - same..];
    let line = memchr::memchr(b'\n', rest).map_or(same, |end| end + 1);
    [old, new].map(|text| &text[..text.len() - (same - line)])
}

/// Adds the text for a file with so many lines around each change. `names` are the short names of
/// both objects.
pub(super) fn patch(
    out: &mut Vec<u8>,
    both: &Both<'_>,
    names: [String; 2],
    around: usize,
) -> Option<()> {
    let Both { path, old, new, .. } = both;
    writeln!(out, "diff --git a/{path} b/{path}").ok()?;
    let mut mode = String::new();
    match (old, new) {
        (None, Some(new)) => writeln!(out, "new file mode {:06o}", new.mode).ok()?,
        (Some(old), None) => writeln!(out, "deleted file mode {:06o}", old.mode).ok()?,
        (Some(old), Some(new)) if old.mode == new.mode => mode = format!(" {:06o}", old.mode),
        (Some(old), Some(new)) => {
            writeln!(out, "old mode {:06o}\nnew mode {:06o}", old.mode, new.mode).ok()?;
        }
        (None, None) => return None,
    }
    if old.is_none() || new.is_none() || names[0] != names[1] {
        writeln!(out, "index {}..{}{mode}", names[0], names[1]).ok()?;
    }
    let sides = [old, new].map(|side| side.as_ref().map(|side| &side.data[..]));
    let data = sides.map(Option::unwrap_or_default);
    if data[0] == data[1] {
        return Some(());
    }
    let label = |side: usize| match sides[side] {
        None => "/dev/null".into(),
        Some(_) => format!("{}/{path}", ["a", "b"][side]),
    };
    if !text(both.said, sides) {
        writeln!(out, "Binary files {} and {} differ", label(0), label(1)).ok()?;
        return Some(());
    }
    for (side, sign) in ["---", "+++"].into_iter().enumerate() {
        let label = label(side);
        // So a program can see where a name with a space ends.
        let end = if label.contains(' ') { "\t" } else { "" };
        writeln!(out, "{sign} {label}{end}").ok()?;
    }
    let [old, new] = if around == 0 { trimmed(data) } else { data };
    let mut edits = Edits::new(old, new);
    edits.settle()?;
    let (old, new) = (&edits.old.lines, &edits.new.lines);
    let parts = edits.parts();
    let mut rest = &parts[..];
    let (mut above, mut name) = (0, &[][..]);
    while !rest.is_empty() {
        // Changes with few lines between them stand together.
        let near =
            |two: &&[[std::ops::Range<usize>; 2]]| two[1][0].start - two[0][0].end <= 2 * around;
        let (hunk, more) = rest.split_at(1 + rest.windows(2).take_while(near).count());
        rest = more;
        let (first, last) = (&hunk[0], &hunk[hunk.len() - 1]);
        let start = [0, 1].map(|side| first[side].start.saturating_sub(around));
        let below = (old.len() - last[0].end).min(new.len() - last[1].end);
        let end = [0, 1].map(|side| last[side].end + below.min(around));
        let mut lines = old[above..start[0]].iter().rev();
        name = lines.find_map(|line| title(line)).unwrap_or(name);
        above = start[0];
        let range = |side: usize| match end[side] - start[side] {
            0 => format!("{},0", start[side]),
            1 => format!("{}", start[side] + 1),
            count => format!("{},{count}", start[side] + 1),
        };
        write!(out, "@@ -{} +{} @@", range(0), range(1)).ok()?;
        if !name.is_empty() {
            out.push(b' ');
            out.extend_from_slice(name);
        }
        out.push(b'\n');
        let mut add = |sign: u8, lines: &[&[u8]]| {
            for line in lines {
                out.push(sign);
                out.extend_from_slice(line);
                if !line.ends_with(b"\n") {
                    out.extend_from_slice(b"\n\\ No newline at end of file\n");
                }
            }
        };
        let mut at = start[1];
        for [removed, added] in hunk {
            add(b' ', &new[at..added.start]);
            add(b'-', &old[removed.clone()]);
            add(b'+', &new[added.clone()]);
            at = added.end;
        }
        add(b' ', &new[at..end[1]]);
    }
    Some(())
}
