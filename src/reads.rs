//! Bounded reads for a host shell. No parser, worker, mutation or program launch.
const SESSION: bool = false;
const EMBEDDED: bool = true;
mod alternatives;
#[allow(dead_code)] // Only the standalone command follows the caller's locale.
mod collate;
mod diff;
mod files;
#[allow(dead_code)] // Folders belong to the standalone command.
mod lines;
#[allow(dead_code)]
mod named;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
#[allow(dead_code)] // The standalone pipeline dispatcher is not exported.
mod records;
#[allow(dead_code)] // The embedded reader stays on the caller's thread.
mod regions;
mod sed;
#[cfg(target_os = "macos")]
mod sha256;
#[allow(dead_code)]
mod sorted;
pub mod stdio;
mod streams;
#[allow(dead_code)]
mod tree;

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const LIMIT: usize = 8 << 20;

#[derive(Default)]
struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > LIMIT - self.0.len() {
            return Err(io::Error::other("delegate large output"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Prepare a complete read before committing any output. The host checks command
/// identity, shell options, environment and descriptors. None means run normally.
pub fn read(
    cwd: &Path,
    argv: &[&str],
    c: bool,
    original: &mut Option<fs::File>,
) -> Option<(u8, Vec<u8>)> {
    let (&tool, args) = argv.split_first()?;
    let mut out = Buffer::default();
    let code = if tool == "jutils" && args.first() == Some(&"batch") {
        // Filters after :: belong to the CLI.
        if args.contains(&"::") {
            return None;
        }
        for stage in args[1..].split(|s| *s == ":::") {
            // The CLI runs all stages and names the failed one on stderr.
            if one(cwd, stage, c, &mut out, &mut None)? != 0 {
                return None;
            }
        }
        0
    } else if tool == "jutils" {
        one(cwd, args, c, &mut out, original)?
    } else {
        one(cwd, argv, c, &mut out, original)?
    };
    Some((code, out.0))
}

fn input(cwd: &Path, name: &str) -> Option<std::path::PathBuf> {
    if name.is_empty() || name.starts_with(['-', '+']) || name.ends_with('/') {
        return None;
    }
    Some(cwd.join(name))
}

fn one(
    cwd: &Path,
    argv: &[&str],
    c: bool,
    out: &mut Buffer,
    original: &mut Option<fs::File>,
) -> Option<u8> {
    let (&tool, args) = argv.split_first()?;
    #[cfg(target_os = "macos")]
    if tool == "shasum" {
        return sha256::run(cwd, args, out)?.ok();
    }
    if matches!(
        tool,
        "basename" | "dirname" | "stat" | "readlink" | "realpath"
    ) {
        return paths::run_in(cwd, tool, args, out)?.ok();
    }
    if tool == "date" {
        return streams::date(args, out)?.ok();
    }
    if tool == "comm" && c {
        return streams::comm(cwd, args, None, out)?.ok();
    }
    if tool == "wc" && c && !files::wc_keeps(args) {
        return None;
    }
    if tool == "wc"
        && let ["-l", names @ ..] = args
        && names.len() > 1
    {
        return files::line_totals(cwd, names, out)?.ok();
    }
    if tool == "ls" {
        if let Some(done) = files::listed(cwd, args, c, out) {
            return done.ok();
        }
        let (flags, name) = match args {
            [] => (&[][..], "."),
            [flag] if flag.starts_with('-') => (args, "."),
            [flags @ .., path] if !path.is_empty() && !path.starts_with(['-', '!', '(']) => {
                (flags, *path)
            }
            _ => return None,
        };
        let dir = cwd.join(name);
        let mut absolute = flags.to_vec();
        absolute.push(dir.to_str()?);
        return files::run(tool, &absolute, c, out)?.ok();
    }
    if !matches!(
        tool,
        "grep" | "sed" | "head" | "tail" | "wc" | "cat" | "cut" | "nl" | "rev" | "sort" | "uniq"
    ) {
        return None;
    }
    if tool == "grep" {
        return grep(cwd, args, c, out, original);
    }
    if tool == "cat" && args.len() > 1 && !args.iter().any(|name| name.starts_with('-')) {
        for name in args {
            let mut file = files::regular(input(cwd, name)?.to_str()?)?;
            io::copy(&mut file, out).ok()?;
        }
        return Some(0);
    }
    let (&name, flags) = args.split_last()?;
    let path = input(cwd, name)?;
    let absolute = path.to_str()?;
    if tool == "wc" {
        let flag = match flags {
            [] if c => "-lwc",
            ["-w"] if c => "-w",
            [flag @ ("-l" | "-c" | "-cl" | "-lc")] => flag,
            _ => return None,
        };
        return files::file_count(files::regular(absolute)?, flag, name, out)?.ok();
    }
    let mut words = flags.to_vec();
    words.push(absolute);
    let before = out.0.len();
    if let Some(done) = files::run(tool, &words, c, out) {
        return done.ok();
    }
    if tool != "sed" {
        return None;
    }
    out.0.truncate(before);
    sed::file(cwd, args, !c, out)?.ok()
}

fn grep(
    cwd: &Path,
    args: &[&str],
    c: bool,
    out: &mut Buffer,
    original: &mut Option<fs::File>,
) -> Option<u8> {
    let before = out.0.len();
    let (&name, flags) = args.split_last()?;
    let mut words = flags.to_vec();
    let path = input(cwd, name)?;
    words.push(path.to_str()?);
    let one = records::run_retaining_grep("grep", &words, out, None, c, Some(original), false);
    if let Some(result) = one {
        return result.ok();
    }
    out.0.truncate(before);
    named::run(cwd, args, !c, out)?.ok()
}

/// Stream cat FILE | wc -l through the CLI counter without staging the file.
pub fn count_lines(cwd: &Path, name: &str) -> Option<Vec<u8>> {
    let path = input(cwd, name)?;
    let mut out = Vec::with_capacity(9);
    files::count(files::regular(path.to_str()?)?, "-l", None, &mut out).ok()?;
    Some(out)
}

/// A stage with no file arguments reads only the previous stage's bounded bytes.
/// Returning None hands the entire pipeline back to the shell before output.
pub fn filter(argv: &[&str], input: &[u8], c: bool) -> Option<(u8, Vec<u8>)> {
    let mut out = Buffer::default();
    let code = match argv {
        ["tr", args @ ..] if c => files::translate(args, input, &mut out)?,
        // An ASCII separator cannot occur inside another UTF-8 character.
        ["tr", args @ ..]
            if matches!(
                args,
                ["-d", " " | "\\t" | "\\n" | "\\r" | "\\r\\n" | "\\n\\r"]
                    | ["\\n" | "\\t" | "\\r", "," | " " | "\\n" | "\\t"]
            ) && std::str::from_utf8(input).is_ok() =>
        {
            files::translate(args, input, &mut out)?
        }
        ["rev"] => streams::reverse(input, c, &mut out)?,
        ["cut", opts @ ..] if c || opts.first().is_some_and(|s| s.starts_with("-b")) => {
            records::cut_input(opts, input, &mut out)?
        }
        ["cut", opts @ ..] if !input.contains(&0) => {
            records::cut_text(opts, std::str::from_utf8(input).ok()?, &mut out)?
        }
        ["tail", args @ ..] => out.write_all(files::tail_of(args, input)?).map(|()| 0),
        ["sort", options @ ..] => {
            records::sort_text(options, input, files::collator(c)?.as_ref(), &mut out)?
        }
        ["uniq"] | ["uniq", "-c"] if !input.contains(&0) => match files::collator(c)? {
            None => records::uniq(input, argv.len() == 2, &mut out),
            Some(own) => records::collated_uniq(input, argv.len() == 2, &own, &mut out)?,
        },
        ["wc", "-l"] => files::count(input, "-l", None, &mut out),
        ["sed", args @ ..] => {
            if let ["-n", script] = args
                && let Some((start, end)) = files::sed_range(script)
            {
                out.write_all(files::line_range(input, &mut 1, start, end))
                    .map(|_| 0)
            } else {
                sed::run(args, !c, input, &mut out)?
            }
        }
        ["grep", args @ ..] => named::stream(args, !c, input, &mut out)?,
        _ => return None,
    }
    .ok()?;
    Some((code, out.0))
}

#[cfg(test)]
#[test]
fn batch_with_a_miss_goes_to_the_cli_before_output() {
    let dir = std::env::temp_dir().join(format!("jutils-reads-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), "one\ntwo\n").unwrap();
    let run = |line: &str| {
        let argv: Vec<_> = line.split(' ').collect();
        read(&dir, &argv, true, &mut None)
    };
    let hit = run("jutils batch grep -nF two a ::: head -n 1 a");
    let miss = run("jutils batch grep -nF zzz a ::: head -n 1 a");
    let filtered = [
        "jutils batch basename -a a :: rev",
        "jutils batch cat a :: head -n 1",
        "jutils batch git status :: wc -l",
        "jutils grep -nF --block two a",
        "jutils wait --tail 1 file a",
    ]
    .map(|line| (line, run(line)));
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(hit, Some((0, b"2:two\none\n".to_vec())));
    assert_eq!(miss, None);
    for (line, result) in filtered {
        assert_eq!(result, None, "{line}");
    }
}

#[cfg(test)]
#[test]
fn filters_answer_like_the_programs_behind_a_pipe() {
    use std::process::{Command, Stdio};
    let mut seed = 7u64;
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let program = |argv: &[&str], locale: &str, text: &str| {
        let mut tool = Command::new(format!("/usr/bin/{}", argv[0]))
            .args(&argv[1..])
            .env_clear()
            .env("LC_ALL", locale)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // A short text fits into the pipe. The program may end before it reads.
        let _ = tool.stdin.take().unwrap().write_all(text.as_bytes());
        let done = tool.wait_with_output().unwrap();
        (done.status.code().unwrap() as u8, done.stdout)
    };
    let shown = |(code, out): &(u8, Vec<u8>)| (*code, String::from_utf8_lossy(out).into_owned());
    let lines =
        "|foo|foo bar|a:b:c|Foo|\tx|caf\u{e9} foo|\u{e9}|e\u{301}x|\u{1f600}ab|x\r|foo-bar qux";
    let numbers = "  3 b|10 a|3 B|3 a|007|7| 12\t\u{e9}|3 a|0|3 b| 3 b";
    let calls = "cut -c1-3, cut -c 2, cut -c2-, cut -c1-200, cut -c 2-2, cut -d: -f2, cut -b1-2, \
        tail, tail -1, tail -n 2, tail -n3, tail -n +2, tail -n +1, tail -n +40, tail -c 5, \
        tail -c3, tail -c +4, tail -400, sort, sort -r, sort -u, uniq, uniq -c, \
        grep foo, grep -v foo, grep -i FOO, grep -c o, grep -vc o, grep -n a, grep -E foo|b$, \
        grep -vE ^foo|x, grep -nE [a-f]o+, grep -iE FOO|X, grep -A1 bar, grep -n -B1 -A2 b, \
        grep -q foo, grep -l foo, grep -Hn foo, grep -Hc foo, grep -F a:b, grep -Fx foo, \
        grep -h foo, grep foo -, grep -v -e foo -e x, grep .";
    // The same with lines that begin with a number.
    let sorts = "sort -n, sort -rn, sort -n -r, sort -nr, uniq -c, sort -u";
    let mut answered = [0; 2];
    for case in 0..300 {
        let numeric = case % 6 == 0;
        let (lines, calls) = if numeric {
            (numbers, sorts)
        } else {
            (lines, calls)
        };
        let lines: Vec<_> = lines.split('|').collect();
        let calls: Vec<_> = calls.split(", ").map(str::trim_start).collect();
        let call = calls[pick(calls.len())];
        let rows: Vec<_> = (0..pick(16)).map(|_| lines[pick(lines.len())]).collect();
        let mut text = rows.join("\n");
        if pick(3) > 0 && !text.is_empty() {
            text.push('\n');
        }
        let argv: Vec<_> = call.split(' ').collect();
        for (c, locale) in [(true, "C"), (false, "en_US.UTF-8")] {
            if let Some(got) = filter(&argv, text.as_bytes(), c) {
                answered[usize::from(c)] += 1;
                let want = program(&argv, locale, &text);
                assert_eq!(shown(&got), shown(&want), "{locale} {call} {text:?}");
            }
        }
    }
    assert!(answered.iter().all(|&n| n > 240), "{answered:?} of 300");
    // What the programs refuse, read in their own way or take from files.
    for call in "tail -0, tail -n 0, tail -n 010, tail -n +0, tail +2, tail -r, tail -f, \
        tail -n 2 x, cut -c1-2,4, cut -c0-1, cut -c3-1, cut -c, grep, grep foo x, grep -r foo, \
        grep -m1 foo, grep -o foo, grep -f x, grep -Z foo, head -c 3, sort -k2, sort -t: -k2, \
        sort -ru, sort -nu, sort -h, sort x, sort -, uniq -d, uniq x"
        .split(", ")
    {
        let argv: Vec<_> = call.trim_start().split(' ').collect();
        assert_eq!(filter(&argv, b"1 foo\n2 bar\n", false), None, "{call}");
    }
    for text in ["1.5", "-1", "x", "", "1,000", "1a", "1234567890123456789"] {
        assert_eq!(
            filter(&["sort", "-n"], format!("{text}\n2\n").as_bytes(), true),
            None,
            "{text}"
        );
    }
    let long = b"a\n".repeat(4096);
    assert_eq!(filter(&["cut", "-c1"], b"a\xffb\n", false), None);
    assert_eq!(filter(&["sort"], b"a\xffb\n", false), None);
    assert_eq!(filter(&["sort"], "\t\n\u{3c0}\n".as_bytes(), false), None);
    assert_eq!(
        filter(
            &["uniq"],
            "e\u{301}\n\u{e9}\n\u{1f600}\n\u{3c0}\n".as_bytes(),
            false
        ),
        None
    );
    assert_eq!(filter(&["grep", "a"], b"a\0b\n", false), None);
    assert_eq!(filter(&["grep", "-q", "a"], &long, false), None);
}

#[cfg(test)]
#[test]
fn ls_answers_like_the_program() {
    let dir = std::env::temp_dir().join(format!("jutils-ls-{}", std::process::id()));
    fs::create_dir_all(dir.join("d/sub")).unwrap();
    for name in [
        "b.x",
        "a.x",
        "B.y",
        "d/z",
        "d/a",
        "\u{e9}t\u{e9}",
        ".h",
        "a-b",
        "ab",
        "a_b",
    ] {
        fs::write(dir.join(name), "").unwrap();
    }
    std::os::unix::fs::symlink("d", dir.join("l")).unwrap();
    std::os::unix::fs::symlink("none", dir.join("dead")).unwrap();
    // Two of them are equally old.
    for (name, age) in [("a.x", 5), ("B.y", 50), ("d", 20), ("b.x", 5), ("d/a", 9)] {
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(1000 - age);
        let time = time
            .duration_since(std::time::UNIX_EPOCH)
            .map(|t| std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.as_secs()));
        let file = fs::File::open(dir.join(name)).unwrap();
        file.set_modified(time.unwrap()).unwrap();
    }
    let mut wrong = Vec::new();
    for (line, answered) in [
        ("b.x a.x B.y", true),
        ("d/z a.x d/a ./b.x", true),
        ("-d d l b.x d/ . ..", true),
        ("-1d d a.x", true),
        ("-1 b.x a.x", true),
        ("a-b ab a_b B.y b.x \u{e9}t\u{e9} .h", true),
        ("dead a.x", true),
        ("", true),
        ("-1 d", true),
        ("-a", true),
        ("-t d", true),
        ("l a.x", true),
        ("l", true),
        ("d/ l/ ./d .", true),
        ("-a d d/sub", true),
        ("-1A . d", true),
        ("-t a.x B.y d b.x l dead", true),
        ("-dt a.x d B.y d/sub l dead", true),
        ("-1 -t -d b.x a.x", true),
        ("-t d/", true),
        ("-ta d", false),
        ("a.x/", false),
        ("missing a.x", false),
        ("a.x -d", false),
        ("-", false),
        ("-l a.x", false),
        ("-- a.x", false),
    ] {
        let args: Vec<_> = line.split(' ').filter(|word| !word.is_empty()).collect();
        let argv: Vec<_> = std::iter::once("ls").chain(args.iter().copied()).collect();
        for (c, locale) in [(true, "C"), (false, "en_US.UTF-8")] {
            let got = read(&dir, &argv, c, &mut None);
            let want = std::process::Command::new("/bin/ls")
                .args(&args)
                .current_dir(&dir)
                .env_clear()
                .env("LC_ALL", locale)
                .output()
                .unwrap();
            if got.is_some() != answered
                || got.is_some_and(|(code, out)| code != 0 || out != want.stdout)
            {
                wrong.push((line, locale));
            }
        }
    }
    fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{wrong:?}");
}
