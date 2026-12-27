//! Searches in named files with the answers of macOS grep.
//! None means that nothing was written and the tool itself has to answer.
use crate::files::{self, Outcome};
use crate::lines::{Bounds, Syntax};
use crate::tree::{self, Request};
use memchr::{memchr, memchr_iter, memrchr};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
};

/// The tools read larger files as fast as this process does.
const FILE_LIMIT: u64 = 2 << 20;
const TOTAL_LIMIT: usize = 32 << 20;

pub(crate) struct Output {
    pub(crate) text: Vec<u8>,
    pub(crate) numbered: bool,
    pub(crate) before: usize,
    pub(crate) after: usize,
}

impl Output {
    fn line(&mut self, name: Option<&[u8]>, number: usize, mark: u8, line: &[u8]) {
        if let Some(name) = name {
            self.text.extend_from_slice(name);
            self.text.push(mark);
        }
        if self.numbered {
            crate::records::push_number(&mut self.text, number as u64);
            *self.text.last_mut().unwrap() = mark;
        }
        self.text.extend_from_slice(line);
        self.text.push(b'\n');
    }

    /// The chosen lines of one file with the lines around them.
    pub(crate) fn file(&mut self, name: Option<&[u8]>, rows: &[u8], chosen: &[(usize, usize)]) {
        let end = |at: usize| memchr(b'\n', &rows[at..]).map_or(rows.len(), |i| at + i);
        // The first line that is not printed yet, and how many lines are before it.
        let (mut next, mut number) = (0, 0);
        for (i, &(start, stop)) in chosen.iter().enumerate() {
            let mut from = start;
            for _ in 0..self.before {
                if from <= next {
                    break;
                }
                from = memrchr(b'\n', &rows[next..from - 1]).map_or(next, |i| next + i + 1);
            }
            let context = self.before + self.after > 0;
            if context && !self.text.is_empty() && (i == 0 || from > next) {
                self.text.extend_from_slice(b"--\n");
            }
            if self.numbered {
                number += memchr_iter(b'\n', &rows[next..from]).count();
            }
            next = from;
            while next < start {
                let stop = end(next);
                number += 1;
                self.line(name, number, b'-', &rows[next..stop]);
                next = stop + 1;
            }
            number += 1;
            self.line(name, number, b':', &rows[start..stop]);
            next = stop + 1;
            let limit = chosen.get(i + 1).map_or(rows.len(), |line| line.0);
            for _ in 0..self.after {
                if next >= limit {
                    break;
                }
                let stop = end(next);
                number += 1;
                self.line(name, number, b'-', &rows[next..stop]);
                next = stop + 1;
            }
        }
    }
}

/// Start and end of every line that matches, or of every other line.
pub(crate) fn choose(
    find: &dyn Fn(&[u8]) -> Option<usize>,
    rows: &[u8],
    invert: bool,
    first: bool,
) -> Vec<(usize, usize)> {
    let mut chosen = Vec::new();
    let mut at = 0;
    while at < rows.len() && !(first && !chosen.is_empty()) {
        let hit = find(&rows[at..]).map(|i| {
            let start = memrchr(b'\n', &rows[at..at + i]).map_or(at, |i| at + i + 1);
            let end = memchr(b'\n', &rows[at + i..]).map_or(rows.len(), |n| at + i + n);
            (start, end)
        });
        let (start, end) = hit.unwrap_or((rows.len(), rows.len()));
        if invert {
            while at < start {
                let stop = memchr(b'\n', &rows[at..]).map_or(rows.len(), |i| at + i);
                chosen.push((at, stop));
                at = stop + 1;
            }
        } else {
            chosen.extend(hit);
        }
        at = end + 1;
    }
    chosen
}

/// With `utf8` grep reads characters.
pub(crate) fn run(args: &[&str], utf8: bool, out: &mut impl Write) -> Outcome {
    let (short, long, mut paths) = tree::words(args)?;
    let given = |c| short.iter().any(|&(flag, _)| flag == c);
    if short
        .iter()
        .any(|&(c, _)| !"nlciIvHFxeABChEGas".contains(c))
        || long.iter().any(|&word| word != "--color=never")
        || given('l') && given('c')
        || given('H') && given('h')
        || std::env::var_os("GREP_OPTIONS").is_some()
    {
        return None;
    }
    let syntax = short.iter().rev().find_map(|(c, _)| match c {
        'E' => Some(Syntax::Extended),
        'F' => Some(Syntax::Fixed),
        'G' => Some(Syntax::Basic),
        _ => None,
    });
    let syntax = syntax.unwrap_or(Syntax::Basic);
    let mut patterns: Vec<_> = short.iter().filter(|(c, _)| *c == 'e').collect();
    let first;
    if patterns.is_empty() {
        if paths.is_empty() {
            return None;
        }
        first = ('e', paths.remove(0));
        patterns.push(&first);
    }
    let patterns: Vec<&str> = patterns.iter().map(|(_, text)| *text).collect();
    if paths.is_empty() || patterns.iter().map(|p| p.len()).sum::<usize>() > 4096 {
        return None;
    }
    // The last of these options counts.
    let context = |side: char| {
        let last = short.iter().rev().find(|(c, _)| *c == side || *c == 'C');
        let count = last.map_or(Ok(0), |(_, count)| count.parse::<usize>());
        count.ok().filter(|&n| n <= 1 << 20)
    };
    let (before, after) = (context('B')?, context('A')?);
    let bounds = if given('x') {
        Bounds::Line
    } else {
        Bounds::Open
    };
    let matcher = Request::matcher(&patterns, syntax, given('i'), bounds, utf8)?;
    // Neither tool searches the file that it writes.
    let target = io::stdout().as_fd().try_clone_to_owned().ok()?;
    let target = File::from(target).metadata().ok()?;
    let hidden = given('h');
    let names = !hidden && (given('H') || paths.len() > 1);
    let mut output = Output {
        text: Vec::new(),
        numbered: given('n'),
        before,
        after,
    };
    let mut code = 1;
    for path in paths {
        let (mut file, meta) = files::regular_info(path)?;
        if meta.len() > FILE_LIMIT || (meta.dev(), meta.ino()) == (target.dev(), target.ino()) {
            return None;
        }
        let mut rows = Vec::with_capacity(meta.len() as usize + 1);
        (&mut file)
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut rows)
            .ok()?;
        if rows.len() as u64 > FILE_LIMIT || memchr(0, &rows).is_some() {
            return None;
        }
        if utf8
            && !rows.is_ascii()
            && (matcher.doubtful(&rows) || std::str::from_utf8(&rows).is_err())
        {
            return None;
        }
        let name = names.then_some(path);
        let chosen = choose(&|rows| matcher.find(rows), &rows, given('v'), given('l'));
        if !chosen.is_empty() {
            code = 0;
        }
        if given('l') {
            if !chosen.is_empty() {
                writeln!(output.text, "{path}").ok()?;
            }
        } else if given('c') {
            if let Some(name) = name {
                write!(output.text, "{name}:").ok()?;
            }
            writeln!(output.text, "{}", chosen.len()).ok()?;
        } else {
            output.file(name.map(str::as_bytes), &rows, &chosen);
        }
        if output.text.len() > TOTAL_LIMIT {
            return None;
        }
    }
    Some(out.write_all(&output.text).map(|()| code))
}

