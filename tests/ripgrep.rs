//! Folder searches against ripgrep itself and against macOS grep. Without ripgrep on PATH
//! there is nothing to compare its form with.
#![cfg(target_os = "macos")]
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }
    fn of<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
    }
}

const NAMES: &[&str] = &[
    "a",
    "b",
    "lib",
    "x.log",
    "y.py",
    ".env",
    "out",
    "a b",
    "node18",
    "keep.log",
    ".hid",
    "caf\u{e9}",
    "src",
    "x.ts",
    "t.min.js",
    "q.tar.gz",
    "[x]",
];
const RULES: &[&str] = &[
    "a",
    "b/",
    "/lib",
    "*.log",
    "!keep.log",
    "*.py[co]",
    "lib/*",
    "!lib/a",
    "/a/b",
    "node[0-9]*",
    ".*",
    "# note",
    "",
    "**/lib",
    "a/*.py",
    "b ",
    "*",
    "*/",
    "?",
    "a?b",
    "!*.py",
    "a/**",
    "a/**/b",
    "[!a]",
    "*o*b*",
    "a*/**/*b",
    "*[!x]a*b*",
    "**/*b*/**",
    "caf\u{e9}",
    "!.env",
    "!.hid/",
    "*.{ts,py}",
    "\\#y",
    "src/**/x.ts",
    "a\\ b",
    "!src",
    "x.ts  ",
];
const GLOBS: &[&str] = &[
    "*.py",
    "*.{ts,py,log}",
    "!*.log",
    "!**/lib/**",
    "!lib/**",
    "src/**",
    "**/a/**",
    "!a",
    "*",
    "/a/*",
    ".env",
    "!.env",
    "*b*",
    "/src",
];
const LINES: &[&str] = &[
    "",
    "foo",
    "bar",
    "foo bar",
    "a.b",
    "axb",
    "kiss 42",
    "KISS",
    "\tx = 7;",
    "foo_bar",
    "x\r",
    "caf\u{e9} foo",
    "\u{17f}oo \u{212a}iss",
    "\u{a0}foo",
    "foo\u{e9}",
    "aa",
    "\u{e9}",
    "barfoo",
    "\u{c9} foo",
    "\u{e4}\u{416}",
    "\u{c4}\u{436}",
    "foo-bar",
];
const PATTERNS: &[&str] = &[
    "foo",
    "bar",
    "^foo",
    "bar$",
    "foo|bar",
    "a.b",
    "a\\.b",
    "\\bfoo\\b",
    "\\w+ \\d+",
    "^\\s*x",
    "[^a-z]",
    "f.*r",
    "",
    "(?i)kiss",
    "[^a]b",
    "\\s",
    "o\\s*",
    "\\p{Lu}",
    "(foo",
    "\\W$",
    "^.$",
    "(foo|kiss) ",
    "kiss",
    "^$",
    "x*",
    "caf\u{e9}",
    "zzz",
    "\u{c9}",
    "\u{e4}",
    "\u{416}|x",
    "foo|\u{c9}x?",
    "\u{17f}",
    "\\S+foo",
    "\\x66oo",
    "o\\x09",
    "[^\\n]o",
];

fn tree(root: &Path, pick: &mut Random) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut folders = vec![root.to_path_buf()];
    let mut files = Vec::new();
    for _ in 0..pick.below(9) {
        let folder = folders[pick.below(folders.len())].join(pick.of(NAMES));
        if fs::create_dir(&folder).is_ok() {
            folders.push(folder);
        }
    }
    for _ in 0..4 + pick.below(24) {
        let name = pick.of(NAMES).to_owned() + pick.of(&["", "1", "2.ts"]);
        let path = folders[pick.below(folders.len())].join(name);
        // Also nothing through a link, which can point to itself.
        if path.symlink_metadata().is_ok() {
            continue;
        }
        let lines: Vec<_> = (0..pick.below(9)).map(|_| pick.of(LINES)).collect();
        let mut text = lines.join("\n").into_bytes();
        match pick.below(24) {
            0 => {
                let _ = std::os::unix::fs::symlink("a", &path);
                continue;
            }
            1 => text.extend(b"\nx\0foo\n"),
            2 => text.splice(..0, *b"\xef\xbb\xbf").for_each(drop),
            3 => text.extend(b"\nfoo\xff bar\xfe\n"),
            // The NUL comes after some pieces that were searched.
            4 => {
                text = b"foo and more\nnothing\n".repeat(9000);
                text.extend(b"foo\0bar\nfoo\n");
            }
            5 => {}
            _ => text.push(b'\n'),
        }
        fs::write(&path, text).unwrap();
        files.push(path);
    }
    for folder in &folders {
        for (name, rare) in [(".gitignore", 4), (".ignore", 12), (".rgignore", 12)] {
            if pick.below(rare) == 0 {
                let rules: Vec<_> = (0..1 + pick.below(4)).map(|_| pick.of(RULES)).collect();
                fs::write(folder.join(name), rules.join("\n")).unwrap();
            }
        }
        if pick.below(if folder == root { 3 } else { 14 }) == 0 {
            let place = folder.join(pick.of(&[".git", ".git", ".jj"])).join("info");
            fs::create_dir_all(&place).unwrap();
            fs::write(place.join("exclude"), pick.of(RULES)).unwrap();
        }
    }
    (folders, files)
}

fn run(
    program: &str,
    first: &[&str],
    args: &[String],
    at: &Path,
    home: &Path,
    input: Option<&Path>,
) -> Output {
    Command::new(program)
        .args(first)
        .args(args)
        .current_dir(at)
        .env_clear()
        .env("HOME", home)
        // No ripgrep on this PATH, so every answer comes from JUtils.
        .env("PATH", "/usr/bin:/bin")
        .stdin(input.map_or(Stdio::null(), |file| fs::File::open(file).unwrap().into()))
        .output()
        .unwrap()
}

fn ripgrep() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&path).map(|dir| dir.join("rg"));
    let program = found.into_iter().find(|rg| rg.is_file())?;
    Some(program.to_str()?.to_owned())
}

