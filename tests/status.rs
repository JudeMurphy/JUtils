//! `jutils git status` and `jutils git diff --stat` against the real Git.
#![cfg(target_os = "macos")]
#[path = "../tools/seed.rs"]
mod seed;

use seed::Seed;
use std::fs::{self, File, FileTimes};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

const APPLE: &str = "/usr/bin/git";
const HOMEBREW: &str = "/opt/homebrew/bin/git";
const STATUS: &[&str] = &["status", "--porcelain"];
const SHORT: &[&str] = &["status", "--short"];
const STAT: &[&str] = &["diff", "--stat"];
const ALL: [&[&str]; 3] = [STATUS, SHORT, STAT];

fn gits() -> impl Iterator<Item = &'static str> {
    [APPLE, HOMEBREW]
        .into_iter()
        .filter(|git| Path::new(git).is_file())
}

struct Place {
    dir: tempfile::TempDir,
    git: &'static str,
    /// Git may write its index.
    locks: bool,
    extra: Vec<(&'static str, String)>,
}

impl Place {
    fn new(git: &'static str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let place = Self {
            dir,
            git,
            locks: false,
            extra: Vec::new(),
        };
        fs::create_dir(place.repo()).unwrap();
        place.run(&["init", "-q", "-b", "main"]);
        place
    }

