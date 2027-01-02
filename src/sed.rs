//! `sed -n` with addresses and `p`, with the answers of macOS sed.
//! None means that nothing was written and sed itself has to answer.
use crate::files::Outcome;
use crate::lines::{Bounds, Syntax};
use crate::tree::Matcher;
use memchr::memchr;
use std::{
    io::{Read, Write},
    path::Path,
};

enum Place<T> {
    Line(usize),
    Last,
    /// Only a second address: as many lines after the first.
    After(usize),
    Text(T),
}

/// Reads one address and returns what follows it.
fn place(script: &str, extended: bool) -> Option<(Place<String>, &str)> {
    if let Some(rest) = script.strip_prefix('$') {
        return Some((Place::Last, rest));
    }
    let Some(rest) = script.strip_prefix('/') else {
        let (after, digits) = match script.strip_prefix('+') {
            Some(digits) => (true, digits),
            None => (false, script),
        };
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        let n = digits[..end].parse().ok().filter(|&n| n < 1 << 31)?;
        return match (after, n) {
            (true, n) => Some((Place::After(n), &digits[end..])),
            (false, 0) => None,
            (false, n) => Some((Place::Line(n), &digits[end..])),
        };
    };
    let mut pattern = String::new();
    // Where a bracket expression began.
    let mut bracket = None;
    let mut chars = rest.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '/' if bracket.is_none() => {
                return (!pattern.is_empty())
                    .then(|| (Place::Text(pattern), &rest[at + c.len_utf8()..]));
            }
            // What these mean in there is not worth an answer of its own.
            '/' | '\\' if bracket.is_some() => return None,
            '\\' => match chars.next()?.1 {
                '/' => pattern.push('/'),
                c if ".[]*$^\\(){}".contains(c) || extended && "+?|".contains(c) => {
                    pattern.extend(['\\', c]);
                }
                _ => return None,
            },
            '[' if bracket.is_none() => {
                bracket = Some(at);
                pattern.push(c);
            }
            ']' => {
                let first = bracket.is_some_and(|start| matches!(&rest[start + 1..at], "" | "^"));
                if !first {
                    bracket = None;
                }
                pattern.push(c);
            }
            '\n' => return None,
            c => pattern.push(c),
        }
    }
    None
}

type Printed<T> = (Place<T>, Option<Place<T>>);

fn commands(script: &str, extended: bool, all: &mut Vec<Printed<String>>) -> Option<()> {
    let blank = [' ', '\t'];
    let mut rest = script.trim_start_matches(blank);
    while !rest.is_empty() {
        let (from, after) = place(rest, extended)?;
        if matches!(from, Place::After(_)) {
            return None;
        }
        let after = after.trim_start_matches(blank);
        let (to, after) = match after.strip_prefix(',') {
            Some(after) => {
                let (to, after) = place(after.trim_start_matches(blank), extended)?;
                (Some(to), after)
            }
            None => (None, after),
        };
        all.push((from, to));
        let after = after.trim_start_matches(blank).strip_prefix('p')?;
        let after = after.trim_start_matches(blank);
        rest = match after.strip_prefix([';', '\n']) {
            Some(rest) => rest.trim_start_matches([' ', '\t', ';', '\n']),
            None if after.is_empty() => after,
            None => return None,
        };
    }
    Some(())
}

/// A pattern and the start of the next line that it matches.
struct Text<'a>(Matcher<'a>, Option<usize>);

struct Line<'a> {
    rows: &'a [u8],
    start: usize,
    number: usize,
    last: bool,
}

impl Place<Text<'_>> {
    fn is(&mut self, line: &Line) -> bool {
        match self {
            Self::Line(n) => *n == line.number,
            Self::Last => line.last,
            Self::After(_) => false,
            Self::Text(Text(matcher, next)) => {
                if next.is_none_or(|next| next < line.start) {
                    let rest = &line.rows[line.start..];
                    *next = Some(matcher.find(rest).map_or(usize::MAX, |hit| {
                        memchr::memrchr(b'\n', &rest[..hit])
                            .map_or(line.start, |i| line.start + i + 1)
                    }));
                }
                *next == Some(line.start)
            }
        }
    }
}

/// Larger files are as fast in sed, and longer results are not worth the memory.
const FILE_LIMIT: u64 = 8 << 20;

/// A file below `cwd`, or below the current folder when that is empty.
pub(crate) fn file(cwd: &Path, args: &[&str], utf8: bool, out: &mut impl Write) -> Outcome {
    let (&name, args) = args.split_last()?;
    // Decide by the script before reading anything.
    run(args, utf8, b"", &mut std::io::sink())?.ok()?;
    if name.is_empty() || name.starts_with(['-', '+']) || name.ends_with('/') {
        return None;
    }
    let (file, meta) = crate::files::regular_info(cwd.join(name).to_str()?)?;
    if meta.len() > FILE_LIMIT {
        return None;
    }
    let mut rows = Vec::with_capacity(meta.len() as usize + 1);
    file.take(FILE_LIMIT + 1).read_to_end(&mut rows).ok()?;
    if rows.len() as u64 > FILE_LIMIT {
        return None;
    }
    run(args, utf8, &rows, out)
}