/// The later searches of a batch do not open again what the earlier ones have read.
#[test]
fn searches_in_a_batch_answer_like_single_ones() {
    let number = |name, other| std::env::var(name).map_or(other, |v| v.parse().unwrap());
    let mut pick = Random(number("JUTILS_SEED", 5));
    let bin = env!("CARGO_BIN_EXE_jutils");
    let mut own = 0;
    for case in 0..number("JUTILS_CASES", 12) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let (folders, _) = tree(&home, &mut pick);
        let stages: Vec<Vec<String>> = (0..2 + pick.below(4))
            .map(|_| {
                if pick.below(3) == 0 {
                    let place = &folders[pick.below(folders.len())];
                    let place = place.strip_prefix(&home).unwrap();
                    let options = pick.of(&["-rn", "-rl", "-rniE", "-rhF", "-rC1"]);
                    let words = ["grep", options, "-e", pick.of(PATTERNS)].map(str::to_owned);
                    return [&words[..], &[format!("./{}", place.display())]].concat();
                }
                let mut words = vec!["rg"];
                let options =
                    "--hidden --no-ignore --files -d2 -tpy -n -i -w -l -c -v -x -F -A1 -H";
                for option in options.split(' ').chain(["-I", "-o", "-m2"]) {
                    if pick.below(9) == 0 {
                        words.push(option);
                    }
                }
                if pick.below(3) == 0 {
                    words.extend(["-g", pick.of(GLOBS)]);
                }
                if !words.contains(&"--files") {
                    words.push(pick.of(PATTERNS));
                }
                let mut stage: Vec<_> = words.into_iter().map(str::to_owned).collect();
                if pick.below(2) == 0 {
                    let place = &folders[pick.below(folders.len())];
                    let place = place.strip_prefix(&home).unwrap();
                    stage.push(format!("./{}", place.display()));
                }
                let filter = pick.of(&["", "", "", ":: sort", ":: tail -2", ":: head -3"]);
                stage.extend(filter.split_whitespace().map(str::to_owned));
                stage
            })
            .collect();
        let (mut code, mut text, mut words) = (0, Vec::new(), String::new());
        for (i, stage) in stages.iter().enumerate() {
            let one = run(bin, &["batch"], stage, &home, &home, None);
            text.extend(one.stdout);
            let note = String::from_utf8(one.stderr).unwrap();
            words += &note.replace("stage 1 ", &format!("stage {} ", i + 1));
            let status = one.status.code().unwrap();
            if status != 0 && !note.contains("unavailable") {
                let tool = &stage[0];
                words += &format!("jutils: batch stage {} ({tool}) returned non-zero\n", i + 1);
            }
            own += usize::from(status < 2);
            code = if code == 0 { status } else { code };
        }
        let all = stages.join(&":::".to_owned());
        let got = run(bin, &["batch"], &all, &home, &home, None);
        assert_eq!(
            (
                got.status.code(),
                String::from_utf8_lossy(&got.stdout),
                String::from_utf8_lossy(&got.stderr)
            ),
            (
                Some(code),
                String::from_utf8_lossy(&text),
                String::from_utf8_lossy(words.as_bytes())
            ),
            "case {case} {stages:?} in {}",
            dir.keep().display()
        );
    }
    assert!(own > 0);
}

/// Another program writes beside a batch, always the same size and time. Each search has to show
/// at least what was written before it began.
#[test]
fn a_batch_shows_what_is_written_beside_it() {
    use std::{
        os::unix::fs::FileExt,
        sync::atomic::{AtomicBool, Ordering},
        time::UNIX_EPOCH,
    };
    const FILES: usize = 31;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let [tree, new, clock] = ["tree", "new", "clock"].map(|name| home.join(name));
    fs::create_dir(&tree).unwrap();
    let row = |word, n: usize| format!("{word} {n:09}\n");
    let replace = |path: &Path, row: String| {
        fs::write(&new, row).unwrap();
        let file = fs::File::open(&new).unwrap();
        file.set_modified(UNIX_EPOCH).unwrap();
        fs::rename(&new, path).unwrap();
    };
    let write = |n: usize| {
        let path = tree.join((n % FILES).to_string());
        if n < FILES || n.is_multiple_of(2) {
            return replace(&path, row("count", n));
        }
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.write_all_at(row("count", n).as_bytes(), 0).unwrap();
        file.set_modified(UNIX_EPOCH).unwrap();
    };
    (0..FILES).for_each(write);
    replace(&clock, row("clock", FILES - 1));
    let searches = [
        "rg -IN count tree",
        "rg -IN --no-ignore ^count tree",
        "grep -rh count tree",
    ];
    let batch = searches.map(|search| format!("cat clock ::: {search}"));
    let words: Vec<_> = batch.join(" ::: ").split(' ').map(str::to_owned).collect();
    let stop = AtomicBool::new(false);
    let batches: Vec<_> = std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in (FILES..).take_while(|_| !stop.load(Ordering::Relaxed)) {
                write(n);
                replace(&clock, row("clock", n));
            }
        });
        let bin = env!("CARGO_BIN_EXE_jutils");
        let batches = (0..40).map(|_| run(bin, &["batch"], &words, &home, &home, None));
        let batches = batches.collect();
        stop.store(true, Ordering::Relaxed);
        batches
    });
    let mut changes = 0;
    for batch in batches {
        let (mut done, mut rows) = (0, 0);
        for line in String::from_utf8(batch.stdout).unwrap().lines() {
            let (word, n) = line.split_once(' ').unwrap();
            let n: usize = n.parse().unwrap();
            if word == "clock" {
                changes += if done > 0 { n - done } else { 0 };
                done = n;
                continue;
            }
            rows += 1;
            // The last one for this file that was written before.
            let least = done - (done - n % FILES) % FILES;
            assert!(n >= least, "{n} instead of {least} or later");
        }
        assert_eq!(rows, 3 * FILES, "{:?}", String::from_utf8(batch.stderr));
    }
    assert!(changes > 0);
}