    fn home(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn repo(&self) -> PathBuf {
        self.home().join("repo")
    }

    fn command(&self, program: &str, at: &Path) -> Command {
        let mut command = Command::new(program);
        let first = Path::new(self.git).parent().unwrap().display();
        command.current_dir(at).env_clear().env("HOME", self.home());
        command
            .env("PATH", format!("{first}:/usr/bin:/bin"))
            .stdin(Stdio::null());
        command.envs(self.extra.iter().map(|(key, value)| (key, value)));
        if !self.locks {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        command
    }

    /// Git itself. Apple's launcher in front of it only takes time.
    fn program(&self) -> &str {
        static APPLES: OnceLock<String> = OnceLock::new();
        if self.git != APPLE {
            return self.git;
        }
        APPLES.get_or_init(|| {
            let mut find = Command::new("/usr/bin/xcrun");
            let done = find.args(["--find", "git"]).output().unwrap();
            assert!(done.status.success(), "{done:?}");
            String::from_utf8(done.stdout).unwrap().trim().to_owned()
        })
    }

    fn real(&self, at: &Path, args: &[&str]) -> Output {
        let mut command = self.command(self.program(), at);
        command.args(args).output().unwrap()
    }

    fn own(&self, at: &Path, args: &[&str]) -> Output {
        let mut command = self.command(env!("CARGO_BIN_EXE_jutils"), at);
        command.arg("git").args(args).output().unwrap()
    }

    /// An answer in a place where no other program can start, or None.
    fn native(&self, at: &Path, args: &[&str]) -> Option<Output> {
        self.alone(at, &[&["git"], args].concat())
    }

    fn sandbox(&self, at: &Path, args: &[&str]) -> Command {
        let exe = env!("CARGO_BIN_EXE_jutils");
        let rules = format!(
            "(version 1)(allow default)(deny file-write* (subpath \"/private/var\"))\
             (deny process-exec*)(allow process-exec* (literal \"{exe}\"))"
        );
        let mut command = self.command("/usr/bin/sandbox-exec", at);
        command.args(["-p", &rules, exe]).args(args);
        command
    }

    fn alone(&self, at: &Path, args: &[&str]) -> Option<Output> {
        let done = self.sandbox(at, args).output().unwrap();
        // Without Git it ends with an error, but never through a signal or a panic.
        let code = done.status.code().filter(|&code| code != 101);
        let quiet = !String::from_utf8_lossy(&done.stderr).contains("panicked");
        assert!(code.is_some() && quiet, "{args:?} {done:?}");
        done.status.success().then_some(done)
    }

    #[track_caller]
    fn run(&self, args: &[&str]) {
        let mut command = self.command(self.program(), &self.repo());
        command.args(["-c", "maintenance.auto=false"]);
        for who in ["AUTHOR", "COMMITTER"] {
            command.env(format!("GIT_{who}_NAME"), "A");
            command.env(format!("GIT_{who}_EMAIL"), "a@example.com");
        }
        let done = command.args(args).output().unwrap();
        assert!(done.status.success(), "{args:?} {done:?}");
    }

    /// Writes a file that is older than every index.
    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        let path = self.repo().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        old(&path, 0);
    }

    /// Writes a tracked file again, at another time.
    fn change(&self, path: &str, data: impl AsRef<[u8]>) {
        self.write(path, data);
        old(&self.repo().join(path), 5);
    }

    fn link(&self, path: &str, target: &str) {
        let path = self.repo().join(path);
        let _ = fs::remove_file(&path);
        symlink(target, &path).unwrap();
        old(&path, 0);
    }

    fn commit(&self) {
        self.run(&["add", "-A"]);
        self.run(&["commit", "-q", "--allow-empty", "-m", "all"]);
    }

    fn index(&self) -> (u64, i64, i64, Vec<u8>) {
        let path = self.repo().join(".git/index");
        let meta = fs::metadata(&path).unwrap();
        (
            meta.ino(),
            meta.mtime(),
            meta.mtime_nsec(),
            fs::read(path).unwrap(),
        )
    }

    /// The same answer as Git, given without Git, which would not have written its index.
    #[track_caller]
    fn same(&self, at: &Path, args: &[&str]) {
        let own = self.native(at, args);
        let before = self.index();
        let real = self.real(at, args);
        assert_eq!(
            own.as_ref(),
            Some(&real),
            "{} {args:?}\n{}",
            self.git,
            show(&real)
        );
        assert!(before == self.index(), "Git wrote its index: {args:?}");
    }

    #[track_caller]
    fn all_same(&self) {
        for args in ALL {
            self.same(&self.repo(), args);
        }
    }

    #[track_caller]
    fn left_to_git(&self, args: &[&str]) {
        assert_eq!(self.native(&self.repo(), args), None, "{args:?}");
    }
}

fn show(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Sets the time of the last change, also for a link itself.
fn old(path: &Path, more: i64) {
    let time = libc::timespec {
        tv_sec: 1_700_000_000 + more,
        tv_nsec: 0,
    };
    let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: the path ends with NUL, and there are two times.
    let done = unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path.as_ptr(),
            [time, time].as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    assert_eq!(done, 0);
}

/// A repository with some of everything, committed.
fn usual(git: &'static str) -> Place {
    let place = Place::new(git);
    place.write("top.txt", "one\ntwo\nthree\n");
    place.write("a b/with space.txt", "x\n");
    place.write("src/deep/er/code.rs", "fn a() {}\nfn b() {}\n".repeat(20));
    place.write("src/run.sh", "#!/bin/sh\n");
    place.write("src/image.png", b"\x89PNG\0\0\x01");
    place.write("src/empty", "");
    place.write("same", "same\n");
    for i in 0..205 {
        place.write(&format!("many/{i:03}.txt"), format!("{i}\n"));
    }
    for i in 0..40 {
        place.write(&format!("some/{i:03}.txt"), format!("{i}\n"));
    }
    place.link("link", "top.txt");
    place.write(".gitignore", "*.log\n/build/\n!keep.log\nnode_modules\n");
    place.write("src/.gitignore", "gen*\n!general\n");
    place.commit();
    place
}

#[test]
fn every_kind_of_change_is_shown_like_git() {
    std::thread::scope(|scope| {
        for git in gits() {
            scope.spawn(|| {
                let mut place = usual(git);
                place.all_same();
                let repo = place.repo();
                // Changed files: longer, as long as before, other rights, empty, gone and binary.
                place.change("top.txt", "one\n2\nthree\nfour\n");
                place.change("same", "SAME\n");
                place.change("src/empty", "no longer\n");
                place.change("many/007.txt", "");
                place.change("many/100.txt", "101\n");
                place.change("some/007.txt", "8\n");
                place.change("src/image.png", b"\x89PNG\0\0\x01\x02");
                fs::set_permissions(repo.join("src/run.sh"), PermissionsExt::from_mode(0o755))
                    .unwrap();
                fs::remove_file(repo.join("a b/with space.txt")).unwrap();
                fs::remove_file(repo.join("many/200.txt")).unwrap();
                fs::remove_dir_all(repo.join("src/deep")).unwrap();
                place.link("link", "same");
                place.all_same();
                // Untracked ones: files, folders, links, and what ignore files say.
                place.write("new file", "x");
                place.write("src/new.rs", "x");
                place.write("many/new.txt", "x");
                place.write("some/x.log", "x");
                place.write("some/keep.log", "x");
                place.write("src/generated/x", "x");
                place.write("src/general/x", "x");
                place.write("build/x", "x");
                place.write("other/build/x", "x");
                place.write("only/ignored/x.log", "x");
                place.write("own/.gitignore", "*\n");
                place.write("own/x", "x");
                place.write("half/.gitignore", "*\n!x\n");
                place.write("half/x", "x");
                place.write("half/y", "x");
                fs::create_dir_all(repo.join("empty/er")).unwrap();
                place.link("src/dangling", "nowhere");
                place.link("folder", "src");
                place.all_same();
                // A repository inside.
                fs::create_dir(repo.join("inner")).unwrap();
                let done = place.real(&repo.join("inner"), &["init", "-q"]);
                assert!(done.status.success());
                place.all_same();
                for at in ["src", "many", "a b", "other/build"] {
                    place.same(&repo.join(at), STATUS);
                    place.same(&repo.join(at), STAT);
                }
                for args in [
                    &["-C", "src", "status", "--porcelain"][..],
                    &["--no-optional-locks", "status", "--porcelain=v1"],
                    &["--no-pager", "diff", "--stat"],
                    &["status", "-s"],
                ] {
                    place.same(&repo, args);
                }
                for columns in ["1", "40", "100", "400"] {
                    place.extra = vec![("COLUMNS", columns.to_owned())];
                    place.same(&repo, STAT);
                    place.same(&repo, STATUS);
                }
                place.extra.clear();
                // The attributes of the user, which count less than those of the repository.
                place.write("../.config/git/attributes", "*.txt -diff\n*.rs diff\n");
                place.same(&repo, STAT);
                place.write(".git/info/attributes", "many/* diff\n*.rs binary\n");
                place.same(&repo, STAT);
                // While another process works on the same files.
                let index = File::open(repo.join(".git/index")).unwrap();
                // SAFETY: the descriptor is open.
                assert_eq!(unsafe { libc::flock(index.as_raw_fd(), libc::LOCK_EX) }, 0);
                place.all_same();
                // A second working tree.
                place.run(&["worktree", "add", "-q", "--detach", "../second"]);
                let second = place.home().join("second");
                fs::write(second.join("top.txt"), "changed").unwrap();
                fs::write(second.join("new"), "").unwrap();
                // Its files are as new as its index, so their content decides.
                for args in ALL {
                    let own = place.native(&second, args);
                    assert_eq!(own, Some(place.real(&second, args)));
                }
            });
        }
    });
}

/// A shell of an agent sets an editor, which has nothing to do with these answers. Every variable
/// of Git once sent the call to Git.
#[test]
fn an_editor_in_the_environment_does_not_start_git() {
    let mut place = usual(APPLE);
    place.extra = vec![
        ("GIT_EDITOR", "true".into()),
        ("GIT_PAGER", "cat".into()),
        ("GIT_TERMINAL_PROMPT", "0".into()),
    ];
    place.all_same();
    place.extra.push(("GIT_TRACE", "0".into()));
    place.left_to_git(STATUS);
}

/// A batch once started two programs for each of these.
#[test]
fn a_batch_reads_changes_without_git() {
    let mut place = usual(APPLE);
    place.locks = true;
    place.change("top.txt", "changed\n");
    place.write("new", "");
    fs::write(place.repo().join("src/deep/er/code.rs"), "fn a() {}\n").unwrap();
    let repo = place.repo();
    let run = |line: &str| {
        let words: Vec<_> = line.split(' ').collect();
        let done = place.alone(&repo, &words);
        assert_eq!(
            done,
            Some(
                place
                    .command(env!("CARGO_BIN_EXE_jutils"), &repo)
                    .args(&words)
                    .output()
                    .unwrap()
            )
        );
        show(&done.unwrap())
    };
    let (status, stat) = (
        show(&place.real(&repo, STATUS)),
        show(&place.real(&repo, STAT)),
    );
    assert_eq!(status, " M src/deep/er/code.rs\n M top.txt\n?? new\n");
    assert_eq!(run("batch git status --short"), status);
    assert_eq!(
        run("batch git status --porcelain ::: git diff --stat ::: head -n 1 top.txt"),
        format!("{status}{stat}changed\n")
    );
    assert_eq!(
        run("batch git -C src status --porcelain :: rg -F new :: wc -l").trim(),
        "1"
    );
    let last = format!("{}\n", stat.lines().last().unwrap());
    assert_eq!(run("batch git diff --stat :: tail -n 1"), last);
    // Words that a batch does not take stay out of it.
    let words = ["batch", "git", "--no-optional-locks", "status", "--short"];
    let done = place
        .command(env!("CARGO_BIN_EXE_jutils"), &repo)
        .args(words)
        .output()
        .unwrap();
    assert_eq!((done.status.code(), &done.stdout[..]), (Some(2), &b""[..]));
    // Every other form still starts Git, here without a program that the repository names.
    let config = repo.join(".git/config");
    let line = format!(
        "[core]\n\tfsmonitor = touch {}\n",
        place.home().join("started").display()
    );
    fs::write(&config, fs::read_to_string(&config).unwrap() + &line).unwrap();
    let done = place
        .command(env!("CARGO_BIN_EXE_jutils"), &repo)
        .args(["batch", "git", "status", "--short"])
        .output()
        .unwrap();
    assert_eq!(show(&done), status);
    assert!(!place.home().join("started").exists());
}

/// Git writes its index when a file only looks changed. That is left to Git, and only once.
#[test]
fn git_still_writes_its_own_index() {
    let check = |git| {
        let mut place = usual(git);
        let same = place.repo().join("same");
        place.locks = true;
        for (i, args) in ALL.into_iter().enumerate() {
            place.same(&place.repo(), args);
            old(&same, 5 + i as i64);
            place.left_to_git(args);
            let before = place.index();
            let done = place.own(&place.repo(), args);
            assert_eq!((done.status.success(), &done.stdout[..]), (true, &b""[..]));
            assert!(before != place.index());
        }
        // Without the permission to write, a status can still be given.
        place.locks = false;
        old(&same, 9);
        place.same(&place.repo(), STATUS);
        place.left_to_git(STAT);
        // A file as new as the index can have changed after a look at it.
        let index = File::options()
            .append(true)
            .open(place.repo().join(".git/index"))
            .unwrap();
        let now = index.metadata().unwrap().modified().unwrap();
        let time = FileTimes::new().set_modified(now);
        File::open(&same).unwrap().set_times(time).unwrap();
        place.run(&["update-index", "--refresh"]);
        let index = File::options()
            .append(true)
            .open(place.repo().join(".git/index"))
            .unwrap();
        index.set_times(time).unwrap();
        place.all_same();
        place.locks = true;
        place.same(&place.repo(), STAT);
        place.left_to_git(STATUS);
    };
    std::thread::scope(|scope| gits().for_each(|git| drop(scope.spawn(move || check(git)))));
}

/// Keys and files with secrets. Their names and states are not private, but only Git opens them.
#[test]
fn private_files_and_folders_are_opened_by_git_alone() {
    let place = usual(APPLE);
    place.write(".env.example", "a\n");
    place.write("KeYs/one.txt", "a\n");
    place.commit();
    place.write("server.pem", "x");
    place.write("certs/server.key", "x");
    place.all_same();
    // An untracked folder, first in sight, then left out by a pattern.
    place.write("src/.SSH/config", "x");
    place.left_to_git(STATUS);
    place.same(&place.repo(), STAT);
    place.write(".git/info/exclude", ".ssh\n");
    place.all_same();
    // Another name in a tracked one.
    place.write("KeYs/two.txt", "x");
    place.left_to_git(STATUS);
    fs::remove_file(place.repo().join("KeYs/two.txt")).unwrap();
    // Another size says enough for a status, but not for the lines, and the same size for neither.
    place.change(".env.example", "longer\n");
    place.same(&place.repo(), STATUS);
    place.left_to_git(STAT);
    place.change(".env.example", "b\n");
    ALL.iter().for_each(|form| place.left_to_git(form));
}

/// A form without an answer here starts Git, and the caller sees no difference.
#[test]
fn every_other_form_is_left_to_git() {
    let place = usual(APPLE);
    place.change("top.txt", "changed\n");
    place.all_same();
    let compare = |at: &Path, args: &[&str]| {
        assert_eq!(place.native(at, args), None, "{args:?}");
        let own = place.own(at, args);
        assert_eq!(own, place.real(at, args), "{args:?}");
        show(&own)
    };
    for args in [
        &["status"][..],
        &["status", "-sb"],
        &["status", "--porcelain=v2"],
        &["status", "--porcelain", "-z"],
        &["status", "--porcelain", "--ignored"],
        &["status", "--porcelain", "src"],
        &["diff"],
        &["diff", "--stat", "HEAD"],
        &["diff", "--stat", "--cached"],
        &["diff", "--stat", "src"],
        &["diff", "--stat=60"],
        &["-c", "core.quotepath=off", "status", "--porcelain"],
        &["-C", "none", "status", "--porcelain"],
    ] {
        compare(&place.repo(), args);
    }
    // Paths as seen from another folder.
    assert_eq!(compare(&place.repo().join("src"), SHORT), " M ../top.txt\n");
}

/// Marks in the index that change the answer in a way that only Git knows.
#[test]
fn an_unusual_index_is_left_to_git() {
    let place = usual(APPLE);
    place.change("top.txt", "changed\n");
    let index = place.repo().join(".git/index");
    let start = fs::read(&index).unwrap();
    place.write("later", "x");
    for (args, forms) in [
        (&["add", "top.txt"][..], &ALL[..1]),
        (&["rm", "-q", "--cached", "src/empty"], &ALL[..1]),
        (&["add", "-N", "later"], &ALL[..]),
        (&["update-index", "--assume-unchanged", "top.txt"], &ALL[..]),
        (&["update-index", "--skip-worktree", "top.txt"], &ALL[..]),
        (&["update-index", "--index-version", "4"], &ALL[1..]),
        (&["update-index", "--split-index"], &ALL[1..]),
        (&["update-index", "--force-untracked-cache"], &ALL[1..]),
    ] {
        place.run(args);
        forms.iter().for_each(|form| place.left_to_git(form));
        fs::write(&index, &start).unwrap();
    }
    place.all_same();
}

/// Settings and attributes that name other files, programs or forms.
#[test]
fn unusual_settings_are_left_to_git() {
    let place = usual(APPLE);
    place.change("top.txt", "changed\n");
    let config = place.repo().join(".git/config");
    let usual = fs::read_to_string(&config).unwrap();
    for (i, line) in [
        "[status]\n\tshort = true",
        "[status]\n\tshowUntrackedFiles = no",
        "[status]\n\tbranch = true",
        "[core]\n\tfsmonitor = true",
        "[core]\n\tautocrlf = true",
        "[core]\n\texcludesFile = /none",
        "[core]\n\tattributesFile = /none",
        "[core]\n\ttrustctime = false",
        "[core]\n\tfileMode = false",
        "[core]\n\tcheckStat = minimal",
        "[core]\n\tuntrackedCache = true",
        "[diff]\n\talgorithm = histogram",
        "[diff]\n\tstatGraphWidth = 5",
        "[diff]\n\tignoreSubmodules = all",
        "[include]\n\tpath = other",
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(&config, format!("{usual}{line}\n")).unwrap();
        place.left_to_git(ALL[i % 2 * 2]);
    }
    fs::write(&config, &usual).unwrap();
    // Attributes that change what Git reads.
    let attributes = place.repo().join(".gitattributes");
    for line in [
        "*.txt filter=x",
        "*.txt ident",
        "*.txt eol=crlf",
        "[attr]x -diff",
        "\"top.txt\" -diff",
    ] {
        fs::write(&attributes, format!("{line}\n")).unwrap();
        place.left_to_git(STAT);
    }
    fs::remove_file(&attributes).unwrap();
    place.all_same();
    // Another size is a change whatever a filter makes of the file, so nobody looks at its content.
    fs::write(&attributes, "* filter=x\n").unwrap();
    place.same(&place.repo(), STATUS);
    place.change("same", "SAME\n");
    place.left_to_git(STATUS);
}

/// The bytes are those of the commit, but the size is not the one that Git has noted.
#[test]
fn a_file_with_converted_line_ends_is_no_change() {
    for git in gits() {
        let mut place = usual(git);
        place.locks = true;
        place.write(".gitattributes", "* text=auto\n");
        place.write("top.txt", "one\r\ntwo\r\n");
        place.write("src/run.sh", "#!/bin/sh\r\n");
        place.commit();
        place.change("top.txt", "one\ntwo\n");
        assert_eq!(show(&place.own(&place.repo(), STAT)), "");
        // With another mode it is one.
        place.change("src/run.sh", "#!/bin/sh\n");
        let run = place.repo().join("src/run.sh");
        fs::set_permissions(run, fs::Permissions::from_mode(0o755)).unwrap();
        let own = place.own(&place.repo(), STAT);
        assert_eq!(own, place.real(&place.repo(), STAT));
        assert!(show(&own).starts_with(" src/run.sh | 0\n 1 file changed"));
    }
}

/// Forms that Git reads in its own way. Each has a folder of its own, so one question is enough for
/// many of them.
#[test]
fn rare_patterns_and_attributes_mean_the_same_as_in_git() {
    let ranges = ["9-0", "0-9-", "a-A", "A-a", "b-A", "B-A"];
    let long = |spaces: usize| format!("-diff{}", " ".repeat(spaces));
    // The last one is a byte shorter than the lines that Git leaves out.
    let words = ["-diff=x", "!diff=x", "diff=", &long(2034)];
    let check = |git| {
        let place = Place::new(git);
        for (i, range) in ranges.iter().enumerate() {
            place.write(&format!("r{i}/.gitignore"), format!("f[{range}].txt\n"));
        }
        for (i, word) in words.iter().enumerate() {
            let line = format!("top.txt {word}\n");
            place.write(&format!("w{i}/.gitattributes"), line);
            place.write(&format!("w{i}/top.txt"), "one\n");
        }
        place.write("top.txt", "one\n");
        place.commit();
        for i in 0..ranges.len() {
            for name in ["f9", "f5", "f0", "f-", "fa", "fB"] {
                place.write(&format!("r{i}/{name}.txt"), "x\n");
            }
        }
        place.same(&place.repo(), STATUS);
        place.run(&["config", "--unset", "core.ignorecase"]);
        place.same(&place.repo(), STATUS);
        place.run(&["config", "core.ignorecase", "true"]);
        for i in 0..words.len() {
            place.change(&format!("w{i}/top.txt"), "changed\n");
        }
        place.same(&place.repo(), STAT);
        // Git complains about these or reads them in another way.
        place.change("top.txt", "changed\n");
        for word in [
            "--diff",
            "-diff linguist-\u{e9}",
            "diff=a\0 -diff",
            &long(2035),
        ] {
            place.write(".gitattributes", format!("top.txt {word}\n"));
            place.left_to_git(STAT);
        }
    };
    std::thread::scope(|scope| gits().for_each(|git| drop(scope.spawn(move || check(git)))));
}

/// After a crash or on a full disk the tree of the last commit can be empty, cut or gone.
#[test]
fn a_commit_without_its_tree_is_not_clean() {
    let place = Place::new(APPLE);
    place.write("a", "a\n");
    place.commit();
    let repo = place.repo();
    let id = show(&place.real(&repo, &["rev-parse", "HEAD^{tree}"]));
    let objects = repo.join(".git/objects");
    let file = objects.join(&id[..2]).join(id[2..].trim_end());
    let whole = fs::read(&file).unwrap();
    place.same(&repo, STATUS);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    for data in [Some(&whole[..whole.len() / 2]), Some(&whole[..0]), None] {
        match data {
            Some(data) => fs::write(&file, data).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        let own = place.own(&repo, STATUS);
        assert_eq!(own, place.real(&repo, STATUS));
        assert_eq!(own.status.code(), Some(128));
    }
}

/// Git takes a folder for a repository only when it can read these parts of it.
#[test]
fn a_damaged_repository_below_is_shown_like_git() {
    let place = Place::new(APPLE);
    place.write("a", "a\n");
    place.commit();
    let repo = place.repo();
    let done = place.real(&repo, &["init", "-q", "inner"]);
    assert!(done.status.success());
    place.same(&repo, STATUS);
    let git = repo.join("inner/.git");
    let answers = || (place.own(&repo, STATUS), place.real(&repo, STATUS));
    let rights = |mode| fs::set_permissions(git.join("objects"), fs::Permissions::from_mode(mode));
    rights(0o000).unwrap();
    let (own, real) = answers();
    // Before a check can fail, else nobody can remove the folder.
    rights(0o755).unwrap();
    assert_eq!((show(&own), &own), (String::new(), &real));
    fs::write(git.join("commondir"), "").unwrap();
    let (own, real) = answers();
    assert_eq!((own.status.code(), &own), (Some(128), &real));
    fs::remove_file(git.join("commondir")).unwrap();
    // A link to another place than a branch.
    fs::rename(git.join("HEAD"), git.join("other")).unwrap();
    symlink(git.join("other"), git.join("HEAD")).unwrap();
    let (own, real) = answers();
    assert_eq!((show(&own), &own), (String::new(), &real));
}

/// A named pipe has no end and often not even a start.
#[test]
fn a_pipe_in_place_of_a_file_does_not_stop_the_answer() {
    use wait_timeout::ChildExt;
    let place = usual(APPLE);
    let repo = place.repo();
    let pipe = |path: &str| {
        let path = repo.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: the path ends with NUL.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    };
    let ends = |at: &Path, args: &[&str]| {
        let mut command = place.sandbox(at, &[&["git"], args].concat());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let done = child.wait_timeout(std::time::Duration::from_secs(10));
        let _ = child.kill().and_then(|()| child.wait());
        let done = done.unwrap();
        done.unwrap_or_else(|| panic!("{at:?} {args:?} does not end"))
    };
    let log: &[&str] = &["log", "-1", "--oneline"];
    let forms = [
        STATUS,
        STAT,
        log,
        &["rev-parse", "HEAD"],
        &["branch", "--show-current"],
    ];
    pipe("new/.git");
    place.write("new/file", "x");
    ends(&repo, STATUS);
    assert_eq!(show(&place.own(&repo, STATUS)), "?? new/\n");
    pipe("inner/.git");
    for form in forms {
        ends(&repo.join("inner"), form);
    }
    for folder in ["new", "inner"] {
        fs::remove_dir_all(repo.join(folder)).unwrap();
    }
    place.write("other", "x");
    // The last ones count for every answer, and a pipe is not the same as an empty file.
    for (path, every) in [
        (".gitignore", false),
        (".gitattributes", false),
        (".git/info/exclude", false),
        (".git/index", false),
        (".git/refs/heads/main", false),
        (".git/objects/pack/pack-1.idx", false),
        (".git/packed-refs", true),
        (".git/config", true),
        (".git/HEAD", true),
    ] {
        let aside = place.home().join("aside");
        let there = fs::rename(repo.join(path), &aside).is_ok();
        pipe(path);
        for form in forms {
            let done = ends(&repo, form);
            assert!(!every || !done.success(), "{path} {form:?}");
        }
        fs::remove_file(repo.join(path)).unwrap();
        if there {
            fs::rename(&aside, repo.join(path)).unwrap();
        }
    }
    // Moving a file gave it another time.
    place.run(&["update-index", "-q", "--refresh"]);
    for form in forms {
        assert!(ends(&repo, form).success(), "{form:?}");
    }
}

/// A file can change in the second in which Git wrote its index. Its size and times are then those
/// that the index has, and only a look at the content shows the change.
#[test]
fn a_change_in_the_second_of_the_index_is_seen() {
    let place = usual(APPLE);
    let (path, index) = (place.repo().join("same"), place.repo().join(".git/index"));
    fs::write(&path, "SAME\n").unwrap();
    old(&path, 5);
    // The same second for both writes, without waiting for a lucky one.
    let mut data = fs::read(&index).unwrap();
    let name = data
        .windows(6)
        .position(|part| part == b"\0\x04same")
        .unwrap();
    let entry = name + 2 - 62;
    let now = fs::metadata(&path).unwrap();
    for (at, time) in [(0, now.ctime()), (8, now.mtime())] {
        data[entry + at..entry + at + 4].copy_from_slice(&(time as u32).to_be_bytes());
    }
    seal(&mut data);
    fs::write(&index, &data).unwrap();
    for (more, seen) in [(4, true), (5, true), (6, false)] {
        old(&index, more);
        place.all_same();
        let status = place.native(&place.repo(), STATUS).unwrap();
        assert_eq!(show(&status) == " M same\n", seen, "{more}");
    }
}

#[test]
fn unusual_names_and_kinds_are_left_to_git() {
    let place = usual(APPLE);
    let repo = place.repo();
    for name in ["\u{e9}", "tab\there", "back\\slash", "quote\"d"] {
        place.write(name, "x");
        place.left_to_git(STATUS);
        place.same(&repo, STAT);
        fs::remove_file(repo.join(name)).unwrap();
    }
    place.all_same();
    // The system finds a file under other letters. Without this setting Git sees two names.
    place.run(&["config", "--unset", "core.ignorecase"]);
    fs::rename(repo.join("top.txt"), repo.join("TOP.txt")).unwrap();
    place.left_to_git(STATUS);
    fs::rename(repo.join("TOP.txt"), repo.join("top.txt")).unwrap();
    fs::rename(repo.join("src"), repo.join("SRC")).unwrap();
    place.left_to_git(STATUS);
    fs::rename(repo.join("SRC"), repo.join("src")).unwrap();
    place.run(&["config", "core.ignorecase", "true"]);
    place.run(&["update-index", "--refresh"]);
    // Another kind of thing where a file was, or a link on the way to one.
    fs::remove_file(repo.join("same")).unwrap();
    fs::create_dir(repo.join("same")).unwrap();
    ALL.iter().for_each(|form| place.left_to_git(form));
    fs::remove_dir(repo.join("same")).unwrap();
    place.all_same();
    fs::rename(repo.join("src"), place.home().join("moved")).unwrap();
    symlink(place.home().join("moved"), repo.join("src")).unwrap();
    ALL.iter().for_each(|form| place.left_to_git(form));
}

/// The names of files and folders, with many that are alike.
const NAMES: &[&str] = &[
    "a",
    "b",
    "ab",
    "abc",
    "a b",
    "x.y",
    "a.txt",
    "b.txt",
    "A2",
    "Makefile",
    "foo",
    "foobar",
    "foo-bar",
    "foo.bar",
    "bar",
    ".hidden",
    "build",
    "log.txt",
    "x.log",
    "1",
    "2",
    "10",
    "data",
    "lib",
    "src",
    "test",
    "main.rs",
    "z[1]",
    "z!",
    "#x",
    "~",
    "a+b",
    "a,b",
    "-x",
    "@x",
    "a'b",
    "(x)",
    "{a}",
    "a*",
    "q?",
    "zz",
    "Zz1",
    "long-name-of-a-file.txt",
];

/// A pattern for these paths, as people write them or in rare forms.
fn pattern(seed: &mut Seed, paths: &[String], rare: bool) -> String {
    let path = &paths[seed.below(paths.len())];
    let parts: Vec<_> = path.split('/').collect();
    let mut text = match seed.below(4) {
        0 => path.clone(),
        1 => parts[seed.below(parts.len())].to_owned(),
        2 => parts[..1 + seed.below(parts.len())].join("/"),
        _ => parts[parts.len() - 1].to_owned(),
    };
    for _ in 0..seed.below(3) {
        let cut = seed.below(text.len());
        let end = (cut + 1 + seed.below(3)).min(text.len());
        let new = [
            "*", "?", "[a-m]", "[!x]", "[^b]", "*.", "a", "/", "**", "\\", "/**/", "**/", "[xyz",
            "[]a]",
        ];
        text.replace_range(cut..end, new[seed.below(if rare { new.len() } else { 8 })]);
    }
    let first = ["", "", "", "/", "!", "!/", "**/"];
    let last = ["", "", "", "/", "/*", "/**", "*", " ", "\\ ", "\r"];
    let last = last[seed.below(if rare { last.len() } else { 7 })];
    format!("{}{text}{last}", first[seed.below(first.len())])
}

/// Lines out of a small set, so that many of them are equal.
fn lines(seed: &mut Seed, most: usize, kinds: usize) -> Vec<String> {
    (0..seed.below(most) + 1)
        .map(|_| format!("line {}\n", seed.below(kinds)))
        .collect()
}

/// Another version of these lines: some gone, some new, some moved.
fn edited(seed: &mut Seed, old: &[String], kinds: usize) -> Vec<String> {
    let mut new = old.to_vec();
    for _ in 0..1 + seed.below(6) {
        let at = seed.below(new.len() + 1);
        let end = (at + seed.below(8)).min(new.len());
        let more = if seed.below(2) == 0 {
            Vec::new()
        } else {
            lines(seed, 6, kinds)
        };
        let gone: Vec<_> = new.splice(at..end, more).collect();
        if seed.below(4) == 0 {
            let at = seed.below(new.len() + 1);
            new.splice(at..at, gone);
        }
    }
    new
}

fn whole(seed: &mut Seed, lines: &[String]) -> Vec<u8> {
    let mut text = lines.concat();
    if seed.below(6) == 0 {
        text.pop();
    }
    text.into_bytes()
}

/// How many random cases to run: a few with every test run, and any number by hand.
fn rounds(usual: u64) -> std::ops::Range<u64> {
    let number = |key: &str| std::env::var(key).ok()?.parse().ok();
    let start = number("JUTILS_SEED").unwrap_or(1);
    start..start + number("JUTILS_ROUNDS").unwrap_or(usual)
}

/// Runs the cases on several threads.
fn each(rounds: std::ops::Range<u64>, run: impl Fn(u64) + Sync) {
    let next = std::sync::atomic::AtomicU64::new(rounds.start);
    let failed = std::sync::Mutex::new(Vec::new());
    let run = || {
        loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if at >= rounds.end {
                return;
            }
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(at))).is_err() {
                failed.lock().unwrap().push(at);
            }
        }
    };
    std::thread::scope(|scope| (0..6).for_each(|_| drop(scope.spawn(run))));
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "JUTILS_SEED={failed:?}");
}