#[test]
fn named_searches_answer_like_grep_and_ripgrep() {
    // JUTILS_CASES=4000 for the long comparison.
    let cases: usize = std::env::var("JUTILS_CASES").map_or(60, |v| v.parse().unwrap());
    let mut seed = std::env::var("JUTILS_SEED").map_or(5u64, |v| v.parse().unwrap());
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    const LINES: &[&str] = &[
        "",
        "foo",
        "bar",
        "foo bar",
        "a.b",
        "axb",
        "Foo(1)",
        "kiss 42",
        "KISS",
        "\tx = 7;",
        "foo_bar",
        "x\r",
        "caf\u{e9} foo",
        "\u{17f}oo \u{212a}iss",
        "\u{a0}foo",
        "-e",
        "a{2}",
        "[x]",
        "aa",
        "\u{e9}",
    ];
    const PATTERNS: &[&str] = &[
        "foo",
        "^foo",
        "bar$",
        "foo|bar",
        "a.b",
        "a\\.b",
        "\\bfoo\\b",
        "\\w+ \\d+",
        "^\\s*x",
        "[0-9]+;",
        "[^a-z]",
        "f.*r",
        "^.$",
        "^.+$",
        "(foo|kiss) ",
        "kiss",
        "Foo\\(",
        "a{2}",
        "\\[x\\]",
        "^$",
        "^\\b",
        "\\Bo",
        "[a-f]x?b",
        "foo\\|bar",
        "x*",
        "\\<foo\\>",
        "a{2",
        "[\\w]",
        "[[:digit:]]",
        "\\-e",
        "^[^f]*$",
        "(",
        "é",
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut own = [0; 3];
    let mut run_as = |rg: bool, utf8: bool, args: &[String]| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut got = Vec::new();
        let code = if rg {
            crate::folders::run(&args, true, &mut got)
        } else {
            run(&args, utf8, &mut got)
        };
        let Some(code) = code else {
            return;
        };
        own[usize::from(rg) + 2 * usize::from(utf8)] += 1;
        let mut tool = std::process::Command::new(if rg { "rg" } else { "/usr/bin/grep" });
        if rg {
            tool.args(["--no-config", "-j1"]);
        }
        // An installation without ripgrep still tests grep.
        let Ok(want) = tool
            .args(&args)
            .env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" })
            .output()
        else {
            return;
        };
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert_eq!(
            (Some(i32::from(code.unwrap())), text(&got)),
            (want.status.code(), text(&want.stdout)),
            "rg {rg} utf8 {utf8} {args:?}"
        );
    };
    for case in 0..cases {
        let mut paths = Vec::new();
        for n in 0..1 + pick(3) {
            let path = dir.path().join(format!("{case}-{n}"));
            let ascii = pick(2) == 0;
            let mut rows: Vec<&str> = (0..pick(14)).map(|_| LINES[pick(LINES.len())]).collect();
            rows.retain(|row| !ascii || row.is_ascii());
            let end = if rows.is_empty() || pick(3) == 0 {
                ""
            } else {
                "\n"
            };
            std::fs::write(&path, rows.join("\n") + end).unwrap();
            paths.push(path.to_str().unwrap().to_owned());
        }
        let mut options = Vec::new();
        for option in [
            "-n", "-i", "-v", "-x", "-c", "-l", "-H", "-A1", "-B2", "-C3", "-A0", "-F",
        ] {
            if pick(if option == "-n" { 2 } else { 7 }) == 0 {
                options.push(option.to_owned());
            }
        }
        let pattern = PATTERNS[pick(PATTERNS.len())].to_owned();
        for (rg, utf8) in [(false, false), (false, true), (true, false)] {
            let mut args = options.clone();
            if !rg && pick(3) > 0 && !args.contains(&"-F".to_owned()) {
                args.push("-E".to_owned());
            }
            if pick(6) == 0 {
                args.extend(["-e".to_owned(), "42".to_owned()]);
                args.push("-e".to_owned());
            }
            args.push(pattern.clone());
            args.extend(paths.iter().cloned());
            run_as(rg, utf8, &args);
        }
    }
    assert!(own.iter().all(|&n| n * 4 > cases), "{own:?} of {cases}");
}