/// `JUTILS_CASES=2000 JUTILS_SEED=7` for the long comparison.
#[test]
fn folder_searches_answer_like_ripgrep() {
    let Some(rg) = ripgrep() else { return };
    let number = |name, other| std::env::var(name).map_or(other, |v| v.parse().unwrap());
    let cases = number("JUTILS_CASES", 40);
    let mut pick = Random(number("JUTILS_SEED", 5));
    let (mut own, mut all) = (0, 0);
    for case in 0..cases {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let root = home.join("work");
        fs::create_dir(&root).unwrap();
        let (folders, files) = tree(&root, &mut pick);
        if pick.below(3) == 0 {
            fs::create_dir_all(home.join(".config/git")).unwrap();
            fs::write(home.join(".config/git/ignore"), pick.of(RULES)).unwrap();
        }
        let link = root.join("to");
        std::os::unix::fs::symlink(&folders[pick.below(folders.len())], &link).unwrap();
        for _ in 0..5 {
            let at = &folders[pick.below(folders.len())];
            let mut args: Vec<String> = Vec::new();
            for option in [
                "-n",
                "-i",
                "-w",
                "-l",
                "-c",
                "-v",
                "-x",
                "-F",
                "-A1",
                "-B2",
                "-C1",
                "-H",
                "-I",
                "-uu",
                "--hidden",
                "--no-ignore",
                "-o",
                "-m2",
                "--max-count=1",
                "-d2",
                "--max-depth=1",
                "-tpy",
                "--type=ts",
            ] {
                if pick.below(if option == "-n" { 2 } else { 15 }) == 0 {
                    args.push(option.to_owned());
                }
            }
            for _ in 0..pick.of(&[0, 0, 1, 2]) {
                args.extend(["-g".to_owned(), pick.of(GLOBS).to_owned()]);
            }
            args.push(
                match pick.below(10) {
                    0 => "--files",
                    _ => pick.of(PATTERNS),
                }
                .to_owned(),
            );
            let input = match files.len() {
                0 => None,
                n => {
                    let file = files[pick.below(n)].as_path();
                    (pick.below(7) == 0).then_some(file)
                }
            };
            let paths = if input.is_some() {
                0
            } else {
                pick.of(&[0, 1, 1, 2])
            };
            for _ in 0..paths {
                if pick.below(9) == 0 {
                    let link = match at.strip_prefix(&root) {
                        Ok(below) if below.as_os_str().is_empty() => pick.of(&["to", "./to/"]),
                        _ => link.to_str().unwrap(),
                    };
                    args.push(pick.of(&[link, "none", "./none/x"]).to_owned());
                    continue;
                }
                let list = if pick.below(4) == 0 && !files.is_empty() {
                    &files
                } else {
                    &folders
                };
                let path = &list[pick.below(list.len())];
                args.push(match path.strip_prefix(at) {
                    Ok(below) if pick.below(3) > 0 => format!("./{}", below.display()),
                    _ => path.display().to_string(),
                });
            }
            all += 1;
            let bin = env!("CARGO_BIN_EXE_jutils");
            let first: &[&str] = if input.is_some() {
                &["rg"]
            } else {
                &["batch", "rg"]
            };
            let got = run(bin, first, &args, at, &home, input);
            // One thread has more words about a path that is not there.
            let words = |out: &Output| -> Vec<String> {
                let short = |line: &str| match line.split_once(": IO error for operation on ") {
                    Some((path, rest)) => format!("{path}: {}", rest.rsplit_once(": ").unwrap().1),
                    None => line.to_owned(),
                };
                let text = String::from_utf8_lossy(&out.stderr).into_owned();
                text.lines().map(short).collect()
            };
            let missing = words(&got).iter().any(|line| line.contains("none"));
            // A direct call starts ripgrep, which is not there.
            if matches!(got.status.code(), Some(2 | 127)) && !missing {
                assert!(got.stdout.is_empty(), "{args:?}");
                continue;
            }
            own += 1;
            let sorted = ["--no-config", "--sort", "path"];
            let want = run(&rg, &sorted, &args, at, &home, input);
            assert_eq!(words(&got), words(&want), "{args:?}");
            assert_eq!(
                (got.status.code(), String::from_utf8_lossy(&got.stdout)),
                (want.status.code(), String::from_utf8_lossy(&want.stdout)),
                "case {case} at {} {args:?} in {}",
                at.display(),
                dir.keep().display()
            );
        }
    }
    assert!(own * 2 > all, "{own} of {all}");
}

/// `JUTILS_CASES=2000 JUTILS_SEED=7` for the long comparison.
#[test]
fn recursive_searches_answer_like_macos_grep() {
    let number = |name, other| std::env::var(name).map_or(other, |v| v.parse().unwrap());
    let cases = number("JUTILS_CASES", 25);
    let mut pick = Random(number("JUTILS_SEED", 5));
    for case in 0..cases {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let root = home.join("work");
        fs::create_dir(&root).unwrap();
        let (mut folders, _) = tree(&root, &mut pick);
        // JUtils leaves out private names, macOS grep does not.
        for folder in &folders {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = entry.file_name();
                if name.to_str().unwrap().starts_with(".env") || name == ".git" {
                    let path = entry.path();
                    let _ = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(&path));
                }
            }
        }
        folders.retain(|folder| folder.is_dir());
        // Enough files for several threads, and sizes around the first read.
        for i in 0..pick.of(&[0, 0, 0, 200]) {
            let path = folders[pick.below(folders.len())].join(format!("m{i}"));
            fs::write(path, pick.of(LINES)).unwrap();
        }
        // For these macOS grep has a message or an answer of its own.
        let closed =
            ["closed", "closed.ts"].map(|name| folders[pick.below(folders.len())].join(name));
        let _socket = (pick.below(3) == 0).then(|| {
            fs::create_dir(&closed[0]).unwrap();
            for file in [&closed[0].join("x.ts"), &closed[1]] {
                fs::write(file, "foo\nbar\n").unwrap();
            }
            fs::create_dir(closed[0].join("lib")).unwrap();
            symlink("x.ts", closed[0].join("link.ts")).unwrap();
            for path in &closed {
                let mode = [0, 0, 0o111, 0o444][pick.below(4)];
                fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            }
            // The path of the tree can be too long for a socket.
            let socket = UnixListener::bind(home.join("s")).unwrap();
            let place = folders[pick.below(folders.len())].join("s1.ts");
            fs::rename(home.join("s"), place).unwrap();
            socket
        });
        symlink("work", home.join("link")).unwrap();
        let links = [home.join("link"), home.join("link/"), root.join("none")];
        for size in [65_535, 65_536, 65_537] {
            if pick.below(4) == 0 {
                let mut text = b"nothing\n".repeat(size / 8 + 1);
                text.truncate(size - 4);
                text.extend(pick.of(&[&b"\nfoo"[..], b"foo\n", b"\0foo", b"\xffoo\n"]));
                let path = folders[pick.below(folders.len())].join(size.to_string());
                fs::write(path, text).unwrap();
            }
        }
        for _ in 0..4 {
            let at = &folders[pick.below(folders.len())];
            let mut args = vec!["-r".to_owned()];
            for option in [
                "-n",
                "-l",
                "-h",
                "-i",
                "-x",
                "-I",
                "-F",
                "-E",
                "-A1",
                "-C2",
                "-o",
                "-w",
                "-a",
                "-m1",
                "-R",
                "--include=*.ts",
                "--exclude=m1*",
                "--exclude-dir=lib",
                "--exclude-dir=*c/",
                "-ebar",
            ] {
                if pick.below(if option == "-n" { 2 } else { 9 }) == 0 {
                    args.push(option.to_owned());
                }
            }
            args.extend(["-e".to_owned(), pick.of(PATTERNS).to_owned()]);
            for _ in 0..pick.of(&[0, 1, 1, 2]) {
                let path = &folders[pick.below(folders.len())];
                args.push(match path.strip_prefix(at) {
                    Ok(below) if pick.below(3) > 0 => format!("./{}", below.display()),
                    _ => path.display().to_string(),
                });
                if pick.below(3) == 0 {
                    args.last_mut().unwrap().push('/');
                }
                if pick.below(6) == 0 {
                    args.push(links[pick.below(links.len())].display().to_string());
                }
            }
            let locale = pick.of(&["C", "en_US.UTF-8"]);
            let to_file = pick.below(2) == 0;
            let answer = |program: &str, first: &[&str]| {
                let place = home.join("answer");
                let mut cmd = Command::new(program);
                cmd.args(first).args(&args).current_dir(at).env_clear();
                cmd.env("LC_ALL", locale).stdin(Stdio::null());
                if to_file {
                    cmd.stdout(fs::File::create(&place).unwrap());
                }
                let mut out = cmd.output().unwrap();
                if to_file {
                    out.stdout = fs::read(&place).unwrap();
                }
                let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
                (out.status.code(), text(&out.stdout), text(&out.stderr))
            };
            assert_eq!(
                answer(env!("CARGO_BIN_EXE_jutils"), &["grep"]),
                answer("/usr/bin/grep", &[]),
                "case {case} {locale} file {to_file} at {} {args:?} in {}",
                at.display(),
                dir.keep().display()
            );
        }
        for path in &closed {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        }
    }
}