/// Git counts the lines of a difference in its own way, which is not always the shortest one.
#[test]
fn random_texts_have_the_same_numbers_of_lines() {
    each(rounds(2), |round| {
        let mut seed = Seed::new(round);
        let mut place = Place::new(gits().nth(round as usize % 2).unwrap_or(APPLE));
        // Wide enough to see every single line.
        place.extra = vec![("COLUMNS", "9999".into())];
        let mut files = Vec::new();
        for i in 0..150 {
            let kinds = [2, 5, 30, 3000][seed.below(4)];
            let most = if i % 50 == 0 {
                3000
            } else {
                [4, 30, 200][seed.below(3)]
            };
            let text = lines(&mut seed, most, kinds);
            place.write(&format!("{i}"), whole(&mut seed, &text));
            files.push((text, kinds));
        }
        place.commit();
        for (i, (text, kinds)) in files.iter().enumerate() {
            let text = edited(&mut seed, text, *kinds);
            place.change(&format!("{i}"), whole(&mut seed, &text));
        }
        let own = place.own(&place.repo(), STAT);
        let real = place.real(&place.repo(), STAT);
        let (own, real) = (show(&own), show(&real));
        for (own, real) in own.lines().zip(real.lines()) {
            assert_eq!(own, real, "round {round}");
        }
        assert_eq!(own, real, "round {round}");
    });
}

