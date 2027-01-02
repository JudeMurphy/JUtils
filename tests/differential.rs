//! Compare complete stdout, stderr and exit status with the host BSD tools.
#[path = "../tools/process.rs"]
mod process;
#[path = "../tools/seed.rs"]
mod seed;

use std::{
    env,
    ffi::OsStr,
    fs::{self, File},
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
        process::{CommandExt, ExitStatusExt},
    },
    path::PathBuf,
    process::{Command, Output, Stdio},
    thread,
};
use tempfile::TempDir;

const COMMANDS: &[&[&str]] = &[
    &["nl", "-ba"],
    &["nl"],
    &["grep", "a"],
    &["grep", "-c", "^"],
    &["grep", "-n", "^a"],
    &["grep", "-x", "a"],
    &["grep", "-Fxc", "a"],
    &["grep", "-Fxn", "a"],
    &["sed", "-n", "/a/="],
    &["awk", "/a/ {print NR}"],
    &["awk", r#"/a/ {print NR ":" $0}"#],
    &["awk", r#"$1 == "a" {print $2}"#],
    &["awk", "-F:", r#"$2=="a" {print NR}"#],
    &["grep", "-c", "a$"],
    &["grep", "^a$"],
    &["sed", "-n", "/^a/p"],
    &["sed", "-n", "$p"],
    &["awk", "END {print $0}"],
    &["awk", "NR>=2 && NR<=5"],
    &["awk", "NR==2 {print $2}"],
    &["awk", "{n+=NF} END {print n+0}"],
    &["awk", "length($0)>7 {print NR}"],
    &["awk", "{n+=length($0)} END {print n+0}"],
    &["awk", "{if(length>max)max=length} END {print max+0}"],
    &["awk", "/a$/"],
    &["grep", "-c", "$"],
    &["grep", "-c", "^$"],
    &["grep", "-cv", "^$"],
    &["grep", "-c", "."],
    &["grep", "-vc", "^."],
    &["grep", "-c", ""],
    &["sed", "-n", "$="],
    &["awk", "END {print NR}"],
    &["awk", "/a/"],
    &["awk", "/a/ {print $2}"],
    &["awk", "-F:", "/a/{print $1}"],
    &["awk", "/a/ {n++} END {print n+0}"],
    &["awk", "!seen[$0]++"],
    &["grep", "-i", "a"],
    &["grep", "-ni", "A"],
    &["grep", "-ic", "Ab"],
    &["grep", "-n", "a"],
    &["grep", "-c", "a"],
    &["grep", "-v", "a"],
    &["grep", "-vn", "a"],
    &["grep", "-vc", "a"],
    &["grep", "-Fv", "."],
    &["grep", "-nF", "."],
    &["grep", "-n", "-F", "a"],
    &["grep", "-cF", "aa"],
    &["grep", "-aF", "a"],
    &["grep", "-aFn", "a"],
    &["grep", "-Fc", "a"],
    &["grep", "-F", "."],
    &["grep", "-aFc", "aa"],
    &["cut", "-d", ":", "-f", "2"],
    &["cut", "-d", ":", "-f", "1"],
    &["cut", "-d:", "-f2"],
    &["cut", "-f", "1"],
    &["cut", "-f2"],
    &["cut", "-f4"],
    &["cut", "-b", "2-4"],
    &["cut", "-c", "2-"],
    &["cut", "-b3"],
    &["cut", "-c1-12"],
    &["head", "-c", "13"],
    &["tail", "-c", "5"],
    &["sed", "-n", "2p"],
    &["head"],
    &["head", "-n", "2"],
    &["tail"],
    &["tail", "-n", "3"],
    &["cat"],
    &["cat", "-n"],
    &["sed", "-n", "2,5p"],
    &["sed", "s/a/ab/g"],
    &["sed", "s/aa//g"],
    &["sort", "-u"],
    &["awk", "-F:", "{print $1}"],
    &["awk", "-F", ":", "{print $2}"],
    &["wc"],
    &["wc", "-w"],
    &["wc", "-l"],
    &["wc", "-c"],
    &["wc", "-cl"],
    &["sort"],
    &["sort", "-r"],
    &["uniq"],
    &["uniq", "-c"],
    &["awk", "{print $1}"],
    &["awk", "{print $3}"],
];

const FALLBACK: &[&[&str]] = &[
    &["head", "-n", "-1"],
    &["tail", "-n", "+2"],
    &["head", "-c", "0"],
    &["tail", "-c", "+2"],
    &["cut", "-b", "1-2,4"],
    &["cut", "-c", "4-2"],
    &["cut", "-c", "2--"],
    &["sed", "-n", "0p"],
    &["grep", "-E", "["],
    &["grep", "-n", "^a.*b$"],
    &["grep", "-c", "a.*"],
    &["grep", "-c", "[a-z]"],
    &["cut", "-f", "0"],
    &["sed", "s/a/ä/"],
    &["awk", "{print NF}"],
    &["sort", "-n"],
    &["awk", "-F", "[: ]", "{print $2}"],
    &["sed", "s/./z/g"],
    &["sed", "s/a/&&/g"],
    &["wc", "-m"],
    &["grep", "-i", "A"],
    &["cat", "-b"],
];

const FAST: &[&[&str]] = &[
    &["grep", "one", "in"],
    &["grep", "-n", "one", "in"],
    &["grep", "-nv", "one", "in"],
    &["grep", "-cv", "one", "in"],
    &["grep", "-vF", "two", "in"],
    &["cut", "-b", "2-4", "in"],
    &["cut", "-c3-", "in"],
    &["head", "-c", "4", "in"],
    &["tail", "-c", "5", "in"],
    &["sed", "-n", "2p", "in"],
    &["grep", "-in", "OnE", "in"],
    &["grep", "-ci", "tWo", "in"],
    &["grep", "-c", "two", "in"],
    &["grep", "-nF", "one", "in"],
    &["grep", "-cF", "two", "in"],
    &["sed", "s/one/three/g", "in"],
    &["sort", "-u", "in"],
    &["awk", "-F:", "{print $2}", "in"],
    &["cat", "-n", "in"],
    &["wc", "in"],
    &["wc", "-w", "in"],
    &["cut", "-d:", "-f2", "in"],
    &["cut", "-f2", "in"],
    &["ls", "-1A", "."],
    &["find", ".", "-maxdepth", "1", "-type", "f"],
    &["tr", "a-z", "A-Z"],
];

const BROKEN_PIPE: &[&[&str]] = &[
    &["batch", "rg", "-nF", "a", "in"],
    &["cat", "in"],
    &["sed", "s/a/A/g", "in"],
    &["awk", "-F:", "{print $1}", "in"],
    &["grep", "-aF", "a", "in"],
    &["pipe", "cat", "in", "::", "grep", "-aF", "a"],
    &["batch", "cat", "in", ":::", "cat", "in"],
];

#[cfg(target_os = "macos")]
#[test]
fn originals_runs_a_relative_binary_and_reports_only_exact_private_exclusions() {
    let case = Case::new();
    let release = case.dir.path().join("target/release");
    fs::create_dir_all(&release).unwrap();
    symlink(&case.bin, release.join("jutils")).unwrap();
    let out = Command::new("python3")
        .current_dir(case.dir.path())
        .arg("-I")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/bench/originals.py"))
        .args([
            "--jutils",
            "target/release/jutils",
            "--only",
            "grep",
            "--seed",
            "281247",
            "--case",
            "118",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = String::from_utf8_lossy(&out.stdout);
    for kind in ["direct", "batch"] {
        assert!(
            report
                .lines()
                .any(|line| line.starts_with(&format!("{kind} private ")))
        );
    }
}

struct Case {
    dir: TempDir,
    file: PathBuf,
    bin: PathBuf,
    locale: &'static str,
}

impl Case {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("in");
        let bin = PathBuf::from(
            env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into()),
        )
        .canonicalize()
        .unwrap();
        Self {
            dir,
            file,
            bin,
            locale: "C",
        }
    }

    fn put(&self, bytes: impl AsRef<[u8]>) {
        fs::write(&self.file, bytes).unwrap();
    }

    fn command(&self, exe: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(exe);
        cmd.process_group(0)
            .current_dir(self.dir.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", self.locale)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_PAGER", "cat")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn invoke(&self, args: &[&str], native: bool, redirect: bool) -> Output {
        let mut cmd = if native {
            let tool = if args[0] == "apple-git" {
                "git"
            } else {
                args[0]
            };
            let dir = if matches!(tool, "ls" | "cat" | "realpath" | "pwd" | "date") {
                "/bin"
            } else {
                "/usr/bin"
            };
            let mut cmd = self.command(format!("{dir}/{tool}"));
            cmd.arg0(tool);
            cmd.args(&args[1..]);
            cmd
        } else {
            let mut cmd = self.command(&self.bin);
            cmd.args(args);
            cmd
        };
        if redirect {
            cmd.stdin(File::open(&self.file).unwrap());
        }
        run(&mut cmd)
    }

    fn j(&self, args: &[&str]) -> Output {
        self.invoke(args, false, false)
    }
    fn compare(&self, args: &[&str]) {
        self.check(args, false);
    }
    fn check(&self, args: &[&str], stdin: bool) {
        same(
            args,
            self.invoke(args, false, stdin),
            self.invoke(args, true, stdin),
        );
    }
    fn on_file(&self, cmd: &[&str]) {
        self.compare(&[cmd, &["in"]].concat());
    }

    fn fast_on_file(&self, cmd: &[&str]) {
        let args = [cmd, &["in"]].concat();
        same(
            &args,
            self.j(&[&["batch"], &args[..]].concat()),
            self.invoke(&args, true, false),
        );
    }

    fn check_bytes(&self, data: &[u8]) {
        self.put(data);
        for cmd in COMMANDS {
            self.on_file(cmd);
        }
        for args in [
            &["tr", "-d", "a"][..],
            &["tr", "-d", r"\000"],
            &["tr", "a", "Z"],
            &["tr", "A-Z", "a-z"],
            &["tr", "a-z", "A-Z"],
            &["wc", "-l"],
        ] {
            self.check(args, true);
        }
        let search = self.invoke(&["grep", "-aF", "a", "in"], true, false);
        let lines = memchr::memchr_iter(b'\n', &search.stdout).count();
        let pipe = ["pipe", "cat", "in", "::", "grep", "-aF", "a"];
        same(&pipe, self.j(&pipe), search);
        let wc = format!(" {lines:7}\n");
        expect(
            self.j(&[&pipe[..], &["::", "wc", "-l"]].concat()),
            0,
            wc.as_bytes(),
        );
        expect(
            self.j(&["pipe", "grep", "-aF", "a", "in", "::", "wc", "-l"]),
            0,
            wc.as_bytes(),
        );
    }
}

fn run(cmd: &mut Command) -> Output {
    process::capture(cmd.spawn().unwrap(), 15).unwrap_or_else(|e| panic!("{cmd:?}: {e}"))
}
fn same(args: &[&str], got: Output, want: Output) {
    if got != want {
        for (name, x) in [("got", got), ("expected", want)] {
            eprintln!(
                "{name} {:?}, {} bytes, prefix {:?}, stderr {}",
                x.status,
                x.stdout.len(),
                &x.stdout[..x.stdout.len().min(80)],
                String::from_utf8_lossy(&x.stderr)
            );
        }
        panic!("mismatch on {args:?}");
    }
}
/// The `PATH` has no `/usr/bin`, so no ripgrep is looked up either.
fn without_rg(c: &Case, args: &[&str]) -> Output {
    run(c.command(&c.bin).args(args).env("PATH", "/bin"))
}
/// The batch leaves this to the program of macOS and passes its answer on. That it has no answer of
/// its own shows where no program can start.
fn delegates(c: &Case, args: &[&str]) {
    let args = [&["batch"], args].concat();
    let mut alone = c.command(&c.bin);
    // SAFETY: setrlimit may be called between fork and exec.
    unsafe {
        alone.args(&args).pre_exec(|| {
            let one = libc::rlimit {
                rlim_cur: 1,
                rlim_max: 1,
            };
            match libc::setrlimit(libc::RLIMIT_NPROC, &one) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    let alone = run(&mut alone);
    let err = String::from_utf8_lossy(&alone.stderr);
    assert!(
        err.contains("Resource temporarily unavailable"),
        "{args:?} {err}"
    );
    assert!(
        !alone.status.success() && alone.stdout.is_empty(),
        "{args:?}"
    );
    same(&args, c.j(&args), c.invoke(&args[1..], true, false));
}
/// A batch that goes on after `stage` missed, names it and returns 1.
fn expect_miss(result: Output, stage: &str, bytes: &[u8]) {
    let err = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(1), "{err}");
    assert_eq!(
        err,
        format!("jutils: batch stage {stage} returned non-zero\n")
    );
    assert!(result.stdout == bytes, "output differs");
}
fn expect(result: Output, status: i32, bytes: &[u8]) {
    assert_eq!(
        result.status.code(),
        Some(status),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stderr.is_empty(), status != 2);
    assert!(
        result.stdout == bytes,
        "output differs, got {} bytes expected {}",
        result.stdout.len(),
        bytes.len()
    );
}

#[test]
fn ripgrep_answers_files_and_folders_without_ripgrep() {
    let c = Case::new();
    let path = env::var_os("PATH").unwrap();
    let installed = env::split_paths(&path).any(|dir| dir.join("rg").is_file());
    c.put(b"ok\nfn test\n\nfn other");
    expect(
        c.j(&["batch", "rg", "-n", "fn ", "in"]),
        0,
        b"2:fn test\n4:fn other\n",
    );
    expect(c.j(&["batch", "rg", "absent", "in"]), 1, b"");
    // No rg on this PATH. All three ordinary output destinations must work in Rust.
    for (destination, expected) in [
        (Stdio::piped(), &b"2:fn test\n4:fn other\n"[..]),
        (Stdio::null(), &b""[..]),
    ] {
        expect(
            run(c
                .command(&c.bin)
                .args(["rg", "-nF", "fn ", "in"])
                .env("PATH", c.dir.path())
                .stdout(destination)),
            0,
            expected,
        );
    }
    let captured = c.dir.path().join("matches");
    expect(
        run(c
            .command(&c.bin)
            .args(["rg", "-nF", "fn ", "in"])
            .env("PATH", c.dir.path())
            .stdout(File::create(&captured).unwrap())),
        0,
        b"",
    );
    assert_eq!(fs::read(&captured).unwrap(), b"2:fn test\n4:fn other\n");
    if installed {
        let closed = |cmd: &mut Command| {
            let (read, write) = std::io::pipe().unwrap();
            drop(read);
            run(cmd
                .env("PATH", &path)
                .args(["-nF", "fn ", "in"])
                .stdout(write))
        };
        same(
            &["rg", "closed pipe"],
            closed(c.command(&c.bin).arg("rg")),
            closed(&mut c.command("rg")),
        );
    }
    for bytes in [
        b"".as_slice(),
        b"a\r\nx\na\na.",
        b"\xffa\n",
        b"a\nz\0a",
        b"\xef\xbb\xbfa",
        b"\xff\xfea\0",
        "🙂a\n".as_bytes(),
    ] {
        c.put(bytes);
        if installed {
            for args in [
                &["-n", "a", "in"][..],
                &["-F", "a.", "in"],
                &["-Fn", "a", "in"],
                &["--no-config", "-n", "-F", "a", "in"],
                &["-n", "a.*", "in"],
            ] {
                let got = run(c.command(&c.bin).env("PATH", &path).arg("rg").args(args));
                let want = run(c.command("rg").env("PATH", &path).args(args));
                let mut redirected = run(c
                    .command(&c.bin)
                    .env("PATH", &path)
                    .arg("rg")
                    .args(args)
                    .stdout(File::create(&captured).unwrap()));
                redirected.stdout = fs::read(&captured).unwrap();
                same(args, redirected, want.clone());
                same(args, got, want);
            }
        }
    }
    for bytes in [b"a\nlater\0".as_slice(), b"\xfe\xffab", b"\xff\xfeab"] {
        c.put(bytes);
        expect(without_rg(&c, &["batch", "rg", "-nF", "a", "in"]), 2, b"");
    }
    c.put(b"\xef\xbb\xbfa");
    expect(c.j(&["batch", "rg", "-nF", "a", "in"]), 0, b"1:a\n");
    c.put(b"a\n");
    fs::remove_file(&captured).unwrap();
    expect(c.j(&["batch", "rg", "--files"]), 0, b"in\n");
    expect(c.j(&["batch", "rg", "-F", "a", "."]), 0, b"./in:a\n");
    expect(c.j(&["batch", "rg", "a", "in", "."]), 0, b"in:a\n./in:a\n");
    expect(c.j(&["batch", "rg", "-no", "a", "in"]), 0, b"1:a\n");
    for args in [
        &["--pre", "cat", "a", "in"][..],
        &["--pre=cat", "a", "."],
        &["-z", "a", "."],
    ] {
        expect(without_rg(&c, &[&["batch", "rg"], args].concat()), 2, b"");
    }
    expect(c.j(&["batch", "rg", "-n", "a.*", "in"]), 0, b"1:a\n");
    expect(c.j(&["batch", "rg", "a", "in", "in"]), 0, b"in:a\nin:a\n");
    expect(
        run(c
            .command(&c.bin)
            .env("RIPGREP_CONFIG_PATH", "custom")
            .args(["batch", "rg", "a", "in"])),
        2,
        b"",
    );
}

/// The kernel's path of the present folder counts only while it leads back there. It also has one
/// for a folder that is gone.
#[test]
fn pwd_names_the_folder_that_getcwd_finds() {
    for setup in [
        "mkdir real; ln -s real link; cd link",
        "mkdir Case; cd cASE",
        "mkdir 'caf\u{e9}'; cd 'cafe\u{301}'",
        "mkdir -p a/b; cd a/b; mv ../../a ../../c",
        "mkdir -p a/b; cd a/b; chmod 100 . ..",
        "mkdir a; cd a; rmdir ../a",
        "mkdir a; cd a; rmdir ../a; mkdir ../a",
    ] {
        let c = Case::new();
        let code = format!(
            "{setup}; \"$0\" pwd -P; echo $?; echo =; /bin/pwd -P; echo $?
            chmod 700 . .. 2>/dev/null"
        );
        let output = run(c.command("/bin/sh").args(["-c", &code]).arg(&c.bin));
        let text = String::from_utf8(output.stdout).unwrap();
        let (ours, original) = text.split_once("=\n").unwrap();
        assert_eq!(ours, original, "{setup}");
    }
}

#[test]
fn traversal_paths() {
    let c = Case::new();
    c.put(b"abc\n");
    let root = c.dir.path();
    symlink(root, root.join("logical")).unwrap();
    let logical = root.join("logical");
    for flag in ["-P", "-L"] {
        same(
            &["pwd", flag],
            run(c.command(&c.bin).env("PWD", &logical).args(["pwd", flag])),
            run(c.command("/bin/pwd").env("PWD", &logical).arg(flag)),
        );
    }
    expect(
        run(c
            .command(&c.bin)
            .env("PWD", &logical)
            .args(["batch", "pwd", "-L"])),
        2,
        b"",
    );
    for name in ["file name", "é\n", "tab\tx"] {
        fs::write(root.join(name), b"data").unwrap();
    }
    for (dest, name) in [
        ("in", "link"),
        ("gone", "dangling"),
        ("file name", "spaced"),
    ] {
        symlink(dest, root.join(name)).unwrap();
    }
    for args in [
        &["pwd"][..],
        &["pwd", "-P"],
        &["pwd", "-L"],
        &["readlink", "-n", "link"],
        &["readlink", "dangling"],
        &["readlink", "spaced"],
        &["basename", "a/b.rs", ".rs"],
        &["basename", "-s", ".rs", "a.rs", "b.rs", "d/.rs"],
        &[
            "stat",
            "-f",
            "%N %z %m",
            "in",
            "file name",
            "tab\tx",
            "é\n",
            "link",
            "dangling",
        ],
        &["stat", "-f", "%i", "in", "link"],
        &["stat", "-f", "%m", "."],
        &["stat", "-f", "%N", "link"],
        &["stat", "-f", "%N %z", "in"],
        &["stat", "-f", "%z", "in"],
    ] {
        same(
            args,
            c.j(&[&["batch"], args].concat()),
            c.invoke(args, true, false),
        );
    }
    if std::path::Path::new("/bin/realpath").is_file() {
        for path in ["link", "in", "./file name", "../."] {
            let args = ["realpath", path];
            same(
                &args,
                c.j(&["batch", "realpath", path]),
                c.invoke(&args, true, false),
            );
        }
        c.compare(&["realpath", "dangling"]);
    }
    let paths = [
        "a/", "./b", "////", "//x", "x///y//", "///x///y", "..", ".", "a/./b", "é\n",
    ];
    for args in [&["dirname"][..], &["basename", "-a"]] {
        let all = [args, &paths].concat();
        same(
            &all,
            c.j(&[&["batch"], all.as_slice()].concat()),
            c.invoke(&all, true, false),
        );
    }
    // The tool itself names a missing file, and the other sizes stay.
    let args = ["stat", "-f", "%z", "in", "missing"];
    same(
        &args,
        c.j(&[&["batch"], &args[..]].concat()),
        c.invoke(&args, true, false),
    );
    for args in [
        &["readlink", "in"][..],
        &["stat", "-L", "link"],
        &["dirname", ""],
        &["basename", "-a", "x", ""],
    ] {
        expect(c.j(&[&["batch"], args].concat()), 2, b"");
        c.compare(args);
    }
}

#[test]
fn path_components_match_bsd() {
    let c = Case::new();
    let mut rng = seed::Seed::new(8107);
    let mut paths = Vec::new();
    for _ in 0..512 {
        let n = 1 + rng.below(96);
        let path = String::from_utf8(rng.sample(b".a.rs ./\t\n///", n)).unwrap();
        paths.push(path);
    }
    for form in [
        &["dirname"][..],
        &["basename", "-a"],
        &["basename", "-s", ".rs"],
    ] {
        let mut args = form.to_vec();
        args.extend(paths.iter().map(String::as_str));
        same(
            form,
            c.j(&[&["batch"][..], &args].concat()),
            c.invoke(&args, true, false),
        );
    }
}

#[test]
fn numbered_excerpts() {
    let c = Case::new();
    let mut page = vec![b'x'; (128 << 10) - 2];
    page.extend_from_slice(b"\n\\:\\:\nreset\n");
    for bytes in [
        b"".as_slice(),
        b"one\n\nlast",
        b"one\n\\:\nbody\n\\:\\:\nagain",
        b"line\nzero\0here\nlast",
        "é\n🙂\r\n二\n".as_bytes(),
        &page,
    ] {
        c.put(bytes);
        for (tool, flag) in [("nl", "-ba"), ("cat", "-n")] {
            let upstream = c.invoke(&[tool, flag, "in"], true, false);
            assert!(upstream.status.success());
            fs::write(c.dir.path().join("numbered"), upstream.stdout).unwrap();
            for script in ["1p", "2,2p", "2,4p", "9,12p"] {
                let args = ["pipe", tool, flag, "in", "::", "sed", "-n", script];
                same(
                    &args,
                    c.j(&args),
                    c.invoke(&["sed", "-n", script, "numbered"], true, false),
                );
            }
        }
    }
    c.put(b"one\n".repeat(1_000_002));
    for src in [&["nl", "-ba"][..], &["nl", "-b", "a"], &["cat", "-n"]] {
        let args = [
            &["pipe"][..],
            src,
            &["in", "::", "sed", "-n", "999999,1000001p"],
        ]
        .concat();
        expect(c.j(&args), 0, b"999999\tone\n1000000\tone\n1000001\tone\n");
    }
    for script in ["3,1p", "1,2p;d", "1,2w out", "0p", "01p"] {
        expect(
            c.j(&["pipe", "nl", "-ba", "in", "::", "sed", "-n", script]),
            2,
            b"",
        );
        assert!(!c.dir.path().join("out").exists());
    }
}

#[test]
fn examples() {
    let c = Case::new();
    for bytes in [
        b"".as_slice(),
        b"\n\n",
        b"a:a\na:a",
        b"a\x00b:c\x00d\na\n",
        "a:東京 😃\r\né\ne\u{0301}\nß".as_bytes(),
        &(0..=255).collect::<Vec<u8>>(),
        b"\xfe:\xff\r\na\na\n\na",
        b"\n  0001 a\t0023\n1e4\n",
        b"a:b",
        &[
            &vec![b'z'; 131071][..],
            b"aa:zz\na\n",
            &vec![b'a'; 270000],
            b"\n",
        ]
        .concat(),
    ] {
        c.check_bytes(bytes);
    }
}

#[test]
fn fuzz() {
    use std::sync::Mutex;
    let rounds: usize = env::var("FUZZ")
        .unwrap_or_else(|_| "30".into())
        .parse()
        .unwrap();
    let seed = env::var("SEED")
        .unwrap_or_else(|_| "4903".into())
        .parse::<i128>()
        .unwrap()
        .unsigned_abs()
        .try_into()
        .expect("SEED magnitude exceeds 64 bits");
    let alphabet = (0..=255).collect::<Vec<u8>>();
    let alphabets = [
        alphabet.as_slice(),
        b":\t\n\naa 0123\r",
        b"\n:a\x00\xff",
        b"ab\n",
    ];
    let mut rng = seed::Seed::new(seed);
    // Assign complete rounds in seed order. Each worker owns its directory.
    let cases = Mutex::new((0..rounds).map(|i| {
        let chars = alphabets[rng.below(4)];
        let n = rng.below(4095) + 1;
        let bytes = rng.sample(chars, n);
        let flag = format!("-{}", String::from_utf8(rng.sample(b"!?#012", 5)).unwrap());
        let tool = ["head", "wc", "cut", "tail", "grep", "uniq"][rng.below(6)];
        (i, bytes, flag, tool)
    }));
    thread::scope(|s| {
        for _ in 0..rounds.min(4) {
            s.spawn(|| {
                let c = Case::new();
                loop {
                    let Some((i, bytes, flag, tool)) = cases.lock().unwrap().next() else {
                        break;
                    };
                    let result = std::panic::catch_unwind(|| {
                        c.check_bytes(&bytes);
                        c.compare(&[tool, &flag, "in"]);
                    });
                    if let Err(err) = result {
                        eprintln!("failed SEED={seed} round {i}");
                        std::panic::resume_unwind(err);
                    }
                }
            });
        }
    });
}

#[test]
fn record_boundaries() {
    let c = Case::new();
    let counts = [
        &["grep", "-c", "^"][..],
        &["sed", "-n", "$="],
        &["awk", "END {print NR}"],
    ];
    for n in [8191, 8192, 8193, 131071, 131072, 131073] {
        c.put(
            [
                &vec![b'a'; n][..],
                b"bACa\n",
                &b"aBac\n".repeat(128),
                b"abaC",
            ]
            .concat(),
        );
        for cmd in [
            &["grep", "-ic", "AbAc"][..],
            &["grep", "-in", "abaC"],
            counts[0],
            counts[1],
            &["awk", "END { print NR }"],
            &["awk", "END{print NR}"],
            &["head"],
            &["tail", "-n", "128"],
            &["sed", "-n", "1,2p"],
        ] {
            c.on_file(cmd);
        }
    }
    c.put([&vec![b'\n'; 131072][..], b"x\0a"].concat());
    for cmd in counts {
        c.on_file(cmd);
        if matches!(cmd[0], "grep" | "sed") && cmd.get(1) != Some(&"s/hit/found/g") {
            c.fast_on_file(cmd);
        } else {
            delegates(&c, &[cmd, &["in"]].concat());
        }
    }
}

#[test]
fn tree() {
    let c = Case::new();
    let dir = c.dir.path();
    c.put(b"ok\n");
    fs::create_dir(dir.join("sub")).unwrap();
    for name in [".hidden", "a b", "a\nb", "é", "Z", "-flag", "sub/child"] {
        File::create(dir.join(name)).unwrap();
    }
    for (name, dest) in [
        ("link", "in"),
        ("gone", "absent"),
        ("loop", "loop"),
        ("dir", "sub"),
    ] {
        symlink(dest, dir.join(name)).unwrap();
        c.compare(&["cat", name]);
    }
    for d in [".", "sub", "dir", "gone", "sub/"] {
        for flag in ["-1", "-1A", "-A1"] {
            c.compare(&["ls", flag, d]);
        }
        c.compare(&["find", d, "-maxdepth", "1", "-type", "f"]);
        c.compare(&["find", d, "-maxdepth", "1", "-type", "f", "-print"]);
    }
    let path = OsStr::from_bytes(b"bad\xff");
    same(
        &["cat"],
        run(c.command(&c.bin).arg("cat").arg(path)),
        run(c.command("cat").arg(path)),
    );
    fs::set_permissions(&c.file, fs::Permissions::from_mode(0o000)).unwrap();
    for cmd in COMMANDS {
        c.on_file(cmd);
    }
}

#[test]
fn fallback() {
    let mut c = Case::new();
    c.put("a:\nÉ\n");
    for cmd in FALLBACK {
        c.on_file(cmd);
    }
    for cmd in COMMANDS {
        c.compare(&[*cmd, &["absent"]].concat());
    }
    c.locale = "en_US.UTF-8";
    for cmd in COMMANDS {
        c.on_file(cmd);
    }
    c.locale = "C";
    for stage in [
        &["cat", "missing", "::", "grep", "-aF", "a"][..],
        &["cat", "in", "::", "rm", "in"],
        &["grep", "-aF", "a", "in", "::", "wc", "-l", "::"],
    ] {
        let out = c.j(&[&["pipe"][..], stage].concat());
        assert!(
            !out.status.success()
                && !out.stderr.is_empty()
                && out.stdout.is_empty()
                && c.file.exists()
        );
    }
}

#[test]
fn separate_fixed_flags_in_batch() {
    let mut c = Case::new();
    c.put("one\r\none\ntwo");
    for locale in ["C", "C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        c.fast_on_file(&["grep", "-n", "-F", "one"]);
        c.fast_on_file(&["grep", "-F", "-n", "two"]);
    }
}

#[test]
fn batch_counts_and_substitution_validate_the_whole_file_and_locale() {
    let mut c = Case::new();
    let stages = [
        &["grep", "-c", "^"][..],
        &["grep", "-c", "."],
        &["awk", "END {print NR}"],
        &["sed", "s/hit/found/g"],
        &["sed", "-n", "/^hit/p"],
        &["sed", "-n", "/hit$/="],
        &["cut", "-di", "-f2"],
        &["awk", "/^hit/ {print NR}"],
    ];
    let mut data = vec![b'x'; (128 << 10) - 1];
    data.extend_from_slice("😀\r\n\nhit文hit\nhit".as_bytes());
    c.put(&data);
    for locale in ["C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        for stage in stages {
            c.fast_on_file(stage);
        }
    }
    for tail in [b"\xff".as_slice(), b"\xf0\x9f", b"\0"] {
        c.put([&data[..], tail].concat());
        for stage in stages {
            // `s` can write a file, so sed gets no script with it.
            if stage[1] == "s/hit/found/g" {
                expect(c.j(&[&["batch"], stage, &["in"]].concat()), 2, b"");
            } else if stage[0] == "grep" {
                c.fast_on_file(stage);
            } else {
                delegates(&c, &[stage, &["in"]].concat());
            }
        }
    }
    c.put("\n\n");
    expect_miss(
        c.j(&["batch", "grep", "-c", ".", "in", ":::", "cat", "in"]),
        "1 (grep)",
        b"0\n\n\n",
    );
    let mut cmd = c.command(&c.bin);
    cmd.args(["batch", "awk", "END {print NR}", "in"])
        .env_remove("LC_ALL")
        .env("LANG", "en_US.UTF-8");
    expect(run(&mut cmd), 0, b"2\n");
    for locale in ["en_US.ISO8859-1", "unknown.UTF-8"] {
        // awk of macOS answers.
        expect(run(cmd.env("LC_CTYPE", locale)), 0, b"2\n");
    }
    expect(run(cmd.env("LC_ALL", "en_US.UTF-8")), 0, b"2\n");
}

#[test]
fn large_files_match_native_across_parallel_regions() {
    let mut c = Case::new();
    let mut rng = seed::Seed::new(5150);
    let mut data = Vec::new();
    while data.len() < 3 << 20 {
        let n = 1 + rng.below(90);
        data.extend_from_slice(&rng.sample(b"hit: ab\tx::\n\r", n));
        data.extend_from_slice(["\n", " π 🙂\nhit \n", "\n\n"][rng.below(3)].as_bytes());
    }
    // One line covers a whole region and a newline sits exactly on a boundary.
    data.splice(700_000..700_000, vec![b'y'; 600_000]);
    data[(512 << 10) - 1] = b'\n';
    data.extend_from_slice(b"hit:last");
    c.put(&data);
    for locale in ["C", "en_US.UTF-8"] {
        c.locale = locale;
        thread::scope(|scope| {
            for args in [
                &["grep", "-nF", "hit"][..],
                &["grep", "-vn", "hit"],
                &["grep", "-c", "^hit"],
                &["grep", "-nE", "^hit|x$"],
                &["grep", "-cvE", "ab|x"],
                &["grep", "-c", "."],
                &["sed", "-n", "/^hit/="],
                &["sed", "s/hit/found/g"],
                &["sed", "-n", "$="],
                &["awk", "/hit/ {print NR}"],
                &["awk", "{print $2}"],
                &["cut", "-d:", "-f2"],
                &["cut", "-b", "2-5"],
                &["cat", "-n"],
                &["nl", "-ba"],
                &["rev"],
                &["wc"],
                &["wc", "-w"],
            ] {
                let c = &c;
                scope.spawn(move || c.on_file(args));
            }
            scope.spawn(|| c.check(&["tr", ":", ","], true));
        });
    }
    // A bad byte in the last region must reach the native tool untouched.
    data.extend_from_slice(b"\n\0\xff\n");
    c.put(&data);
    for args in [&["grep", "-nF", "hit"][..], &["sed", "s/hit/x/g"], &["rev"]] {
        c.on_file(args);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn utf8_locales_order_and_split_text_like_native() {
    let mut c = Case::new();
    let mut rng = seed::Seed::new(2612);
    let bits = [
        "a", "B", "b", "A", "é", "ü", "É", "_", "-", "1", "10", " ", "\t", ".", "ß", "e\u{301}",
        "日", "π", "🙂",
    ];
    // The last four have no weight on macOS, which makes its order depend on the native sort.
    let mut word = |n: usize, bits: &[&str]| -> String {
        (0..n).map(|_| bits[rng.below(bits.len())]).collect()
    };
    let weighted = &bits[..bits.len() - 4];
    let small: Vec<_> = (0..300).map(|i| word(i % 6, weighted)).collect();
    let odd: Vec<_> = (0..300).map(|i| word(i % 6, &bits)).collect();
    let mut large: Vec<_> = (0..90_000).map(|_| word(9, weighted)).collect();
    large.extend(vec!["Same é".to_string(); 200_000]);
    // Symbols alone have one order. With tabs, or as ties of each other, they do not.
    let symbols: Vec<_> = large.iter().map(|row| row.replace('\t', "π")).collect();
    // macOS sorts each of these before the next one and the last before the first.
    let circle = ["A ππ", "a \tπ", "aπ "].map(String::from);
    let circles = [
        [0, 1, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
        [1, 0, 2],
        [0, 2, 1],
    ]
    .map(|order| order.map(|i| circle[i].clone()));
    let mut mixed = symbols.clone();
    mixed.extend(circle.clone());
    let mut tied = symbols.clone();
    tied.extend(["1🙂".to_string(), "1π".to_string()]);
    // Different texts with one collation, and a space only wc knows.
    let ties = ["e\u{301}", "é", "e\u{301}", "a\u{a0}b"].map(String::from);
    // Printable ASCII, whose order JUtils knows itself: with empty lines, and over 2 MiB.
    let ascii = [
        "a", "B", "b", "A", "z", "Z", "_", "-", "1", "10", " ", ".", "/", "~", "\"", "$", "(",
    ];
    let mut plain: Vec<_> = (0..600).map(|i| word(i % 6, &ascii)).collect();
    let short = plain.clone();
    plain.extend((0..40_000).map(|i| {
        let start = ["component", "Component", ""][i % 3];
        format!("{start}{}", word([4, 90][i % 2], &ascii))
    }));
    assert!(plain.concat().len() > 2 << 20);
    for locale in ["en_US.UTF-8", "C.UTF-8", "C"] {
        c.locale = locale;
        for rows in [
            &small[..],
            &odd,
            &large,
            &symbols,
            &mixed,
            &tied,
            &ties,
            &short,
            &plain,
        ]
        .into_iter()
        .chain(circles.iter().map(|rows| &rows[..]))
        {
            c.put(rows.join("\n") + "\n");
            for args in [
                &["sort"][..],
                &["sort", "-u"],
                &["sort", "-r"],
                &["uniq"],
                &["uniq", "-c"],
                &["wc"],
                &["wc", "-w"],
                &["awk", "{print $2}"],
                &["cut", "-c1-3"],
                &["cut", "-c", "4-"],
            ] {
                c.on_file(args);
            }
            for args in [&["tr", "a-z", "A-Z"][..], &["tr", ":", ","]] {
                c.check(args, true);
            }
        }
        let left = c.invoke(&["sort", "in"], true, false).stdout;
        fs::write(c.dir.path().join("left"), left).unwrap();
        c.put("A\na\nb\né\nz\n");
        for flags in [&[][..], &["-23"], &["-12"], &["-3"]] {
            c.compare(&[&["comm"][..], flags, &["left", "in"]].concat());
        }
        let names = c.dir.path().join("names");
        let _ = fs::remove_dir_all(&names);
        fs::create_dir(&names).unwrap();
        for name in ["b", "A", "a", "É", "é1", "_x", "-y", "10", "9", ".dot"] {
            fs::write(names.join(name), "").unwrap();
        }
        for flags in [&[][..], &["-1"], &["-a"], &["-A"], &["-t"]] {
            c.compare(&[&["ls"][..], flags, &["names"]].concat());
        }
    }
}

#[test]
fn utf8_searches_match_native_without_normalization() {
    let mut c = Case::new();
    // Split a scalar at the block boundary, then leave the last line unterminated.
    let mut data = vec![b'x'; (128 << 10) - 1];
    data.extend_from_slice("😀\r\né\nw\u{308}\ne\u{301}\nü\nend".as_bytes());
    c.put(&data);
    for locale in ["C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        for cmd in [
            &["grep", "-nF", "é"][..],
            &["grep", "-n", "-F", "e\u{301}"],
            &["grep", "-F", "\u{301}"],
            &["grep", "-Fc", "😀"],
            &["grep", "-Fv", "ü"],
            &["grep", "-n", "^end$"],
            &["grep", "-F", "absent"],
        ] {
            c.on_file(cmd);
            c.fast_on_file(cmd);
        }
        let result = c.invoke(&["grep", "-aF", "é", "in"], true, false);
        same(
            &["pipe"],
            c.j(&["pipe", "cat", "in", "::", "grep", "-aF", "é"]),
            result,
        );
    }
}

#[test]
fn unsafe_locale_searches_delegate_before_output() {
    let mut c = Case::new();
    for locale in ["C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        for tail in [b"\xff".as_slice(), b"\xf0\x9f", b"\0"] {
            let mut data = b"one\n".repeat(40000);
            data.extend_from_slice(tail);
            c.put(data);
            c.on_file(&["grep", "-nF", "one"]);
            c.fast_on_file(&["grep", "-nF", "one"]);
        }
        c.put("K\nK\ns\nſ\n");
        for term in ["k", "s", "K", "ſ"] {
            c.on_file(&["grep", "-i", term]);
            c.fast_on_file(&["grep", "-i", term]);
        }
    }
    c.locale = "en_US.ISO8859-1";
    c.fast_on_file(&["grep", "-F", "K"]);
}

#[test]
fn automatic_fast_paths() {
    let mut c = Case::new();
    c.put("abc\nxyz\n");
    for locale in ["", "C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        for cmd in [
            &["grep", "-Fn", "abc"][..],
            &["grep", "-aF", "abc"],
            &["sed", "-n", "2p"],
            &["cut", "-b", "2"],
            &["nl", "-ba"],
        ] {
            c.fast_on_file(cmd);
        }
    }
    c.put("été\n");
    c.on_file(&["cut", "-c", "1"]);
    c.on_file(&["grep", "-i", "É"]);
    expect(
        c.j(&["batch", "cut", "-c", "1", "in"]),
        0,
        "\u{e9}\n".as_bytes(),
    );
    // Broken text is refused, not cut at a guess.
    c.put(b"\xe9t\xe9\n");
    delegates(&c, &["cut", "-c", "1", "in"]);
}

#[cfg(target_os = "macos")]
#[test]
fn descriptor_alias_at_parallel_threshold_respects_the_shared_offset() {
    use std::io::{Seek, SeekFrom};
    let c = Case::new();
    let mut line = [b'x'; 128];
    line[127] = b'\n';
    let mut data = line.repeat(1 << 15);
    data[..4].copy_from_slice(b"hit\n");
    c.put(data);
    symlink("/dev/fd/0", c.dir.path().join("alias")).unwrap();
    symlink("/dev/fd", c.dir.path().join("fds")).unwrap();
    let mut file = File::open(&c.file).unwrap();
    let mut check = |skip, flags, path, runs| {
        let mut series = |mut cmd: Command| {
            file.seek(SeekFrom::Start(skip)).unwrap();
            cmd.args([flags, "hit", path])
                .stdin(file.try_clone().unwrap());
            (0..runs)
                .map(|_| (run(&mut cmd), file.stream_position().unwrap()))
                .collect::<Vec<_>>()
        };
        let mut cmd = c.command(&c.bin);
        cmd.arg("grep");
        (series(cmd), series(c.command("/usr/bin/grep")))
    };
    let (numbered, want_numbered) = check(4, "-nF", "alias", 1);
    let (counts, want_counts) = check(0, "-cF", "fds/0", 2);
    assert_eq!((numbered, counts), (want_numbered, want_counts));
}

#[cfg(target_os = "macos")]
#[test]
fn batch_descriptor_forms_keep_stage_order_and_cursor() {
    use std::io::{Seek, SeekFrom};
    let c = Case::new();
    let data = b"hit:1\nhit:1\nsecond:2\nthird:3\n";
    c.put(data);
    let dir = c.dir.path();
    symlink("/dev/fd/0", dir.join("alias")).unwrap();
    fs::write(dir.join("begin"), b"begin-").unwrap();
    fs::write(dir.join("end"), b"-END\n").unwrap();
    let mut input = File::open(&c.file).unwrap();
    let mut failures = Vec::new();
    for stage in [
        &["grep", "-c", "^"][..],
        &["grep", "-c", "."],
        &["grep", "-n", "^hit"],
        &["grep", "-nE", "hit|third"],
        &["grep", "-F", "-e", "hit", "-e", "third"],
        &["sed", "-n", "1p;3p"],
        &["sed", "-n", "-e", "1p", "-e", "3p"],
        &["awk", "END {print NR}"],
        &["wc", "-l", "begin"],
        &["sed", "s/hit/found/g"],
    ] {
        let mut native = c.command(format!("/usr/bin/{}", stage[0]));
        native.args(&stage[1..]).arg("alias");
        let mut batch = c.command(&c.bin);
        batch
            .args(["batch", "cat", "begin", ":::"])
            .args(stage)
            .args(["alias", ":::", "cat", "end"]);
        for offset in [0, data.len() / 2, data.len()] {
            let mut read = |cmd: &mut Command| {
                input.seek(SeekFrom::Start(offset as u64)).unwrap();
                let result = run(cmd.stdin(input.try_clone().unwrap()));
                (result, input.stream_position().unwrap())
            };
            let (mut want, pos) = read(&mut native);
            want.stdout.splice(..0, b"begin-".iter().copied());
            want.stdout.extend_from_slice(b"-END\n");
            if !want.status.success() {
                let note = format!("jutils: batch stage 2 ({}) returned non-zero\n", stage[0]);
                want.stderr.extend_from_slice(note.as_bytes());
            }
            if read(&mut batch) != (want, pos) {
                failures.push((stage, offset));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn batch_descriptor_process_substitution_reads_pipe() {
    use std::io::Write;
    let c = Case::new();
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"a\nb\n").unwrap();
    drop(writer);
    let result = run(c
        .command(&c.bin)
        .args(["batch", "grep", "-c", "^", "/dev/fd/0"])
        .stdin(reader));
    expect(result, 0, b"2\n");
}

#[cfg(target_os = "macos")]
#[test]
fn descriptor_batch_reads_once_and_rejects_write_options() {
    let c = Case::new();
    c.put("first\nsecond\n");
    symlink("/dev/fd/0", c.dir.path().join("alias")).unwrap();
    let read = [
        "batch",
        "head",
        "-n",
        "1",
        "alias",
        ":::",
        "cat",
        "/dev/stdin",
    ];
    expect(c.invoke(&read, false, true), 0, b"first\nsecond\n");
    for stage in [
        &["sed", "-n", "w created", "alias"][..],
        &["sed", "-n", "-e", "1p", "-e", "w created", "alias"],
        &["sed", "s/first/hit/g;w created", "alias"],
        &["awk", "END {print NR > \"created\"}", "alias"],
        &["grep", "-F", "-e", "first", "-f", "in", "alias"],
        &["wc", "-l", "-c", "alias"],
        &["sort", "-o", "created", "alias"],
        &["uniq", "alias", "created"],
    ] {
        expect(c.invoke(&[&["batch"], stage].concat(), false, true), 2, b"");
        assert!(!c.dir.path().join("created").exists());
    }
}

#[test]
fn batch() {
    let c = Case::new();
    let payload = b"a:one\nb:two\na:last";
    c.put(payload);
    expect(
        c.j(&[
            "batch", "head", "-n", "1", "in", ":::", "tail", "-n", "1", "in", ":::", "pipe",
            "grep", "-aF", "a", "in", "::", "wc", "-l",
        ]),
        0,
        b"a:one\na:last       2\n",
    );
    expect_miss(
        c.j(&[
            "batch", "cat", "in", ":::", "grep", "-aF", "absent", "in", ":::", "cat", "in",
        ]),
        "2 (grep)",
        &payload.repeat(2),
    );
    // A missing file is reported by the tool itself.
    let r = c.j(&["batch", "cat", "absent", ":::", "cat", "in"]);
    let err = String::from_utf8_lossy(&r.stderr);
    assert_eq!((r.status.code(), &r.stdout[..]), (Some(1), &payload[..]));
    assert!(err.starts_with("cat: absent: No such file"), "{err}");
    assert!(
        err.ends_with("batch stage 1 (cat) returned non-zero\n"),
        "{err}"
    );
    c.fast_on_file(&["grep", "-c", "a.*"]);
    c.fast_on_file(&["awk", "-F", "[: ]", "{print $2}"]);
    let literal = "a file; echo literal";
    fs::write(c.dir.path().join(literal), payload).unwrap();
    expect(
        c.j(&["batch", "cat", literal, ":::", "wc", "-l", literal]),
        0,
        &[payload.as_slice(), b"       2 a file; echo literal\n"].concat(),
    );
    for stage in [
        &[][..],
        &[":::"],
        &["git", "add", "in"],
        &["sed", "-i", "", "s/a/z/", "in"],
        &["sed", "s/./z/g", "in"],
        &["sed", "s/a/&&/g", "in"],
        &["awk", "-f", "in", "in"],
        &["batch", "cat", "in"],
    ] {
        expect(
            c.j(&[&["batch", "cat", "in", ":::"][..], stage].concat()),
            2,
            payload,
        );
        assert_eq!(fs::read(&c.file).unwrap(), payload);
    }
}

#[test]
fn fast_forms_in_batch() {
    let c = Case::new();
    c.put(b"x\tone:a\nz\ttwo:b\n");
    let mut args = vec!["batch"];
    let mut expected = vec![];
    for &stage in FAST {
        if args.len() > 1 {
            args.push(":::");
        }
        args.extend_from_slice(stage);
        let part = c.invoke(stage, true, true);
        assert!(part.status.success() && part.stderr.is_empty());
        expected.extend(part.stdout);
    }
    expect(c.invoke(&args, false, true), 0, &expected)
}

#[test]
fn literal_records() {
    let c = Case::new();
    c.check_bytes(b"no field\nx:002:y\na::b\n:\naaaa:3.0\nlast:hi");
    c.put([&vec![b'x'; 131071][..], b"aaaaa\nx:y\nx:y\nab:ab"].concat());
    for cmd in [
        &["sed", "s/aa/y/g"][..],
        &["awk", "-F:", "{print $2}"],
        &["sort", "-u"],
    ] {
        c.on_file(cmd);
    }
    for sep in [":", ",", ";", "|", "/", "="] {
        c.put(format!("no field\nx{sep}002{sep}y\na{sep}{sep}b\n{sep}end"));
        c.compare(&["awk", &format!("-F{sep}"), "{print $1}", "in"]);
        c.compare(&["awk", "-F", sep, "{print $2}", "in"]);
    }
}
#[test]
fn translation_boundaries() {
    let c = Case::new();
    for n in [63, 64, 65, 131071, 131072, 131073] {
        let mut data = vec![b'a'; n];
        data[n - 1] = b'b';
        c.put(data);
        c.check(&["tr", "a", "b"], true);
        c.check(&["tr", "b", "a"], true);
    }
}
#[test]
fn native_pipe() {
    let mut c = Case::new();
    c.locale = "en_US.UTF-8";
    c.put("été\n");
    for path in ["missing", "in"] {
        for cmd in [
            &["cat", path, "::", "grep", "-aF", "é"][..],
            &["grep", "-aF", "é", path],
        ] {
            let script = cmd.join(" ").replace("::", "|") + " | wc -l";
            same(
                cmd,
                c.j(&[&["pipe"][..], cmd, &["::", "wc", "-l"]].concat()),
                run(c.command("/bin/sh").args(["-c", &script])),
            );
        }
    }
}
#[test]
fn large_concurrent() {
    let c = Case::new();
    c.put(b"aa:bb\n".repeat(1_500_000));
    c.compare(&["tail", "-n", "50000", "in"]);
    c.compare(&["grep", "-Fc", "a", "in"]);
    thread::scope(|s| {
        for _ in 0..30 {
            s.spawn(|| c.compare(&["wc", "-l", "in"]));
        }
    });
    c.put(vec![b'\n'; 10_000_000]);
    c.compare(&["wc", "-lc", "in"]);
    c.compare(&["wc", "-c", "in"]);
    c.put(b"changed");
    c.compare(&["wc", "-l", "in"]);
}
#[test]
fn slices() {
    let c = Case::new();
    for n in 0..=6 {
        c.put([&b"\n12\n"[..], &b"abcdef"[..n]].concat());
        for positions in ["1", "2-4", "3-", "1-3", "2-2"] {
            c.compare(&["cut", "-c", positions, "in"]);
        }
    }
    c.put(b"12\n".repeat(50));
    for opt in ["-n", "-c"] {
        c.compare(&["tail", opt, "010", "in"]);
    }
    for opt in ["-vc", "-vn", "-v"] {
        c.compare(&["grep", opt, "12", "in"]);
    }
}
#[test]
fn blocks() {
    let c = Case::new();
    let block = 128 * 1024;
    for suffix in [b"".as_slice(), b"\n"] {
        c.put(
            [
                b"x\n".repeat(block * 2).as_slice(),
                &b"y ".repeat(block),
                b"last",
                suffix,
            ]
            .concat(),
        );
        for n in [128, 129, 65535, 65536, 65537, 131072, 300000] {
            for tool in ["head", "tail"] {
                for opt in ["-n", "-c"] {
                    c.compare(&[tool, opt, &n.to_string(), "in"]);
                }
            }
            c.compare(&["sed", "-n", &format!("{n},{}p", n + 130), "in"]);
        }
        c.compare(&["cat", "-n", "in"]);
        c.compare(&["wc", "in"]);
        c.compare(&["wc", "-w", "in"]);
    }
    c.put([&vec![b' '; block - 1][..], b"aa\tb\x0bc\x0cd\r\ne"].concat());
    c.compare(&["wc", "in"]);
}
#[test]
fn sort_runs() {
    let c = Case::new();
    for first in [b"a\n".repeat(129), b"b\na\n".repeat(65)] {
        c.put(
            [
                first.as_slice(),
                &b"\n|\n\t\nx\nx\nxy\nx\n".repeat(1000),
                b"x",
            ]
            .concat(),
        );
        c.compare(&["sort", "in"]);
        c.compare(&["sort", "-r", "in"]);
    }
    let mut bytes = vec![b'\n'; 1_000_000];
    c.put(&bytes);
    expect(c.j(&["batch", "sort", "in"]), 0, &bytes);
    bytes.push(b'\n');
    c.put(bytes);
    delegates(&c, &["sort", "in"]);
}
#[test]
fn grouped_and_interleaved_rows() {
    let c = Case::new();
    let mut data = b"1\n01\n1.0\n\n1\n01\n\xfe\n".to_vec();
    for k in 1..=16 {
        for n in [(1 << k) - 1, 1 << k, (1 << k) + 1] {
            data.extend_from_slice(&b"same\n".repeat(n));
            data.extend_from_slice(b"sameX\n");
        }
    }
    data.extend_from_slice(&b"b\na\n".repeat(400_000));
    data.extend_from_slice(b"a");
    c.put(&data);
    for cmd in [["sort", "-u"], ["awk", "!seen[$0]++"], ["uniq", "-c"]] {
        let args = [cmd[0], cmd[1], "in"];
        same(
            &args,
            c.j(&["batch", cmd[0], cmd[1], "in"]),
            c.invoke(&args, true, false),
        );
    }
    // Nothing but one short block, repeated beyond the size for several threads.
    c.put(b"src/b\nsrc/a\n\nsrc/b\n".repeat(120_000));
    c.compare(&["sort", "-u", "in"]);
    data.push(0);
    c.put(&data);
    delegates(&c, &["sort", "-u", "in"]);
    delegates(&c, &["awk", "!seen[$0]++", "in"]);
    let many = (0..262_145)
        .map(|i| format!("name{i}\n"))
        .collect::<String>();
    c.put(many);
    delegates(&c, &["awk", "!seen[$0]++", "in"]);

    // The same key crosses several read windows. Only distinct bytes count
    // toward the key budget, even with a missing final newline.
    let key = "n".repeat((128 << 10) + 3);
    let mut large = format!("z\n{key}\na\n").repeat(257);
    large.pop();
    assert!(large.len() > 32 << 20);
    c.put(&large);
    for cmd in [["sort", "-u"], ["awk", "!seen[$0]++"]] {
        let args = [cmd[0], cmd[1], "in"];
        same(
            &args,
            c.j(&["batch", cmd[0], cmd[1], "in"]),
            c.invoke(&args, true, false),
        );
    }
    large.push('\0');
    c.put(large);
    delegates(&c, &["sort", "-u", "in"]);
    c.put(vec![b'x'; (16 << 20) + 1]);
    delegates(&c, &["awk", "!seen[$0]++", "in"]);
}

#[test]
fn repeated_lists_keep_changes_across_blocks() {
    let c = Case::new();
    let mut data = b"src/b.rs\nsrc/a.rs\n\nsrc/c.rs\n".repeat(48_000);
    for at in [131_071, 131_072, data.len() - 19] {
        data[at] = b'Z';
    }
    // Same 8-byte suffix, different paths and no fixed cycle.
    for i in 0..8192 {
        data.extend_from_slice(format!("crate-{}/src/lib.rs\n", i * i % 997).as_bytes());
        if i % 127 == 0 {
            data.extend_from_slice(b"tiny\n\n");
        }
    }
    data.extend_from_slice(b"src/end.rs");
    c.put(&data);
    for args in [&["sort", "-u"][..], &["awk", "!seen[$0]++"]] {
        c.fast_on_file(args);
    }
    // More than a million records force sort through the streaming table.
    // Empty lines already occur in the input, so the answer stays the same.
    let args = ["sort", "-u", "in"];
    let expected = c.invoke(&args, true, false);
    let mut large = vec![b'\n'; 1_000_001];
    large.extend_from_slice(&data);
    c.put(large);
    same(&args, c.j(&["batch", "sort", "-u", "in"]), expected);

    data.push(0);
    c.put(data);
    for tool in [["sort", "-u"], ["awk", "!seen[$0]++"]] {
        delegates(&c, &[tool[0], tool[1], "in"]);
    }
}

#[test]
fn record_lengths_match_awk() {
    const PROGRAMS: &[&str] = &[
        "length>0",
        "length($0) > 3 {print NR}",
        "length > 4 {print NR \":\" $0}",
        "length($0)>2{print $2}",
        "length>8 {n++} END {print n+0}",
        "{n+=length($0)} END {print n+0}",
        "{ n += length($0) } END { print n + 0 }",
        "{if(length>max)max=length} END {print max+0}",
        "{ if (length > max) max = length } END { print max + 0 }",
    ];
    let c = Case::new();
    let mut blocks = b"\nxxx\n0000\r\n\xff z\n".repeat(18_000);
    blocks.extend_from_slice(&vec![b'y'; (128 << 10) + 1]);
    blocks.extend_from_slice(b"\nlast row!");
    for data in [
        b"".as_slice(),
        b"\n\n\n",
        "é\n界\n🙂\nabc def\n0123".as_bytes(),
        &blocks,
    ] {
        c.put(data);
        for p in PROGRAMS {
            c.fast_on_file(&["awk", p]);
        }
    }
    for limit in [
        0, 1, 5, 15, 16, 31, 32, 127, 128, 255, 256, 131071, 131072, 131073,
    ] {
        c.fast_on_file(&["awk", &format!("length > {limit} {{print NR}}")]);
    }
    blocks.push(0);
    c.put(blocks);
    for p in PROGRAMS {
        delegates(&c, &["awk", p, "in"]);
        c.on_file(&["awk", p]);
    }
    c.put(b"aa:bbb\nc:d\n");
    c.fast_on_file(&["awk", "-F:", "length>4 {print $2}"]);
    for p in [
        "lengthy>1",
        "length>=2",
        "length>02",
        "length($1)>1",
        "length>1+2",
        "length>2 {print NR} END {print NR}",
        "length>2;",
    ] {
        delegates(&c, &["awk", p, "in"]);
        c.on_file(&["awk", p]);
    }
}

#[test]
fn default_field_totals_match_awk() {
    const SUM: &str = "{n+=NF} END {print n+0}";
    let c = Case::new();
    for bytes in [
        b"".as_slice(),
        b" \t\n\n\t\t ",
        b" \tx\ty  z  \t\n\xff\x0b\x0c\r\nA\rB\t \n C  D  ",
        "  世界\t🙂 \n\u{a0} \t".as_bytes(),
    ] {
        c.put(bytes);
        c.fast_on_file(&["awk", SUM]);
        c.fast_on_file(&["awk", "{ n += NF } END { print n + 0 }"]);
    }
    // A single field spans two reads. The following record has 131,073 fields.
    let mut data = vec![b'a'; (128 << 10) + 3];
    data.push(b'\n');
    data.extend_from_slice(&b"x ".repeat(131_073));
    data.extend_from_slice(b"\t\n");
    data.extend_from_slice(&b"a b c d e f g h i j\n".repeat(100_000));
    c.put(&data);
    c.fast_on_file(&["awk", SUM]);

    // The fast path must still be able to delegate before writing any result.
    data.extend_from_slice(b"x\0y z");
    c.put(data);
    delegates(&c, &["awk", SUM, "in"]);
    c.on_file(&["awk", SUM]);
    c.put(b"a:b c\n");
    for cmd in [
        &["awk", "-F:", SUM][..],
        &["awk", "{n+=NF} END {print n+1}"],
    ] {
        delegates(&c, &[cmd, &["in"]].concat());
        c.on_file(cmd);
    }
}

#[test]
fn matched_fields_and_locations() {
    let c = Case::new();
    c.put(b"tag:tag\n tag   tag x\ntagx:tag\nx:tag:extra\ntagt ag\ntag\n\ntag\r\ntag:tag");
    for cmd in [
        &["grep", "-xn", "^tag$"][..],
        &["grep", "-Fx", "tag:tag"],
        &["grep", "-Fcx", "tag"],
        &["sed", "-n", "/tag$/="],
        &["awk", "/^tag/ {print NR}"],
        &["awk", r#"/tag$/ {print NR ":" $0}"#],
        &["awk", r#"$1=="tag" {print NR}"#],
        &["awk", r#"$2 == "tag" {print $3}"#],
        &["awk", "-F:", r#"$1=="tag""#],
        &["awk", "-F", ":", r#"$2 == "tag" {print $1}"#],
        &["awk", "-F:", r#"$2=="tag" {n++} END {print n+0}"#],
        &["awk", "-F:", r#"$1=="missing" {n++} END {print n+0}"#],
    ] {
        c.fast_on_file(cmd);
    }
    for program in [
        r#"$01=="tag""#,
        r#"$2=="0""#,
        r#"$1 == "ta\147""#,
        r#"$1 == "tag" || 1"#,
        r#"$1=="tag" {print $99, NR}"#,
        r#"$2=="tag" {print NR; exit}"#,
    ] {
        delegates(&c, &["awk", program, "in"]);
        c.on_file(&["awk", program]);
    }
    let mut data = b"skip\n".repeat(26_214);
    data.extend_from_slice(b"tag:yes\n");
    data.extend_from_slice(&b"no match at all\n".repeat(2_100_000));
    data.extend_from_slice(b"done:tag");
    c.put(&data);
    let checks = [
        (
            &["grep", "-n", "tag"][..],
            &b"26215:tag:yes\n2126216:done:tag\n"[..],
        ),
        (&["grep", "-Fxn", "done:tag"], b"2126216:done:tag\n"),
        (&["awk", "-F:", r#"$2 == "tag" {print NR}"#], b"2126216\n"),
        (&["awk", "/tag/ {print NR}"], b"26215\n2126216\n"),
        (&["sed", "-n", "/^tag/="], b"26215\n"),
    ];
    for (cmd, expected) in checks {
        expect(c.j(&[&["batch"], cmd, &["in"]].concat()), 0, expected);
    }
    expect(c.j(&["batch", "grep", "-F", "absent", "in"]), 1, b"");
    data.push(0);
    c.put(&data);
    for (cmd, _) in checks {
        if cmd[0] == "grep" || cmd == ["sed", "-n", "$p"] {
            c.fast_on_file(cmd)
        } else {
            delegates(&c, &[cmd, &["in"]].concat());
        }
    }
}

#[test]
fn anchors_and_excerpts() {
    let c = Case::new();
    c.put(b"xfoo\nno\nfoofoo\nfoo x\nfoo xfoo\nfoo\r\nfoo\n\nfoo");
    for cmd in [
        &["grep", "-n", "^foo$"][..],
        &["grep", "-n", "foo$"],
        &["grep", "-n", "^foo"],
        &["sed", "-n", "/^foo$/p"],
        &["awk", "/foo$/ {print $1}"],
        &["awk", "NR == 3, NR == 3"],
        &["awk", "NR <= 8 {print}"],
        &["awk", "NR == 20"],
    ] {
        c.fast_on_file(cmd);
    }
    for program in [
        "NR==01",
        "NR==3,NR==2",
        "NR==1 {print $01}",
        "NR==1 {exit}",
        "NR<=1+1",
    ] {
        delegates(&c, &["awk", program, "in"]);
        c.on_file(&["awk", program]);
    }
    c.on_file(&["grep", "-F", "^foo$"]);
    let mut data = b"a:b\n".repeat(32_767);
    data.extend_from_slice(b"foo:middle:row\n");
    data.extend_from_slice(&b"more lines here\n".repeat(2_100_000));
    data.extend_from_slice(b"final");
    c.put(&data);
    let checks = [
        (
            &["awk", "-F:", "NR==32768 {print $2}"][..],
            &b"middle\n"[..],
        ),
        (
            &["awk", "NR==32767,NR==32769"],
            b"a:b\nfoo:middle:row\nmore lines here\n",
        ),
        (
            &["awk", "NR >= 2132769 && NR <= 2132770 {print $0}"],
            b"final\n",
        ),
        (&["sed", "-n", "/^foo/p"], b"foo:middle:row\n"),
        (&["sed", "-n", "$p"], b"final"),
        (&["awk", "END {print}"], b"final\n"),
    ];
    for (cmd, bytes) in checks {
        expect(c.j(&[&["batch"], cmd, &["in"]].concat()), 0, bytes);
    }
    data.push(0);
    c.put(data);
    for (cmd, _) in checks {
        if cmd[0] == "grep" || cmd == ["sed", "-n", "$p"] {
            c.fast_on_file(cmd)
        } else {
            delegates(&c, &[cmd, &["in"]].concat());
        }
    }
}

#[test]
fn sparse_awk_filters() {
    let c = Case::new();
    let mut bytes = vec![b'x'; (128 << 10) - 2];
    bytes.extend_from_slice(b"needle needle\r\n");
    bytes.extend_from_slice(&b"line without a match\n".repeat(1_700_000));
    bytes.extend_from_slice(b"needle:first:\n\nneedle last");
    c.put(&bytes);
    for program in [
        "/needle/",
        "/needle/{print}",
        "/needle/ {print $0}",
        "/needle/ {print $2}",
        "/needle/ {n++} END {print n+0}",
        "/absent/ {n++} END {print n+0}",
    ] {
        let args = ["awk", program, "in"];
        same(
            &args,
            c.j(&["batch", "awk", program, "in"]),
            c.invoke(&args, true, false),
        );
    }
    bytes.push(0);
    c.put(bytes);
    for program in [
        "/needle/",
        "/needle/ {print $2}",
        "/needle/ {n++} END {print n+0}",
    ] {
        delegates(&c, &["awk", program, "in"]);
    }
    c.put(b"needle\n");
    for program in [
        "//",
        "/n.*e/",
        "/needle/ {print $01}",
        "/needle/ {print $2} END {print NR}",
        "/needle/ {n++} END {print n}",
    ] {
        delegates(&c, &["awk", program, "in"]);
        c.on_file(&["awk", program]);
    }
    // The complete matching rows exceed 32 MiB. They stream after the check.
    c.put(b"needle x\n".repeat(3_800_000));
    c.fast_on_file(&["awk", "/needle/"]);
    expect(
        c.j(&["batch", "awk", "/needle/ {print $2}", "in"]),
        0,
        &b"x\n".repeat(3_800_000),
    );
    c.fast_on_file(&["grep", "-Fn", "needle"]);
}

#[test]
fn counts_stream_across_files_larger_than_the_text_limit() {
    let c = Case::new();
    let mut data = b"src/module.rs: fn find_needle() { return; }\n".repeat(800_000);
    assert!(data.len() > 32 << 20);
    data.extend_from_slice(b"\nneedle\nincomplete");
    c.put(&data);
    for cmd in [
        &["awk", "END {print NR}"][..],
        &["sed", "-n", "$="],
        &["grep", "-c", "^"],
        &["grep", "-c", "^needle"],
        &["grep", "-c", "^$"],
        &["grep", "-vc", "^$"],
        &["grep", "-c", "^."],
        &["grep", "-Fc", "needle"],
        &["grep", "-ic", "NEEDLE"],
        &["grep", "-vc", "needle"],
    ] {
        c.fast_on_file(cmd);
    }
    expect(
        run(c
            .command(&c.bin)
            .env("LC_ALL", "en_US.UTF-8")
            .args(["batch", "grep", "-c", ".", "in"])),
        0,
        b"800002\n",
    );
    // One NUL in the final block invalidates a count without leaking a prefix.
    data.push(0);
    c.put(data);
    for cmd in [
        &["awk", "END{print NR}"][..],
        &["sed", "-n", "$="],
        &["grep", "-c", "^$"],
        &["grep", "-Fc", "needle"],
    ] {
        if matches!(cmd[0], "grep" | "sed") && cmd.get(1) != Some(&"s/hit/found/g") {
            c.fast_on_file(cmd);
        } else {
            delegates(&c, &[cmd, &["in"]].concat());
        }
    }
}

#[test]
fn text_limit() {
    let c = Case::new();
    for size in [8 << 20, 32 << 20, (32 << 20) + 1] {
        let mut bytes = vec![b'x'; size];
        bytes[size - 2..].copy_from_slice(b"a\n");
        c.put(bytes);
        for args in [
            &["awk", "END {print NR}"][..],
            &["sed", "-n", "$="],
            &["grep", "-c", "^"],
            &["grep", "-c", "a$"],
            &["awk", "{n+=NF} END {print n+0}"],
            &["awk", "length>128 {print NR}"],
            &["grep", "-Fc", "a"],
        ] {
            let result = c.j(&[&["batch"][..], args, &["in"]].concat());
            if size <= 32 << 20 {
                expect(result, 0, b"1\n");
            } else {
                same(
                    args,
                    result,
                    c.invoke(&[args, &["in"]].concat(), true, false),
                );
            }
        }
        c.compare(&["grep", "-Fc", "a", "in"]);
    }
    c.put([&vec![b'x'; 9 << 20][..], b"\0a\n"].concat());
    c.compare(&["grep", "-F", "a", "in"]);
    c.put([b"a\n".repeat(65536).as_slice(), b"ax\0last\n"].concat());
    for flag in ["-c", "-Fc"] {
        c.compare(&["grep", flag, "a", "in"]);
        c.fast_on_file(&["grep", flag, "a"]);
    }
}
#[test]
fn sparse_grep_validates_last_block_before_printing() {
    let c = Case::new();
    let mut data = b"one\n".repeat(32767);
    data.extend_from_slice(b"abcdefgh\n");
    data.extend_from_slice(&b"two\n".repeat(131072));
    data.extend_from_slice(b"abcdefgh");
    for binary in [false, true] {
        if binary {
            data.push(0);
        }
        c.put(&data);
        for flag in ["-F", "-Fn", "-nF", "-x", "-i"] {
            if binary {
                c.fast_on_file(&["grep", flag, "abcdefgh"]);
                c.compare(&["grep", flag, "abcdefgh", "in"]);
            } else {
                c.fast_on_file(&["grep", flag, "abcdefgh"]);
            }
        }
    }
}

#[test]
fn folded_literals_and_prefixes() {
    let c = Case::new();
    c.put(
        [
            b"AaAaA\nAaB\nTT\n123_a-B\n\xc3\x89 aAb\nAA".as_slice(),
            &vec![b'a'; 65535],
        ]
        .concat(),
    );
    for flag in ["-i", "-ni", "-in", "-ic", "-ci"] {
        for needle in [
            "aab",
            "aa",
            "123_A-b",
            &"a".repeat(64),
            &"a".repeat(65),
            "a.*",
            "É",
            "",
        ] {
            c.compare(&["grep", flag, needle, "in"]);
        }
    }
    c.put([b"A\r\n\tb\0Z".repeat(32000).as_slice(), b"\r"].concat());
    for key in [r"\r", r"\n", r"\t", r"\000", "Z", "a-z", "[:digit:]"] {
        c.check(&["tr", "-d", key], true);
    }
    c.put([b"a\n".repeat(10001).as_slice(), &b"b\n".repeat(999), b"c"].concat());
    c.compare(&["uniq", "-c", "in"]);
    c.compare(&["cat", "-n", "in"]);
}
#[test]
fn recursive_pipe_sees_the_last_file_replaced_by_a_symlink() {
    use std::io::Read;
    let c = Case::new();
    let tree = c.dir.path().join("tree");
    fs::create_dir(&tree).unwrap();
    // The readers are at most 1,024 files ahead of the answer.
    for i in 0..1026 {
        fs::write(tree.join(format!("f{i:04}")), b"miss\n").unwrap();
    }
    let mut entries = fs::read_dir(&tree).unwrap();
    let first = entries.next().unwrap().unwrap().path();
    let last = entries.last().unwrap().unwrap().path();
    let mut hit = b"hit".to_vec();
    hit.resize(950003, b'x');
    hit.push(b'\n');
    fs::write(first, hit).unwrap();
    fs::write(c.dir.path().join("extra"), b"hit changed\n").unwrap();
    let args = ["-rnF", "hit", "tree"];
    for locale in [Some("en_US.UTF-8"), Some("C"), None] {
        let search = |cmd: &mut Command| {
            fs::remove_file(&last).unwrap();
            fs::write(&last, b"hit original\n").unwrap();
            cmd.env_remove("LC_ALL");
            if let Some(name) = locale {
                cmd.env("LC_ALL", name);
            }
            let mut child = cmd.args(args).spawn().unwrap();
            // The first hit fills the pipe while the last file is beyond the read window.
            let mut byte = [0];
            child
                .stdout
                .as_mut()
                .unwrap()
                .read_exact(&mut byte)
                .unwrap();
            fs::remove_file(&last).unwrap();
            symlink("../extra", &last).unwrap();
            let mut output = process::capture(child, 5).unwrap();
            output.stdout.insert(0, byte[0]);
            output
        };
        let native = search(&mut c.command("/usr/bin/grep"));
        assert!(native.status.success() && native.stderr.is_empty());
        assert!(native.stdout.ends_with(b":1:hit changed\n"));
        same(&args, search(c.command(&c.bin).arg("grep")), native);
    }
}

/// `| head -1` waited until the whole tree was listed.
#[cfg(target_os = "macos")]
#[test]
fn a_closed_pipe_ends_a_search_before_it_comes_to_the_last_folders() {
    let c = Case::new();
    let tree = c.dir.path().join("tree");
    fs::create_dir(&tree).unwrap();
    for i in 0..1500 {
        fs::create_dir(tree.join(i.to_string())).unwrap();
    }
    let mut folders = fs::read_dir(&tree).unwrap();
    let first = folders.next().unwrap().unwrap().path();
    // macOS grep keeps less than 16 KiB for itself, so a search with fewer lines goes on.
    fs::write(first.join("a"), "hit\n".repeat(2000)).unwrap();
    // Nobody writes to this pipe, so a search that opens it never ends.
    let pipe = folders.last().unwrap().unwrap().path().join("pipe");
    assert!(Command::new("mkfifo").arg(pipe).status().unwrap().success());
    let args = ["grep", "-r", "hit", "tree"];
    // Closed before the start, or all could be written before that.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let child = c.command(&c.bin).args(args).stdout(writer).spawn().unwrap();
    let output = process::capture(child, 5).unwrap();
    assert_eq!(output.status.signal(), Some(libc::SIGPIPE));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    // An agent gets the output in a file. One beside the tree cannot be part of the search.
    let place = c.dir.path().join("out");
    let mut cmd = c.command(&c.bin);
    let mut child = cmd
        .args(args)
        .stdout(File::create(&place).unwrap())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while fs::read(&place).unwrap().is_empty() && start.elapsed().as_secs() < 10 {
        thread::yield_now();
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let all = format!("tree/{}/a:hit\n", first.file_name().unwrap().display()).repeat(2000);
    let part = fs::read_to_string(&place).unwrap();
    assert!(
        all.starts_with(&part) && part.len().is_multiple_of(4096),
        "{}",
        part.len()
    );
}

/// `head` had left after its lines, and the next ones ended the search with 141. macOS grep keeps
/// up to 16 KiB until its end, so with `set -e` and `pipefail` a script stopped only with JUtils.
#[cfg(target_os = "macos")]
#[test]
fn a_recursive_search_in_front_of_head_has_the_code_of_macos_grep() {
    let c = Case::new();
    let root = c.dir.path();
    // About 6 KiB of lines.
    for i in 0..80 {
        let folder = root.join(format!("t/{}", i % 7));
        fs::create_dir_all(&folder).unwrap();
        let text = "some words before needle\n".repeat(2) + "none\n";
        fs::write(folder.join(i.to_string()), text).unwrap();
    }
    let short = r#"
        for words in '-hC1 needle t' 'needle t' 'needle t none' 'needle none t' 'needle t none t'; do
            for i in 1 2 3 4 5 6 7 8 9 10; do
                "$@" -rn $words 2>error | head -5 >/dev/null
                echo "$words: ${PIPESTATUS[0]} $(<error)"
            done
        done"#;
    // More than 16 KiB, and `head` has certainly left before the end. A search that knows it
    // before does not come to the pipe.
    let long = r#"
        rm -rf z; mkdir z; mkfifo z/pipe
        "$@" -rn needle t t t t z | { head -5; exec <&-; echo needle >z/pipe & echo $! >writer; }
        echo "${PIPESTATUS[0]}"; kill $(<writer) 2>/dev/null; true"#;
    // The message stands behind the first block.
    let order = r#""$@" -rn needle t t t t none t 2>&1 | cat"#;
    // Lines of exactly one block are still there when the message comes.
    fs::write(root.join("block"), format!("{:63}\n", "needle").repeat(256)).unwrap();
    let full = r#""$@" -rh needle block none 2>&1 | cat"#;
    // `head` leaves after the first block, before the search comes to the missing paths.
    fs::write(root.join("more"), format!("{:63}\n", "needle").repeat(300)).unwrap();
    let gone = r#"
        rm -rf z; mkdir z; mkfifo z/pipe
        "$@" -rn needle more z none t other --exclude=other 2>error | { head -5; exec <&-; echo needle >z/pipe; }
        echo "${PIPESTATUS[0]} $(<error)""#;
    let none = ": 2 grep: none: No such file or directory\n";
    let ends = [
        (short, none),
        (long, "\n141\n"),
        (order, "needle\n"),
        (full, " \n"),
        (gone, "\n141 grep: none: No such file or directory\n"),
    ];
    for (script, end) in ends {
        let ask = |grep: &[&OsStr]| {
            let mut cmd = c.command("/bin/bash");
            let child = cmd.args(["-c", script, "bash"]).args(grep).spawn().unwrap();
            process::capture(child, 20).unwrap()
        };
        let native = ask(&["/usr/bin/grep".as_ref()]);
        assert!(native.stdout.ends_with(end.as_bytes()), "{native:?}");
        same(
            &["grep -r | head"],
            ask(&[c.bin.as_ref(), "grep".as_ref()]),
            native,
        );
    }
}

/// One link, missing name, socket or closed folder sent the search of all others to macOS grep.
/// Later a program was started for each of them, 300 closed folders cost 50 times as much.
#[cfg(target_os = "macos")]
#[test]
fn a_search_of_folders_starts_no_program_for_paths_that_cannot_be_read() {
    let mut c = Case::new();
    let root = c.dir.path().to_owned();
    for folder in ["t/a/b", "t/closed", "t/z", "t/names/in", "t/blind/in", "u"] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("x.ts"), "needle\nother\nneedle\n").unwrap();
    }
    for file in ["f.ts", "t/z/closed.ts", "t/z/y"] {
        fs::write(root.join(file), "needle").unwrap();
    }
    fs::write(root.join("t/names/x.ts"), "needle").unwrap();
    let links = [
        ("t/a", "folder"),
        ("f.ts", "file"),
        ("none", "broken"),
        ("a", "t/in"),
    ];
    for (to, link) in links.into_iter().chain([("x.ts", "t/names/link")]) {
        symlink(to, root.join(link)).unwrap();
    }
    // Longer than a path can be.
    let deep = "mkdir t/deep; cd t/deep
        for i in 1 2 3 4 5 6; do mkdir $0; cd $0; echo needle > x.ts; done";
    let name = "d".repeat(200);
    let mut sh = c.command("/bin/sh");
    assert!(sh.args(["-c", deep, &name]).status().unwrap().success());
    // The path of the tree can be too long for a socket.
    let _socket = std::os::unix::net::UnixListener::bind(root.join("s")).unwrap();
    fs::rename(root.join("s"), root.join("t/a/socket.ts")).unwrap();
    let closed = [
        ("t/closed", 0),
        ("t/z/closed.ts", 0),
        ("t/names", 0o444),
        ("t/blind", 0o111),
    ];
    let closed = closed.map(|(path, mode)| (root.join(path), mode));
    for (path, mode) in &closed {
        fs::set_permissions(path, fs::Permissions::from_mode(*mode)).unwrap();
    }
    fs::write(root.join("t/names\nin"), "needle\0").unwrap();
    let private = root.join("u/.env");
    let own = [
        "-rn needle t u",
        "-rn needle none u f.ts",
        "-rn needle u none folder file broken t none",
        "-rn needle folder/ file u",
        "-rl needle u t broken",
        "-rh needle u t none",
        "-rsn needle none t u",
        "-rn zzz t u",
        "-rnE zzz|yyy none u",
        "-rn needle none u --include=*.ts",
        "-rn needle none u t --exclude=none --exclude=socket* --exclude-dir=closed",
        "-rn needle folder u --exclude-dir=folder",
        "-rnE nee+dle|zzz u none -i",
        "-rl needle t --include=x",
        "-rn needle t --exclude=x* --exclude-dir=in",
        "-rn needle ./ --exclude-dir=t",
        "-rn needle t/ u --exclude-dir=t --exclude-dir=*z",
        "-rl needle t/a/ u/ --exclude-dir=a --exclude-dir=u/",
        "-rl needle t/a// ./u/ --exclude-dir=",
        "-rn needle none/ u --exclude=none",
        "-rn needle u none/ --include=none --include=x*",
        "-rnA1 needle none u t",
        "-rnB1 needle t u none",
        "-rno needle none u t",
        "-rhoE ne+|le t/z u",
    ];
    // macOS grep does these in place of the process, so nothing runs on after its end.
    let other = [
        "-rw needle u",
        "-ranob needle u folder",
        "-rnm0 needle t/a u",
        "-rnm1 needle t/a u",
        "-rn needle f.ts/ u",
    ];
    for line in own.into_iter().chain(other) {
        let args: Vec<_> = ["grep"].into_iter().chain(line.split(' ')).collect();
        for locale in ["C", "en_US.UTF-8"] {
            c.locale = locale;
            let want = c.invoke(&args, true, false);
            // Here such a name stays out, in macOS grep it does not.
            if own.contains(&line) {
                fs::write(&private, "needle\nzzz\n").unwrap();
            }
            let mut cmd = c.command(&c.bin);
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: setrlimit may be called between fork and exec.
            unsafe {
                cmd.pre_exec(move || match libc::setrlimit(libc::RLIMIT_NPROC, &none) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                })
            };
            let got = process::capture(cmd.args(&args).spawn().unwrap(), 10).unwrap();
            let _ = fs::remove_file(&private);
            same(&args, got, want);
        }
    }
    // This file is too large to be searched here. macOS grep can take long for one, so it has to
    // end with this process, and its lines must not fill the memory here.
    fs::write(
        root.join("large"),
        format!("needle {}\n", "x".repeat(1 << 20)).repeat(64),
    )
    .unwrap();
    for option in ["-rn", "-rnC1"] {
        let args = ["grep", option, "needle", "large", "u"];
        let mut child = c.command(&c.bin).args(args).spawn().unwrap();
        // The rest does not fit into the pipe.
        let output = child.stdout.as_mut().unwrap();
        std::io::Read::read_exact(output, &mut [0]).unwrap();
        let mut ps = Command::new("ps");
        let name = ps
            .args(["-o", "comm=", "-p", &child.id().to_string()])
            .output()
            .unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&name.stdout).trim(),
            "grep",
            "{option}"
        );
    }
    for (before, line) in [
        // macOS grep keeps its lines for a while, so its messages come first.
        ("", "-rn needle u none f.ts none 2>&1"),
        ("", "-rn needle u no/ne --include=n* f.ts 2>&1"),
        ("ulimit -u 0;", "-rn needle f.ts/ 2>&1"),
        // Four threads cannot do with so few descriptors.
        ("ulimit -n 4;", "-rnC1 needle u t"),
        ("ulimit -n 5;", "-rnC1 needle u t"),
        ("ulimit -n 7;", "-rnC1 needle u t"),
    ] {
        let [want, got] =
            ["/usr/bin/grep", &format!("'{}' grep", c.bin.display())].map(|program| {
                let code = format!("{before} exec {program} {line}");
                run(c.command("/bin/sh").args(["-c", &code]))
            });
        same(&[before, line], got, want);
    }
    for (path, _) in &closed {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// A search opened a pipe twice and lost its text. And when it was killed, macOS grep waited for
/// more and kept the output open for ever.
#[cfg(target_os = "macos")]
#[test]
fn a_search_reads_a_pipe_once_and_leaves_nobody_waiting_for_it() {
    use std::os::unix::fs::OpenOptionsExt;
    let c = Case::new();
    let root = c.dir.path().to_owned();
    for folder in ["a", "b", "p"] {
        fs::create_dir(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("x"), "needle\nother\n").unwrap();
    }
    fs::remove_file(root.join("p/x")).unwrap();
    let pipe = root.join("p/pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    for line in [
        "-rn needle a p b",
        "-rn needle p a",
        "-rl needle a p b",
        "-rhi NEEDLE a p none b",
        "-rn needle a p/pipe b",
        "-rn needle p/pipe a",
        "-rn zzz a p b",
        "-rn needle a p b --exclude=pipe",
    ] {
        let args: Vec<_> = ["grep"].into_iter().chain(line.split(' ')).collect();
        let [want, got] = [true, false].map(|native| {
            let (start, started) = std::sync::mpsc::channel();
            let to = pipe.clone();
            let writer = thread::spawn(move || {
                start.send(()).unwrap();
                fs::write(to, "needle 1\nother\nneedle 2\n")
            });
            started.recv().unwrap();
            let got = c.invoke(&args, native, false);
            // A program that another test starts can hold a copy of such a reader for a moment. Then
            // the next writer has ended already, and to wait for one here would never end.
            while line.contains("exclude") && !writer.is_finished() {
                let mut from = File::options();
                let from = from.read(true).custom_flags(libc::O_NONBLOCK);
                drop(from.open(&pipe).unwrap());
                thread::yield_now();
            }
            writer
                .join()
                .unwrap()
                .unwrap_or_else(|e| assert!(line.contains("exclude"), "{line} {e}"));
            got
        });
        same(&args, got, want);
    }
    for line in ["-rn needle a p", "-rn needle p"] {
        let args = ["grep"].into_iter().chain(line.split(' '));
        let mut child = c.command(&c.bin).args(args).spawn().unwrap();
        let start = std::time::Instant::now();
        let writer = loop {
            let mut to = File::options();
            match to.write(true).custom_flags(libc::O_NONBLOCK).open(&pipe) {
                Ok(writer) => break writer,
                Err(e) if e.raw_os_error() == Some(libc::ENXIO) => {
                    assert!(
                        start.elapsed().as_secs() < 10,
                        "{line}: nobody reads the pipe"
                    );
                    thread::yield_now();
                }
                Err(e) => panic!("{line}: {e}"),
            }
        };
        child.kill().unwrap();
        // The output ends although the pipe is still open.
        let output = process::capture(child, 5).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert_eq!(output.status.signal(), Some(libc::SIGKILL));
        drop(writer);
    }
}

#[test]
fn broken_pipe() {
    let c = Case::new();
    c.put(b"ab\n".repeat(100_000));
    for args in BROKEN_PIPE {
        let mut child = c.command(&c.bin).args(*args).spawn().unwrap();
        drop(child.stdout.take());
        let output = process::capture(child, 5).unwrap();
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGPIPE),
            "{args:?} {:?} {:?}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
#[test]
fn gnu_dispatch() {
    let c = Case::new();
    c.put(b"c\nb\na\n");
    let args = ["--gnu", "sort", "in"];
    assert_eq!(c.j(&args).status.code(), Some(127));
    symlink("/usr/bin/sort", c.dir.path().join("gsort")).unwrap();
    expect(
        run(c.command(&c.bin).args(args).env("PATH", c.dir.path())),
        0,
        b"a\nb\nc\n",
    );
}
#[test]
fn boundaries() {
    let c = Case::new();
    c.put([b"z\n".repeat(65535).as_slice(), b"ababa\n\naaaa\r\nab"].concat());
    for flag in ["-aF", "-aFn", "-aFc", "-Fn"] {
        for needle in ["ab", "aba", "a\r", "aa", "a.b", "é"] {
            c.compare(&["grep", flag, needle, "in"]);
        }
    }
    c.compare(&["sed", "-n", "2,2p", "in"]);
    c.compare(&["head", "-n", "65536", "in"]);
    c.compare(&["cut", "-d", "a", "-f", "2048", "in"]);
}
#[test]
fn git() {
    let c = Case::new();
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@example.invalid"],
        &["config", "user.name", "test"],
    ] {
        assert!(run(c.command("git").args(args)).status.success());
    }
    c.put(b"first\n");
    assert!(c.j(&["git", "add", "in"]).status.success());
    assert!(c.j(&["git", "commit", "-qm", "test"]).status.success());
    for content in ["second\n", "third\n"] {
        c.put(content);
        for tool in ["git", "apple-git"] {
            for args in [
                &["status", "--porcelain"][..],
                &["diff"],
                &["log", "-1"],
                &["show", "HEAD:in"],
                &["grep", "third"],
                &["cat-file", "-p", "HEAD"],
                &["show", "badrev"],
                &["-C", ".", "rev-parse", "--show-toplevel"],
                &["--no-pager", "-C", ".", "ls-files", "-s"],
                &["-C", ".", "ls-tree", "--name-only", "HEAD"],
                &["-C", ".", "blame", "HEAD", "--", "in"],
            ] {
                c.compare(&[&[tool][..], args].concat());
            }
        }
    }
}

#[test]
fn anchored_literal_followed_by_space() {
    let mut c = Case::new();
    let pattern = "^ab[[:space:]]+";
    c.put(b"ab\nab a\nxab b\nab\t\nab\r\nab\x0b\nab\x0c\nab");
    expect(
        c.j(&["batch", "rg", "-n", pattern, "in"]),
        0,
        b"2:ab a\n4:ab\t\n5:ab\r\n6:ab\x0b\n7:ab\x0c\n",
    );
    for locale in ["C", "en_US.UTF-8"] {
        c.locale = locale;
        c.fast_on_file(&["grep", "-nE", pattern]);
    }
    c.put("ab \nab\u{2002}x\n");
    c.on_file(&["grep", "-nE", pattern]);
}

#[test]
fn grep_alternatives_in_batch() {
    let mut c = Case::new();
    c.put("Error first\r\nabc\nok\nabcde\né😀\nthird");
    for flags in [
        &["-nE", "^Error|abc$|third$"][..],
        &["-hviE", "error|third"],
        &["-cE", "^abc$|ab|abc"],
        &["-F", "-e", "abc", "-e", "Error"],
        &["-nF", "-e", "a.b", "-e", "third"],
    ] {
        c.fast_on_file(&[&["grep"][..], flags].concat());
    }
    for locale in ["C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        c.fast_on_file(&["grep", "-nE", "^é|😀$"]);
        c.on_file(&["grep", "-viE", "error|third"]);
    }
    for pattern in ["a.*b|c", "a||b", "[a-z]", "(a|b)", "a{1,2}"] {
        c.on_file(&["grep", "-E", pattern]);
    }
    for data in [b"abc\0".as_slice(), b"abc\n\xff", b""] {
        c.put(data);
        c.on_file(&["grep", "-nE", "^abc|third"]);
    }
}

#[test]
fn sha256_streams_multiple_files_and_escapes_names() {
    let c = Case::new();
    c.put(vec![0xff; 131073]);
    let odd = "empty\\line\n";
    fs::write(c.dir.path().join(odd), []).unwrap();
    let args = ["shasum", "-a", "256", "in", odd];
    same(
        &args,
        c.j(&[&["batch"][..], &args].concat()),
        c.invoke(&args, true, false),
    );
    c.compare(&["shasum", "-a", "256", "in", "missing"]);
}

#[test]
fn sed_does_not_skip_the_unterminated_last_line_after_a_large_gap() {
    let c = Case::new();
    let mut data = b"abcd\n".repeat(900_000);
    data.extend_from_slice(b"last");
    c.put(data);
    c.fast_on_file(&[
        "sed",
        "-n",
        "-e",
        "900001p",
        "-e",
        "2p",
        "-e",
        "131070,131073p",
        "-e",
        "2,3p",
    ]);
}

#[test]
fn sed_sparse_ranges_keep_absolute_and_relative_addresses() {
    let mut c = Case::new();
    let mut data = "ok\n".repeat(65536);
    data.push_str("error\na\nb\nerror\nend\n");
    data.push_str(&"ok\n".repeat(65536));
    data.push_str("error\nlast");
    c.put(data);
    for locale in ["C", "en_US.UTF-8"] {
        c.locale = locale;
        for script in [
            "/^error/,+2p",
            "/^error/,65538p",
            "/^error/,/end/p",
            "/^error/p;2p",
            "65535,65540p;65536,65539p;131078p",
            "$p",
        ] {
            c.on_file(&["sed", "-n", script]);
        }
    }
}

#[test]
fn sed_overlapping_ranges_emit_in_input_order() {
    let mut c = Case::new();
    for locale in ["C", "C.UTF-8", "en_US.UTF-8"] {
        c.locale = locale;
        c.put("one\r\nzwei ä\n😀\nlast");
        c.fast_on_file(&["sed", "-n", "4p;1,3p;2,4p;2p"]);
        c.fast_on_file(&["sed", "-n", "-e", "3,4p", "-e", "1,3p;1p"]);
    }
    c.put([vec![b'a'; 131072], b"\nx".to_vec()].concat());
    c.fast_on_file(&["sed", "-n", "1,2p;2p"]);
    c.on_file(&["sed", "-n", "1p;BAD"]);
}

#[test]
fn replace_is_exact_atomic_and_cli_only() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let c = Case::new();
    let root = c.dir.path();
    c.put("start\r\nx\r\nx\r\nend");
    fs::set_permissions(&c.file, fs::Permissions::from_mode(0o751)).unwrap();
    for (name, text) in [
        ("old", "start"),
        ("new", "first"),
        ("many", "x"),
        ("none", "absent"),
    ] {
        fs::write(root.join(name), text).unwrap();
    }
    for (name, expected) in [("many", "2 matches on lines 2, 3"), ("none", "0 matches")] {
        let result = c.j(&[
            "replace", "in", "--files", "old", "new", "--files", name, "new",
        ]);
        assert_eq!(result.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
        assert_eq!(fs::read(&c.file).unwrap(), b"start\r\nx\r\nx\r\nend");
    }
    symlink("in", root.join("link")).unwrap();
    fs::write(root.join("binary"), b"start\0").unwrap();
    for path in ["link", "binary", "."] {
        assert!(
            !c.j(&["replace", path, "--files", "old", "new"])
                .status
                .success()
        );
    }
    assert_eq!(
        c.j(&["batch", "replace", "in", "--files", "old", "new"])
            .status
            .code(),
        Some(2)
    );
    expect(
        c.j(&["replace", "in", "--all", "--files", "many", "new"]),
        0,
        b"",
    );
    fs::write(
        root.join("instructions"),
        r#"[{"old":"start","new":"A"},{"old":"end","new":"B"}]"#,
    )
    .unwrap();
    let mut cmd = c.command(&c.bin);
    expect(
        run(cmd
            .args(["replace", "in"])
            .stdin(File::open(root.join("instructions")).unwrap())),
        0,
        b"",
    );
    assert_eq!(fs::read(&c.file).unwrap(), b"A\r\nfirst\r\nfirst\r\nB");
    assert_eq!(
        fs::metadata(&c.file).unwrap().permissions().mode() & 0o777,
        0o751
    );
}

#[test]
fn short_reads_and_totals_in_batch() {
    let mut c = Case::new();
    c.put(b"one\r\ntwo\nthree");
    let root = c.dir.path();
    fs::write(root.join("second"), b"\n").unwrap();
    for args in [
        &["head", "-2", "in"][..],
        &["tail", "-1", "in"],
        &["wc", "-l", "in", "second", "in"],
        &["ls", "-t", "."],
    ] {
        same(
            args,
            c.j(&[&["batch"][..], args].concat()),
            c.invoke(args, true, false),
        );
    }
    c.compare(&["wc", "-l", "in", "missing"]);
    c.locale = "en_US.UTF-8";
    c.fast_on_file(&["tail", "-2"]);
    c.fast_on_file(&["head", "-1"]);
}

#[test]
fn byte_filters_and_utc_batch_match_native() {
    let c = Case::new();
    c.put("a\r\nb\nb\nc\n");
    fs::write(c.dir.path().join("other"), b"a\r\nb\nd\n").unwrap();
    for args in [
        &["rev", "in"][..],
        &["comm", "in", "other"],
        &["comm", "-12", "in", "other"],
        &["comm", "-23", "in", "other"],
        &["date", "-u", "+UTC%%"],
    ] {
        same(
            args,
            c.j(&[&["batch"][..], args].concat()),
            c.invoke(args, true, false),
        );
    }
    for pair in [["-d", "\\r\\n"], ["\\n", ","], ["[:lower:]", "[:upper:]"]] {
        c.check(&["tr", pair[0], pair[1]], true);
    }
    c.put("rév😀\nlast");
    c.fast_on_file(&["rev"]);
}

#[test]
fn inherited_read_only_stdout_matches_native() {
    let c = Case::new();
    c.put(b"fn\n");
    for (native, args) in [
        ("/usr/bin/grep", &["grep", "-F", "fn", "in"][..]),
        ("/bin/cat", &["cat", "in"]),
    ] {
        let capture = |cmd: &mut Command| {
            cmd.stdout(File::open("/dev/null").unwrap())
                .output()
                .unwrap()
        };
        same(
            args,
            capture(c.command(&c.bin).args(args)),
            capture(c.command(native).arg0(args[0]).args(&args[1..])),
        );
    }
}

#[test]
fn sort_delegates_unterminated_block_boundary() {
    let c = Case::new();
    let mut bytes = b"ab\n".repeat(1365);
    bytes.push(b'z');
    c.put(bytes);
    c.compare(&["sort", "-r", "in"]);
    delegates(&c, &["sort", "-u", "in"]);
}

#[test]
fn closed_standard_descriptors_match_native() {
    let c = Case::new();
    c.put(b"a\nz\n");
    fs::write(c.dir.path().join("second"), b"a\nb\n").unwrap();
    for args in [
        &["date", "-u", "+%F"][..],
        &["comm", "in", "second"],
        &["sort", "in"],
        &["grep", "-nE", "a|z", "in"],
        &["cut", "-b1-3", "in"],
        &["tr", "-d", "a"],
    ] {
        let fd = if args[0] == "tr" { 0 } else { 1 };
        let capture = |cmd: &mut Command| {
            // SAFETY: close only the selected descriptor in the child before exec.
            unsafe {
                cmd.pre_exec(move || {
                    libc::close(fd);
                    Ok(())
                });
            }
            cmd.output().unwrap()
        };
        let expected = capture(c.command(args[0]).args(&args[1..]));
        assert!(!expected.status.success());
        same(args, capture(c.command(&c.bin).args(args)), expected);
    }
}

#[test]
fn date_closed_stdout_stops_errexit() {
    let c = Case::new();
    let invoke = |exe: &OsStr, tool: &[&str]| {
        c.command("/bin/sh")
            .args(["-c", r#"set -e; "$@" -u +%F >&-; echo continued >&2"#, "sh"])
            .arg(exe)
            .args(tool)
            .output()
            .unwrap()
    };
    let expected = invoke(OsStr::new("/bin/date"), &[]);
    assert_eq!(expected.status.code(), Some(1));
    same(&["date"], invoke(c.bin.as_os_str(), &["date"]), expected);
}

#[test]
fn grep_posix_treats_options_after_the_pattern_as_filenames() {
    let c = Case::new();
    fs::write(&c.file, "building module\n".repeat(140_000)).unwrap();
    fs::write(c.dir.path().join("--color=never"), "error: here\n").unwrap();
    for args in [
        ["-cE", "^error:", "--", "in"],
        ["-cE", "^error:", "in", "--color=never"],
    ] {
        let invoke = |cmd: &mut Command| run(cmd.env("POSIXLY_CORRECT", "1").args(args));
        let want = invoke(&mut c.command("/usr/bin/grep"));
        same(&args, invoke(c.command(&c.bin).arg("grep")), want);
    }
}

#[test]
fn wc_prints_names_beyond_ascii_like_macos_in_every_locale() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("\u{e9}5"), "a b\nc\n").unwrap();
    std::fs::write(dir.path().join("x"), "a\n").unwrap();
    for locale in ["C", "en_US.UTF-8"] {
        for args in [
            "-l \u{e9}5",
            "-c \u{e9}5",
            "-w \u{e9}5",
            "\u{e9}5",
            "-l x \u{e9}5",
        ] {
            let run = |program: &std::ffi::OsStr, batch: &[&str]| {
                let out = Command::new(program)
                    .args(batch)
                    .args(args.split(' '))
                    .current_dir(dir.path())
                    .env("LC_ALL", locale)
                    .output()
                    .unwrap();
                (out.status.code(), out.stdout, out.stderr)
            };
            let want = run("/usr/bin/wc".as_ref(), &[]);
            let own = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_jutils"));
            assert_eq!(run(own, &["wc"]), want, "{locale} {args}");
            assert_eq!(run(own, &["batch", "wc"]), want, "{locale} batch {args}");
        }
    }
}