/// Agents often name a folder that is not there. That needs no other program.
#[test]
fn a_missing_path_gets_the_words_and_the_code_of_ripgrep() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/a"), "x\n").unwrap();
    std::os::unix::fs::symlink("none", dir.path().join("broken")).unwrap();
    for args in [
        &["-n", "x", "none", "sub"][..],
        &["-n", "x", "none"],
        &["-l", "x", "none", "broken", "none/x"],
        &["--files", "sub/a/b", "sub"],
        &["--files", "none"],
        &["--no-messages", "x", "sub", "none"],
        &["-c", "x", "sub/a/", "sub/a"],
        &["y", "sub", "none"],
    ] {
        let args: Vec<_> = args.iter().map(|&arg| arg.to_owned()).collect();
        let answer = |program: &str, first: &[&str]| {
            let got = run(program, first, &args, dir.path(), dir.path(), None);
            let text = |bytes| String::from_utf8(bytes).unwrap();
            (got.status.code(), text(got.stdout), text(got.stderr))
        };
        let want = answer(&rg, &["--no-config"]);
        assert_eq!(want.0, Some(2));
        assert_eq!(
            answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]),
            want,
            "{args:?}"
        );
    }
}

/// A shell names every file for `folder/*.py`.
#[test]
fn many_named_files_answer_like_ripgrep() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut names: Vec<_> = (0..150).map(|i| format!("{i}.py")).collect();
    for (i, name) in names.iter().enumerate() {
        fs::write(
            dir.path().join(name),
            format!("one {i}\ntwo\n").repeat(i % 7),
        )
        .unwrap();
    }
    std::os::unix::fs::symlink("8.py", dir.path().join("link")).unwrap();
    names.extend(["link", "none", "3.py", "none"].map(str::to_owned));
    for options in [
        &["-n"][..],
        &["-c"],
        &["-l"],
        &["-C1"],
        &["-v"],
        &["-oI"],
        &["-m1"],
    ] {
        let mut args: Vec<_> = options.iter().map(|&arg| arg.to_owned()).collect();
        args.push("one [1-8]".to_owned());
        args.extend(names.clone());
        let answer = |program: &str, first: &[&str]| {
            let got = run(program, first, &args, dir.path(), dir.path(), None);
            (got.status.code(), String::from_utf8(got.stdout).unwrap())
        };
        let want = answer(&rg, &["--no-config", "--sort", "path"]);
        assert_eq!(
            answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]),
            want,
            "{options:?}"
        );
    }
}

/// Large text goes to another engine, which must not match across lines.
#[test]
fn large_files_answer_like_ripgrep() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    let row = "one kiss\n\ntwo caf\u{e9} KISS\nb\n";
    for text in [
        row.repeat(40_000),
        row.replace('\u{e9}', "e").repeat(40_000),
    ] {
        fs::write(dir.path().join("in"), text + "last \u{212a}iss").unwrap();
        for args in [
            ["-in", "kiss"],
            ["-c", "s\\s*t"],
            ["-n", "[^a]b"],
            ["-c", "^$"],
            ["-wc", "caf."],
        ] {
            let args: Vec<_> = args
                .iter()
                .chain(&["in"])
                .map(|&arg| arg.to_owned())
                .collect();
            let got = run(
                env!("CARGO_BIN_EXE_jutils"),
                &["batch", "rg"],
                &args,
                dir.path(),
                dir.path(),
                None,
            );
            let want = run(&rg, &["--no-config"], &args, dir.path(), dir.path(), None);
            assert!(
                got.status == want.status && got.stdout == want.stdout,
                "{args:?}"
            );
        }
    }
}