/// For the command, whose locale is not checked yet.
#[allow(dead_code)] // A host shell calls `file`.
pub(crate) fn or_ranges(done: Outcome, args: &[&str], c: bool, out: &mut impl Write) -> Outcome {
    done.or_else(|| {
        (c || crate::records::verified_utf8_locale())
            .then(|| file(Path::new(""), args, !c, out))
            .flatten()
    })
}

/// `args` are the words after `sed` without a file.
pub(crate) fn run(args: &[&str], utf8: bool, rows: &[u8], out: &mut impl Write) -> Outcome {
    let (mut quiet, mut extended, mut scripts) = (false, false, Vec::new());
    let mut words = args.iter();
    while let Some(&word) = words.next() {
        match word {
            "-n" => quiet = true,
            "-E" => extended = true,
            "-nE" | "-En" => (quiet, extended) = (true, true),
            "-e" => scripts.push(*words.next()?),
            _ if word.starts_with('-') || !scripts.is_empty() || words.len() > 0 => return None,
            _ => scripts.push(word),
        }
    }
    if !quiet || scripts.is_empty() || memchr(0, rows).is_some() {
        return None;
    }
    let mut all = Vec::new();
    for script in scripts {
        commands(script, extended, &mut all)?;
    }
    if all.is_empty() || all.len() > 64 {
        return None;
    }
    let build = |place: Place<String>| {
        Some(match place {
            Place::Line(n) => Place::Line(n),
            Place::Last => Place::Last,
            Place::After(n) => Place::After(n),
            Place::Text(pattern) => {
                let syntax = if extended {
                    Syntax::Extended
                } else {
                    Syntax::Basic
                };
                let lines =
                    crate::lines::Lines::new(&[&pattern], syntax, false, Bounds::Open, utf8)?;
                let matcher = Matcher::Lines(lines);
                if utf8 && matcher.doubtful(rows) {
                    return None;
                }
                Place::Text(Text(matcher, None))
            }
        })
    };
    if utf8 && crate::records::from_utf8(rows).is_err() {
        return None;
    }
    if matches!(all.as_slice(), [(Place::Last, None)]) {
        return Some(
            out.write_all(crate::files::tail_of(&["-1"], rows)?)
                .map(|()| 0),
        );
    }
    // Each with the line where its range began.
    let mut all: Vec<_> = all
        .into_iter()
        .map(|(from, to)| {
            let to = match to {
                Some(to) => Some(build(to)?),
                None => None,
            };
            Some((build(from)?, to, None))
        })
        .collect::<Option<_>>()?;
    let mut printed = Vec::new();
    let mut line = Line {
        rows,
        start: 0,
        number: 0,
        last: false,
    };
    while line.start < rows.len() {
        let end = memchr(b'\n', &rows[line.start..]).map_or(rows.len(), |i| line.start + i + 1);
        line.number += 1;
        line.last = end == rows.len();
        for (from, to, began) in &mut all {
            let chosen = match (to, *began) {
                (None, _) => from.is(&line),
                (Some(to), None) => {
                    let chosen = from.is(&line);
                    let single = matches!(to, Place::Line(n) if line.number >= *n)
                        || matches!(to, Place::After(0));
                    if chosen && !single {
                        *began = Some(line.number);
                    }
                    chosen
                }
                // The line after such a range is not even looked at.
                (Some(Place::After(n)), Some(first)) => {
                    let inside = line.number - first <= *n;
                    if !inside {
                        *began = None;
                    }
                    inside
                }
                (Some(to), Some(_)) => {
                    if to.is(&line) {
                        *began = None;
                    }
                    true
                }
            };
            if chosen {
                if printed.len() as u64 > FILE_LIMIT {
                    // A worker stops at its own, smaller limit and says so.
                    return crate::SESSION.then(|| out.write_all(&printed).map(|()| 0));
                }
                printed.extend_from_slice(&rows[line.start..end]);
            }
        }
        // A lone pattern already knows the next selected line. Only absolute
        // end addresses need to count the lines between disjoint ranges.
        line.start = match all.as_slice() {
            [(Place::Text(Text(_, Some(next))), to, None)]
                if !matches!(to, Some(Place::Line(_))) =>
            {
                end.max(*next)
            }
            _ => end,
        };
    }
    Some(out.write_all(&printed).map(|()| 0))
}