/// Gives an index the checksum that belongs to its bytes.
fn seal(data: &mut [u8]) {
    unsafe extern "C" {
        fn CC_SHA1(data: *const u8, length: u32, digest: *mut u8) -> *mut u8;
    }
    let (body, sum) = data.split_at_mut(data.len() - 20);
    // SAFETY: the input is alive, and the result has 20 bytes.
    unsafe { CC_SHA1(body.as_ptr(), body.len() as u32, sum.as_mut_ptr()) };
}

/// A damaged index is left to Git. One that was made on purpose, with the right checksum, can say
/// anything, but must not end the program or let it hang.
#[test]
fn a_damaged_index_is_left_to_git() {
    let place = Place::new(APPLE);
    for name in ["a", "b/c", "b/d/e.txt", "f g"] {
        place.write(name, name);
    }
    place.commit();
    place.change("b/c", "changed\n");
    place.all_same();
    let index = place.repo().join(".git/index");
    let start = fs::read(&index).unwrap();
    let turns = rounds(40);
    let mut seed = Seed::new(turns.start);
    for turn in turns {
        let mut data = start.clone();
        for _ in 0..1 + seed.below(3) {
            let at = seed.below(data.len());
            data[at] = [0, 1, b'/', b'.', 0xff, seed.below(256) as u8][seed.below(6)];
        }
        if seed.below(5) == 0 {
            data.truncate(20 + seed.below(data.len() - 20));
        }
        let args = [STATUS, STAT][seed.below(2)];
        if turn % 2 == 0 {
            seal(&mut data);
            fs::write(&index, &data).unwrap();
            place.native(&place.repo(), args);
        } else if data != start {
            fs::write(&index, &data).unwrap();
            place.left_to_git(args);
        }
    }
}