/// A film or an archive in the folder had sent the whole search to ripgrep.
#[test]
fn a_file_ends_at_its_first_nul_however_large_it_is() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    for (name, rows, size) in [
        ("film", 1, 65 << 20),
        ("a", 1, 70_000),
        ("b", 10_000, 100_000),
        ("c", 60_000, 700_000),
        ("d", 10_000, 90_000),
    ] {
        // Behind the rows of nine bytes come zeros that take no place on the disk.
        let mut file = fs::File::create(dir.path().join(name)).unwrap();
        file.write_all("one kiss\n".repeat(rows).as_bytes())
            .unwrap();
        file.set_len(size).unwrap();
    }
    for option in ["-n", "-c", "-l", "-vc", "-in"] {
        let args = [option, "kiss"].map(str::to_owned);
        let answer = |program: &str, first: &[&str]| {
            let got = run(program, first, &args, dir.path(), dir.path(), None);
            (got.status.code(), String::from_utf8(got.stdout).unwrap())
        };
        let want = answer(&rg, &["--no-config", "--sort", "path"]);
        assert!(
            answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]) == want,
            "{option}"
        );
    }
}

/// One thread of ripgrep keeps the buffer that a long row made larger. The files behind that row
/// then end at another place before their first NUL.
#[test]
fn a_long_row_moves_the_ends_of_other_files() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    for (long, rows) in [
        (65_535, 40_000),
        (65_536, 40_000),
        (300_000, 99_000),
        (300_000, 20_000),
    ] {
        let folder = dir.path().join(format!("{long} {rows}"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"), "a".repeat(long) + "\n").unwrap();
        fs::write(folder.join("b"), format!("kiss\n{}\0", "x\n".repeat(rows))).unwrap();
        fs::write(folder.join("c"), "kiss\n").unwrap();
        for (options, around) in [
            (&["-l"][..], false),
            (&["-n"], false),
            (&["-C1"], true),
            (&["-A9", "-e", "none"], true),
        ] {
            for one in ["--sort=path", "-j1"] {
                let args = [&[one], options, &["-e", "kiss"]].concat();
                let args: Vec<_> = args.into_iter().map(str::to_owned).collect();
                let answer = |program: &str, first: &[&str]| {
                    let got = run(program, first, &args, &folder, dir.path(), None);
                    let text = String::from_utf8(got.stdout).unwrap();
                    // With `-j1` alone ripgrep has the order of the folder.
                    let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
                    lines.sort();
                    (got.status.code(), lines)
                };
                let want = answer(&rg, &["--no-config"]);
                let own = answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]);
                // ripgrep is not there for what is left to it.
                let left = own.0 == Some(127) && (long > 65_535 || around);
                assert!(left || own == want, "{long} {args:?} {own:?} {want:?}");
            }
        }
    }
}

/// The rows around a hit stay in the buffer of ripgrep. The next piece of the file is shorter then.
#[test]
fn rows_around_a_hit_move_the_piece_with_the_first_nul() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    let row = "some row.\n";
    for (before, behind) in [(10_000, 3_049), (6_600, 3), (6_000, 500), (6_000, 9)] {
        let text = [&row.repeat(before), "needle\n", &row.repeat(behind), "\0"].concat();
        fs::write(dir.path().join("f"), &text).unwrap();
        for option in ["-C100", "-B9", "-A9", "-lC9"] {
            let args = [option, "needle"].map(str::to_owned);
            let answer = |program: &str, first: &[&str]| {
                let got = run(program, first, &args, dir.path(), dir.path(), None);
                (got.status.code(), String::from_utf8(got.stdout).unwrap())
            };
            let want = answer(&rg, &["--no-config"]);
            let own = answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]);
            // ripgrep is not there for what is left to it.
            let left = own.0 == Some(127) && text.len() > 65_536;
            assert!(left || own == want, "{before} {args:?} {own:?} {want:?}");
        }
    }
}

/// ripgrep reads three bytes to look for a mark. They are a piece of their own only without one.
#[test]
fn a_mark_does_not_move_the_piece_with_the_first_nul() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    for mark in ["", "\u{feff}"] {
        for first in ["", "a", "ab", "abc"] {
            for nul in 65_532..65_544 {
                let mut text = format!("{mark}{first}\nkiss\n") + &"x\n".repeat(33_000);
                text.truncate(nul);
                text += "\0kiss\n";
                let name = format!("{}{first}{nul}", mark.len());
                fs::write(dir.path().join(name), text).unwrap();
            }
        }
    }
    for option in ["-l", "-c"] {
        let args = [option, "kiss"].map(str::to_owned);
        let answer = |program: &str, first: &[&str]| {
            let got = run(program, first, &args, dir.path(), dir.path(), None);
            (got.status.code(), String::from_utf8(got.stdout).unwrap())
        };
        let want = answer(&rg, &["--no-config", "--sort", "path"]);
        assert_eq!(answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]), want);
    }
}

/// ripgrep looks at a line alone for some patterns. The line end before stray bytes must not count.
#[test]
fn lines_that_start_with_stray_bytes_answer_like_ripgrep() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    for text in [
        &b"x\n\xa9error\n"[..],
        b"\xa9error\nx\n\xa9\xa9error x\nerror\n",
        b"x\n\xa9\n\xa9 \xe9error\n",
    ] {
        fs::write(dir.path().join("in"), text).unwrap();
        for pattern in ["error", "err.r", "\\w+", "\\Berror", "\\B.", "\\b."] {
            for options in ["-n", "-nw", "-cv", "-cvw", "-lw"] {
                let answer = |program: &str, first: &[&str]| {
                    let mut cmd = Command::new(program);
                    cmd.args(first).args([options, pattern, "in"]);
                    let got = cmd.current_dir(&dir).stdin(Stdio::null()).output().unwrap();
                    (got.status.code(), got.stdout)
                };
                assert_eq!(
                    answer(env!("CARGO_BIN_EXE_jutils"), &["rg"]),
                    answer(&rg, &["--no-config"]),
                    "{options} {pattern} {text:?}"
                );
            }
        }
    }
}