#[cfg(test)]
#[test]
fn printed_ranges_are_those_of_macos_sed() {
    use std::process::{Command, Stdio};
    // JUTILS_CASES=4000 for the long comparison.
    let cases: usize = std::env::var("JUTILS_CASES").map_or(150, |v| v.parse().unwrap());
    let mut seed = std::env::var("JUTILS_SEED").map_or(3u64, |v| v.parse().unwrap());
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let lines =
        "|foo|foo bar|}|a/b|x+y|a|b|caf\u{e9}|\u{1f600} a|\tx|[x]|x.y|fn a() {|\\d".split('|');
    let lines: Vec<_> = lines.collect();
    let places =
        "/foo/ /^}/ /a/ /b$/ /a\\/b/ /[/ /[a-f]/ /[^a-z]/ /x+/ /x*y/ /^$/ /\\./ /\\[x\\]/ /./ \
        /fo\\{2\\}/ /\\(a\\)/ /a|b/ /(a)/ /\u{e9}/ /^fn .*{$/ /[]x]/ /\\\\d/ 1 2 3 5 9 40 $ $"
            .split_ascii_whitespace();
    let places: Vec<_> = places.collect();
    let mut answered = 0;
    for _ in 0..cases {
        let mut script = String::new();
        for i in 0..1 + pick(2) * pick(3) {
            let gap = [";", "; ", ";\n"][pick(3)];
            script += if i == 0 { "" } else { gap };
            script += places[pick(places.len())];
            match pick(4) {
                0 => {}
                1 => script += &format!(",+{}", pick(4)),
                _ => script += &format!(",{}", places[pick(places.len())]),
            }
            script.push('p');
        }
        let rows: Vec<_> = (0..pick(14)).map(|_| lines[pick(lines.len())]).collect();
        let mut text = rows.join("\n");
        if pick(3) > 0 && !text.is_empty() {
            text.push('\n');
        }
        let option = ["-n", "-nE"][pick(2)];
        for (utf8, locale) in [(false, "C"), (true, "en_US.UTF-8")] {
            let mut got = Vec::new();
            let args = [option, &script];
            let Some(code) = run(&args, utf8, text.as_bytes(), &mut got) else {
                continue;
            };
            answered += 1;
            let mut sed = Command::new("/usr/bin/sed")
                .args(args)
                .env("LC_ALL", locale)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let _ = sed.stdin.take().unwrap().write_all(text.as_bytes());
            let want = sed.wait_with_output().unwrap();
            assert_eq!(
                (
                    Some(i32::from(code.unwrap())),
                    String::from_utf8_lossy(&got)
                ),
                (want.status.code(), String::from_utf8_lossy(&want.stdout)),
                "{locale} {args:?} {text:?} {}",
                String::from_utf8_lossy(&want.stderr)
            );
        }
    }
    assert!(answered > cases, "{answered} of {}", 2 * cases);
    for args in [
        &["/a/p"][..],
        &["-n"],
        &["-n", ""],
        &["-n", "/a/"],
        &["-n", "/a/d"],
        &["-n", "/a/,p"],
        &["-n", "//p"],
        &["-n", "+1p"],
        &["-n", "0,/a/p"],
        &["-n", "/a/Ip"],
        &["-n", "/a/!p"],
        &["-n", "/a/{p;}"],
        &["-n", "/a\\|b/p"],
        &["-n", "/\\w/p"],
        &["-n", "/a\\nb/p"],
        &["-n", "/[a/b]/p"],
        &["-n", "/a/pp"],
        &["-n", "/a/p", "file"],
        &["-ni", "/a/p"],
        &["-n", "-i", "/a/p"],
        &["-n", "/a/w x"],
        &["-n", "s/a/b/p"],
    ] {
        assert!(
            run(args, false, b"a\nb\n", &mut Vec::new()).is_none(),
            "{args:?}"
        );
    }
    assert!(run(&["-n", "/a/p"], true, b"a\xff\n", &mut Vec::new()).is_none());
    // Many commands on a large text.
    let long = b"some words\n".repeat(200_000);
    let often = ["/s/p"; 40].join(";");
    let mut out = Vec::new();
    let done = run(&["-n", &often], false, &long, &mut out);
    assert_eq!(
        (done.is_none(), out.is_empty()),
        (!crate::SESSION, !crate::SESSION)
    );
    assert!(out.len() < 9 << 20);
    out.clear();
    // Ever more repetitions of nothing.
    for (nothing, answered) in [
        ("x{0}", true),
        ("(x{0})", true),
        ("x{0,0}", true),
        ("^", false),
    ] {
        let mut deep = format!("({nothing})");
        for _ in 0..40 {
            deep = format!("({deep}{{255}})");
        }
        let start = std::time::Instant::now();
        let script = format!("/^{deep}a/p");
        let done = run(&["-nE", &script], false, b"a\nb\n", &mut out);
        assert!(done.is_some() || !answered, "{nothing}");
        assert!(start.elapsed().as_secs() < 2, "{nothing}");
    }
    assert_eq!(out, b"a\na\na\n");
    assert!(run(&["-n", "/a/p"], false, b"a\0\n", &mut Vec::new()).is_none());
}