#[test]
fn random_repositories_have_the_same_changes() {
    let native = std::sync::atomic::AtomicU64::new(0);
    let all = std::sync::atomic::AtomicU64::new(0);
    each(rounds(12), |round| {
        let mut seed = Seed::new(round);
        let mut place = Place::new(gits().nth(round as usize % 2).unwrap_or(APPLE));
        let repo = place.repo();
        // Most rounds have only what is answered without Git.
        let rare = seed.below(4) == 0;
        let mut folders = vec![String::new()];
        for _ in 0..1 + seed.below(7) {
            let above = &folders[seed.below(folders.len())];
            folders.push(format!("{above}{}/", NAMES[seed.below(NAMES.len())]));
        }
        let mut paths = Vec::new();
        for _ in 0..5 + seed.below(50) {
            let path = format!(
                "{}{}",
                folders[seed.below(folders.len())],
                NAMES[seed.below(NAMES.len())]
            );
            let full = repo.join(&path);
            let mut above = full.ancestors().skip(1).take_while(|up| *up != repo);
            let taken = above.any(|up| up.symlink_metadata().is_ok_and(|meta| !meta.is_dir()));
            if full.symlink_metadata().is_ok() || taken {
                continue;
            }
            match seed.below(12) {
                0 => place.write(&path, b"a\0b"),
                1 => place.write(&path, ""),
                2 => {
                    fs::create_dir_all(full.parent().unwrap()).unwrap();
                    place.link(&path, NAMES[seed.below(NAMES.len())]);
                }
                _ => {
                    let text = lines(&mut seed, 30, 9);
                    place.write(&path, whole(&mut seed, &text));
                }
            }
            paths.push(path);
        }
        if paths.is_empty() {
            return;
        }
        // Half of the files are tracked, whatever the ignore files say.
        let mut tracked: Vec<_> = paths
            .iter()
            .filter(|_| seed.below(3) > 0)
            .cloned()
            .collect();
        tracked.push(paths[0].clone());
        fs::create_dir_all(place.home().join(".config/git")).unwrap();
        for file in [".gitignore", ".git/info/exclude", "../.config/git/ignore"] {
            if seed.below(3) > 0 {
                let text: Vec<_> = (0..seed.below(5) + 1)
                    .map(|_| pattern(&mut seed, &paths, rare))
                    .collect();
                place.write(file, text.join("\n"));
            }
        }
        for folder in &folders[1..] {
            if seed.below(4) == 0 && repo.join(folder).is_dir() {
                let below: Vec<_> = paths
                    .iter()
                    .filter_map(|path| path.strip_prefix(&folder[..]))
                    .map(str::to_owned)
                    .collect();
                if !below.is_empty() {
                    let text: Vec<_> = (0..seed.below(3) + 1)
                        .map(|_| pattern(&mut seed, &below, rare))
                        .collect();
                    place.write(&format!("{folder}.gitignore"), text.join("\n"));
                }
            }
        }
        if seed.below(3) == 0 {
            let words = [
                "-text",
                "text=auto",
                "binary",
                "-diff",
                "diff",
                "diff=rust",
                "text eol=lf",
                "linguist-generated",
                "merge=union",
                "!diff",
                "-text diff",
            ];
            let text: Vec<_> = (0..seed.below(5) + 1)
                .map(|_| {
                    format!(
                        "{} {}\n",
                        pattern(&mut seed, &paths, rare).replace(' ', "?"),
                        words[seed.below(words.len())]
                    )
                })
                .collect();
            let file = [
                ".gitattributes",
                ".git/info/attributes",
                "../.config/git/attributes",
            ][seed.below(3)];
            place.write(file, text.concat());
            if !file.contains("git/") {
                tracked.push(file.into());
            }
        }
        let args: Vec<_> = ["--literal-pathspecs", "add", "-f", "--"]
            .into_iter()
            .chain(tracked.iter().map(|path| &path[..]))
            .collect();
        place.run(&args);
        place.run(&["commit", "-q", "-m", "x"]);
        for _ in 0..seed.below(12) {
            let path = &tracked[seed.below(tracked.len())];
            let full = repo.join(path);
            let Ok(meta) = full.symlink_metadata() else {
                continue;
            };
            let time = seed.below(3) as i64;
            match seed.below(14) {
                0 => fs::remove_file(&full).unwrap_or_default(),
                1 if path.contains('/') => fs::remove_dir_all(full.parent().unwrap()).unwrap(),
                2 if meta.is_file() => {
                    fs::set_permissions(&full, PermissionsExt::from_mode(0o755)).unwrap()
                }
                3 => old(&full, 7),
                4 if rare => {
                    fs::remove_file(&full).unwrap_or_default();
                    fs::create_dir_all(&full).unwrap();
                    fs::write(full.join("x"), "").unwrap();
                }
                5 => {
                    let new = full.with_file_name(NAMES[seed.below(NAMES.len())]);
                    fs::rename(&full, new).unwrap_or_default();
                }
                // Fails for a repository inside without a commit.
                6 if rare => drop(place.real(&repo, &["add", "-A"])),
                7 => {
                    let _ = fs::create_dir_all(full.with_file_name("empty folder/er"));
                }
                8 => {
                    let inner = full.with_file_name("inner");
                    if fs::create_dir(&inner).is_ok() {
                        assert!(place.real(&inner, &["init", "-q"]).status.success());
                    }
                }
                9 if meta.is_file() => place.write(path, b"\0"),
                10 if rare => {
                    let name = path.to_uppercase();
                    fs::rename(&full, repo.join(name)).unwrap_or_default();
                }
                _ if meta.is_file() => {
                    let text = String::from_utf8_lossy(&fs::read(&full).unwrap()).into_owned();
                    let text: Vec<_> = text.split_inclusive('\n').map(str::to_owned).collect();
                    let text = edited(&mut seed, &text, 9);
                    place.write(path, whole(&mut seed, &text));
                    old(&full, time);
                }
                _ => {}
            }
        }
        // Sometimes another process works on the same files.
        let index = File::open(repo.join(".git/index")).unwrap();
        if seed.below(2) == 0 {
            // SAFETY: the descriptor is open.
            assert_eq!(unsafe { libc::flock(index.as_raw_fd(), libc::LOCK_EX) }, 0);
        }
        place.locks = seed.below(2) == 0;
        if seed.below(3) == 0 {
            place.extra = vec![("COLUMNS", (1 + seed.below(120)).to_string())];
        }
        let below = tracked[seed.below(tracked.len())]
            .rsplit_once('/')
            .map_or(repo.clone(), |(up, _)| repo.join(up));
        for (args, at) in [
            (STATUS, &repo),
            (SHORT, &repo),
            (STAT, &repo),
            (STATUS, &below),
            (STAT, &below),
        ] {
            if !at.is_dir() {
                continue;
            }
            all.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let own = place.native(at, args);
            let before = place.index();
            let real = place.real(at, args);
            if let Some(own) = own {
                native.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert_eq!(
                    own,
                    real,
                    "round {round} {} {args:?}\n{}\ninstead of\n{}",
                    place.git,
                    show(&own),
                    show(&real)
                );
                assert!(
                    before == place.index(),
                    "Git wrote its index in round {round}: {args:?}"
                );
            }
        }
    });
    let (native, all) = (native.into_inner(), all.into_inner());
    eprintln!("{native} of {all} answers without Git");
    assert!(native * 2 > all, "{native} of {all}");
}