/// Rare ways in which macOS grep reads letters and broken text.
#[test]
fn recursive_searches_fold_and_color_like_macos_grep() {
    let dir = tempfile::tempdir().unwrap();
    // The Kelvin sign, a capital i with a dot, a long s, and the first byte of a character.
    let text = b"\xe2\x84\xaaiss\nkiss\n\xc4\xb0d\n\xc5\xbfo\n\tI\xc3\nI\xc3\t\nx\n";
    fs::write(dir.path().join("file"), text).unwrap();
    let grep = |program: &str, first: &[&str], args: &[&str], locale: &str| {
        let mut cmd = Command::new(program);
        cmd.args(first).args(args).arg(".").current_dir(dir.path());
        let done = cmd.env_clear().env("LC_ALL", locale).output().unwrap();
        (
            done.status.code(),
            String::from_utf8_lossy(&done.stdout).into_owned(),
        )
    };
    for pattern in [
        "[k]iss", "kiss", "[K]iss", "[i]d", "[I]d", "id", "[s]o", "[a-z]iss", "[^x]d", "\\W", "I",
        "\\w",
    ] {
        for options in [&["-rn"][..], &["-rni"], &["-rniE"]] {
            for color in [None, Some("--color=never")] {
                for locale in ["C", "en_US.UTF-8"] {
                    let args: Vec<_> = options
                        .iter()
                        .copied()
                        .chain(color)
                        .chain([pattern])
                        .collect();
                    assert_eq!(
                        grep(env!("CARGO_BIN_EXE_jutils"), &["grep"], &args, locale),
                        grep("/usr/bin/grep", &[], &args, locale),
                        "{args:?} {locale}"
                    );
                }
            }
        }
    }
}

/// This reader takes nothing and leaves when the program waits for it.
const FULL: u64 = u64::MAX;

/// Waits until the program ends or a pipe has no more room for it.
fn until_full(reader: &std::io::PipeReader, child: &mut std::process::Child) {
    use std::os::fd::AsRawFd;
    let (mut before, mut same) = (0, 0);
    // The system can give a pipe less room, so nothing new for a second is enough.
    while before < 8 * 8190 && same < 1000 && child.try_wait().unwrap().is_none() {
        let mut now: libc::c_int = 0;
        // SAFETY: FIONREAD writes one number.
        assert_eq!(
            unsafe { libc::ioctl(reader.as_raw_fd(), libc::FIONREAD, &mut now) },
            0
        );
        same = if now == before { same + 1 } else { 0 };
        before = now;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A search with one thread stops at the first piece that nobody reads and does not count the
/// file it is in. Several threads count a file before they write it.
#[test]
fn a_search_without_a_reader_ends_with_the_code_of_ripgrep() {
    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("two")).unwrap();
    for (name, rows) in [
        ("few", 9),
        ("piece", 585),
        // The last piece is the first one that finds no room in the pipe, and one row more.
        ("nine", 9 * 585),
        ("ten", 9 * 585 + 1),
        ("many", 40_000),
        ("two/a", 40_000),
        ("two/b", 9),
    ] {
        fs::write(dir.path().join(name), "a row of text\n".repeat(rows)).unwrap();
    }
    // Each piece of these fills the buffer of ripgrep to the last byte.
    let full = format!("a row {}\n", "x".repeat(57));
    fs::write(dir.path().join("nine full"), full.repeat(9 * 128)).unwrap();
    let cases: &[&[&str]] = &[
        &["row", "nine full"],
        &["row", "few"],
        // Its 8,190 bytes are the last piece, which ripgrep does not look after.
        &["row", "piece"],
        &["row", "nine"],
        &["row", "ten"],
        &["-c", "row", "ten"],
        &["r.w", "nine"],
        &["-n", "r[o]w", "nine"],
        &["row", "many"],
        &["-n", "r.w", "many"],
        &["-c", "row", "many"],
        &["-l", "row", "many"],
        &["row"],
        &["row", "many", "few"],
        &["-j1", "row", "many", "few"],
        &["-j1", "row", "few", "many"],
        &["-j1", "-I", "row", "piece", "few"],
        &["-j1", "-j4", "row", "many", "few"],
        &["row", "two"],
        &["--sort", "path", "row", "two"],
        &["none", "many"],
    ];
    for args in cases {
        for bytes in [0, 100, FULL] {
            // How far ripgrep gets with these before its reader leaves is a matter of luck.
            if bytes == 100 && args.iter().any(|a| a.starts_with("nine") || *a == "ten") {
                continue;
            }
            let run = |program: &str, first: &[&str]| {
                let (reader, writer) = std::io::pipe().unwrap();
                // Either gone before the start, or while the program waits for it.
                let reader = (bytes > 0).then_some(reader);
                let mut child = Command::new(program)
                    .args(first)
                    .args(*args)
                    .current_dir(&dir)
                    .env_remove("RIPGREP_CONFIG_PATH")
                    .stdin(fs::File::open(dir.path().join("many")).unwrap())
                    .stdout(writer)
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                if let Some(reader) = reader {
                    if bytes == FULL {
                        until_full(&reader, &mut child);
                    } else {
                        let mut text = Vec::new();
                        reader.take(bytes).read_to_end(&mut text).unwrap();
                    }
                }
                let mut errors = String::new();
                let stderr = child.stderr.as_mut().unwrap();
                stderr.read_to_string(&mut errors).unwrap();
                (child.wait().unwrap().code(), errors)
            };
            let want = run(&rg, &["--no-config"]);
            let got = run(env!("CARGO_BIN_EXE_jutils"), &["rg"]);
            assert_eq!(got, want, "{args:?} after {bytes} bytes");
        }
    }
}

#[test]
fn rg_leaves_shared_stdin_at_the_chunk_with_its_last_match() {
    use std::io::{Seek, SeekFrom};

    let Some(rg) = ripgrep() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("in");
    let mut data = vec![b'a'; 262_145];
    data[..12].copy_from_slice(b"prefix\n(Y)\n\n");
    fs::write(&path, &data).unwrap();
    for (start, flag) in [(0, "-Nl"), (7, "-Nl"), (0, "-Nm1"), (7, "-Nm1")] {
        let run = |program: &str, prefix: &[&str]| {
            let mut file = fs::File::open(&path).unwrap();
            file.seek(SeekFrom::Start(start)).unwrap();
            let result = Command::new(program)
                .args(prefix)
                .args([flag, "-i", r"\(y\)"])
                .env_clear()
                .env("PATH", Path::new(&rg).parent().unwrap())
                .env("HOME", dir.path())
                .env("LC_ALL", "C")
                .stdin(file.try_clone().unwrap())
                .output()
                .unwrap();
            (result, file.stream_position().unwrap())
        };
        let want = run(&rg, &[]);
        assert!(want.0.status.success() && want.1 < data.len() as u64);
        assert_eq!(run(env!("CARGO_BIN_EXE_jutils"), &["rg"]), want);
    }
}

/// A reader of a live log must see lines before the log ends.
#[test]
fn a_paused_pipe_goes_to_ripgrep_with_every_byte() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("rg");
    fs::write(&fake, "#!/bin/sh\necho started \"$@\"\n/bin/cat\nexit 7\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_jutils"))
        .args(["rg", "x"])
        .env("PATH", dir.path())
        .env_remove("RIPGREP_CONFIG_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"one\n").unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    // Only the pause can bring this line, the pipe is still open.
    output.read_line(&mut line).unwrap();
    assert!(
        line.starts_with("started ") && line.ends_with("x\n"),
        "{line}"
    );
    input.write_all(b"two\n").unwrap();
    drop(input);
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert_eq!(
        (rest.as_str(), child.wait().unwrap().code()),
        ("one\ntwo\n", Some(7))
    );
}

