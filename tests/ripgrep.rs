//! Folder searches against ripgrep itself. Without ripgrep on PATH there is nothing to compare.
#![cfg(target_os = "macos")]
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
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
    "\\S+foo",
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
        if path.exists() {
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
            ] {
                if pick.below(if option == "-n" { 2 } else { 11 }) == 0 {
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
                n => Some(files[pick.below(n)].as_path()).filter(|_| pick.below(7) == 0),
            };
            let paths = if input.is_some() {
                0
            } else {
                pick.of(&[0, 1, 1, 2])
            };
            for _ in 0..paths {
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
            // A direct call starts ripgrep, which is not there.
            if matches!(got.status.code(), Some(2 | 127)) {
                assert!(got.stdout.is_empty(), "{args:?}");
                continue;
            }
            own += 1;
            let sorted = ["--no-config", "--sort", "path"];
            let want = run(&rg, &sorted, &args, at, &home, input);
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
        ("work/a/.gitignore", "!git.txt\n"),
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
    let want = "a/both.txt\na/free.txt\na/git.txt\na/kept.txt\na/last.txt\n\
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
            assert_eq!(list(bin, &["batch", "rg"], options), theirs, "{options:?}");
        }
    }
}