/// Every place that rules can come from, and which one counts.
#[test]
fn each_kind_of_ignore_file_counts_in_its_order() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let work = home.join("work");
    for (path, text) in [
        (".config/git/ignore", "global.txt\nkept.txt\n"),
        ("work/.git/info/exclude", "exclude.txt\n"),
        ("work/.gitignore", "git.txt\n!kept.txt\nboth.txt\n"),
        ("work/.ignore", "ignore.txt\n!both.txt\nlast.txt\n"),
        ("work/.rgignore", "rg.txt\n!last.txt\n"),
        // The class stands for the slash in `b/x9`.
        ("work/a/.gitignore", "!git.txt\n*b[!y]x9\n"),
        ("work/a/b/x9", "x\n"),
        ("work/a/c/x9", "x\n"),
    ] {
        let path = home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    for name in [
        "global", "kept", "exclude", "git", "both", "ignore", "last", "rg", "free",
    ] {
        fs::write(work.join(name).with_extension("txt"), "x\n").unwrap();
        fs::write(work.join("a").join(name).with_extension("txt"), "x\n").unwrap();
    }
    let list = |program: &str, first: &[&str], options: &[&str]| {
        let args: Vec<_> = options.iter().map(|&arg| arg.to_owned()).collect();
        let got = run(program, first, &args, &work, &home, None);
        String::from_utf8(got.stdout).unwrap()
    };
    let bin = env!("CARGO_BIN_EXE_jutils");
    let want = "a/both.txt\na/c/x9\na/free.txt\na/git.txt\na/kept.txt\na/last.txt\n\
                both.txt\nfree.txt\nkept.txt\nlast.txt\n";
    assert_eq!(list(bin, &["batch", "rg"], &["-l", "x"]), want);
    if let Some(rg) = ripgrep() {
        for options in [
            &["-l", "x"][..],
            &["--files"],
            &["--files", "--no-ignore"],
            &["-l", "x", "a"],
        ] {
            let theirs = list(&rg, &["--no-config", "--sort", "path"], options);
            // Release 16 no longer lets a class stand for the slash.
            let same = |list: String| list.replace("a/b/x9\n", "");
            let ours = list(bin, &["batch", "rg"], options);
            assert_eq!(same(ours), same(theirs), "{options:?}");
        }
    }
}

#[test]
fn capitals_of_every_letter_match_with_the_fold_option() {
    let dir = tempfile::tempdir().unwrap();
    let text = "\u{e9} foo\n\u{c9} foo\n\u{e4}\n\u{c4}\n\u{436}\n\u{416}\ns\nk\n";
    fs::write(dir.path().join("in"), text).unwrap();
    fs::write(dir.path().join("ascii"), "s\nk\n").unwrap();
    for (options, pattern, file, count) in [
        ("-ic", "\u{c9}", "in", "2\n"),
        ("-ic", "\u{e4}", "in", "2\n"),
        ("-ic", "\u{416}", "in", "2\n"),
        ("-ivc", "\u{c9}", "in", "6\n"),
        ("-ic", "foo|\u{c4}", "in", "4\n"),
        ("-ic", "\u{e9}|x", "in", "2\n"),
        ("-iFc", "\u{c9} F", "in", "2\n"),
        // The long s and the Kelvin sign are capitals of ASCII letters.
        ("-ic", "\u{17f}|\u{212a}", "ascii", "2\n"),
        ("-iFc", "\u{212a}", "ascii", "1\n"),
        ("-c", "\u{c9}", "in", "1\n"),
    ] {
        let bin = env!("CARGO_BIN_EXE_jutils");
        let input = dir.path().join(file);
        // Every way in has to give the same answer.
        for (first, place, input) in [
            (&["batch", "rg"][..], &[file][..], None),
            (&["rg"], &[file], None),
            (&["batch", "rg", "-I", "-g", file], &["."], None),
            (&["rg"], &[], Some(input.as_path())),
        ] {
            let args: Vec<_> = [&[options, pattern], place].concat();
            let args: Vec<_> = args.into_iter().map(str::to_owned).collect();
            let got = run(bin, first, &args, dir.path(), dir.path(), input);
            assert_eq!(
                String::from_utf8_lossy(&got.stdout),
                count,
                "{first:?} {args:?}"
            );
        }
    }
}

/// Agents work in worktrees. Git keeps the list of all of them in the first checkout.
#[test]
fn worktrees_use_the_rules_of_their_repository() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let main = home.join("main");
    let git = main.join(".git/worktrees/one");
    for folder in [&git, &main.join(".git/info"), &home.join("one/sub")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(main.join(".git/info/exclude"), "secret\nsub/b\n").unwrap();
    for file in ["a", "secret", "sub/a", "sub/b"] {
        fs::write(home.join("one").join(file), "x\n").unwrap();
    }
    let here = format!("gitdir: {}\n", git.display());
    let bin = env!("CARGO_BIN_EXE_jutils");
    for (link, common, want) in [
        (&*here, Some("../..\n"), Some("a\nsub/a\n")),
        (&here, main.join(".git").to_str(), Some("a\nsub/a\n")),
        (&here, None, Some("a\nsecret\nsub/a\nsub/b\n")),
        // ripgrep itself has to answer for these.
        (
            "gitdir: ../main/.git/worktrees/one\n",
            Some("../..\n"),
            None,
        ),
        ("something\n", Some("../..\n"), None),
        ("", Some("../..\n"), None),
    ] {
        fs::write(home.join("one/.git"), link).unwrap();
        let _ = fs::remove_file(git.join("commondir"));
        if let Some(common) = common {
            fs::write(git.join("commondir"), common).unwrap();
        }
        // The file is found in the folder itself, above it and below it.
        for at in ["one", "one/sub", "."] {
            let args = ["-l", "x"].map(str::to_owned);
            let folder = home.join(at);
            let got = run(bin, &["batch", "rg"], &args, &folder, &home, None);
            let list = |out: Output| String::from_utf8(out.stdout).unwrap();
            assert_eq!(got.status.success(), want.is_some(), "{link} {at}");
            let got = list(got);
            assert_eq!(
                got,
                if at == "one" {
                    want.unwrap_or("")
                } else {
                    &got
                },
                "{link}"
            );
            if let Some(rg) = ripgrep().filter(|_| want.is_some()) {
                let sorted = ["--no-config", "--sort", "path"];
                let theirs = list(run(&rg, &sorted, &args, &folder, &home, None));
                assert_eq!(got, theirs, "{link} {at}");
            }
        }
    }
}

/// Nobody writes into these pipes, so a search that opened one would never end.
#[test]
fn pipes_in_place_of_rules_are_left_to_ripgrep() {
    use std::os::unix::fs::OpenOptionsExt;
    use wait_timeout::ChildExt;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    fs::create_dir(home.join("git")).unwrap();
    fs::create_dir(home.join("one")).unwrap();
    fs::write(home.join("one/a"), "x\n").unwrap();
    fs::write(
        home.join("one/.git"),
        format!("gitdir: {}/git\n", home.display()),
    )
    .unwrap();
    for (name, own) in [
        ("none", true),
        ("git/commondir", false),
        ("one/.ignore", false),
    ] {
        let status = Command::new("mkfifo").arg(home.join(name)).status();
        assert!(status.unwrap().success());
        let mut writer = Command::new("/bin/sh")
            .args(["-c", "echo rule > \"$0\""])
            .arg(home.join(name))
            .spawn()
            .unwrap();
        // In one of these the writer waits already.
        for _ in 0..5 {
            let mut child = Command::new(env!("CARGO_BIN_EXE_jutils"))
                .args(["batch", "rg", "-l", "x"])
                .current_dir(home.join("one"))
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .env_remove("RIPGREP_CONFIG_PATH")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let ended = child
                .wait_timeout(std::time::Duration::from_secs(20))
                .unwrap();
            if ended.is_none() {
                child.kill().unwrap();
            }
            assert_eq!(ended.map(|status| status.success()), Some(own), "{name}");
        }
        // The text is still there for ripgrep.
        let mut options = fs::File::options();
        let options = options.read(true).custom_flags(libc::O_NONBLOCK);
        let mut pipe = options.open(home.join(name)).unwrap();
        writer.wait().unwrap();
        let mut text = String::new();
        pipe.read_to_string(&mut text).unwrap();
        assert_eq!(text, "rule\n", "{name}");
        fs::remove_file(home.join(name)).unwrap();
    }
}

/// With `/dev/null` the search went to ripgrep with four threads, and next to other searches it
/// took twice as long as ripgrep itself.
#[test]
fn a_search_for_the_exit_code_alone_needs_no_ripgrep() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("t")).unwrap();
    fs::write(dir.path().join("t/a"), "x\n").unwrap();
    for (word, code) in [("x", 0), ("y", 1)] {
        let status = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .args(["rg", "-n", word, "t"])
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env_remove("RIPGREP_CONFIG_PATH")
            .env_remove("COMMAND_MODE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(code), "{word}");
    }
}

/// Any repository can bring such a rule along.
#[test]
fn a_rule_with_many_stars_takes_no_time() {
    use wait_timeout::ChildExt;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    for (name, text) in [("a".repeat(200), "x\n"), ("a".repeat(199) + "b", "x\n")] {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let six = "*a*a*a*a*a*b";
    let many = "*a*a*a*a*a*a*a*a*a*a*b";
    for (rule, globs) in [
        (six, &[][..]),
        (many, &[]),
        ("**/*a*a*b/**/*a*a*b", &[]),
        ("none", &["-g", "!*a*a*a*a*a*b"]),
    ] {
        fs::write(dir.path().join(".gitignore"), rule).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .args(["batch", "rg", "-c", "x"])
            .args(globs)
            .current_dir(dir.path())
            .env("HOME", dir.path())
            // Without ripgrep a refusal is red too.
            .env("PATH", "/usr/bin:/bin")
            .env_remove("RIPGREP_CONFIG_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let limit = std::time::Duration::from_secs(10);
        let ended = child.wait_timeout(limit).unwrap();
        if ended.is_none() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert_eq!(
            ended.and_then(|status| status.code()),
            Some(0),
            "{rule} {globs:?}"
        );
        let mut got = String::new();
        child.stdout.unwrap().read_to_string(&mut got).unwrap();
        let other = if rule.contains("**") {
            "a".repeat(199) + "b:1\n"
        } else {
            String::new()
        };
        assert_eq!(got, "a".repeat(200) + ":1\n" + &other, "{rule}");
    }
}

/// ripgrep reads `.GitIgnore` with `--sort` and not without, so it answers such calls itself.
#[test]
fn ignore_files_in_other_spellings_are_left_to_ripgrep() {
    for name in [".GitIgnore", ".IGNORE", ".GIT"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(name), "a\n").unwrap();
        fs::write(dir.path().join("a"), "x\n").unwrap();
        let bin = env!("CARGO_BIN_EXE_jutils");
        for (option, code) in [("-l", 2), ("-luu", 0)] {
            let args = [option, "x"].map(str::to_owned);
            let got = run(bin, &["batch", "rg"], &args, dir.path(), dir.path(), None);
            assert_eq!(got.status.code(), Some(code), "{name} {option}");
        }
    }
}

/// ripgrep matches its rules against such paths as written, and its versions differ.
#[test]
fn folders_with_odd_dots_are_left_to_ripgrep() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("lib")).unwrap();
    fs::write(dir.path().join("lib/a"), "x\n").unwrap();
    let bin = env!("CARGO_BIN_EXE_jutils");
    for (folder, code) in [
        ("./.", 2),
        ("././lib", 2),
        (".//lib", 2),
        ("./lib", 0),
        (".", 0),
    ] {
        let args = ["-l", "x", folder].map(str::to_owned);
        let got = run(bin, &["batch", "rg"], &args, dir.path(), dir.path(), None);
        assert_eq!(got.status.code(), Some(code), "{folder}");
    }
}
