//! `jutils git status`, `jutils git diff --stat` and `jutils git grep` against the real Git.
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
const TEXT: &[&str] = &["diff"];
const ALL: [&[&str]; 4] = [STATUS, SHORT, STAT, TEXT];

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
        let done = self.tried(at, &[&["git"], args].concat());
        // It has this exit code when Git cannot start.
        (done.status.code() != Some(126)).then_some(done)
    }

    fn sandbox(&self, at: &Path, args: &[&str]) -> Command {
        self.sandbox_and(at, args, "")
    }

    fn sandbox_and(&self, at: &Path, args: &[&str], more: &str) -> Command {
        self.named("jutils", at, args, more)
    }

    fn named(&self, name: &str, at: &Path, args: &[&str], more: &str) -> Command {
        let exe = env!("CARGO_BIN_EXE_jutils");
        let rules = format!(
            "(version 1)(allow default)(deny file-write* (subpath \"/private/var\"))\
             (deny process-exec*)(allow process-exec* (literal \"{exe}\")){more}"
        );
        let mut command = self.command("/usr/bin/sandbox-exec", at);
        command.args(["-p", &rules]);
        if name != "jutils" {
            // Only a shell gives a program another name.
            command.args(["/bin/bash", "-c", "exec -a \"$0\" \"$@\"", name]);
        }
        command.arg(exe).args(args);
        command
    }

    /// An answer for a reader that takes so many lines. JBash says so in the name of the process.
    fn first(&self, at: &Path, lines: usize, args: &[&str], more: &str) -> Option<Output> {
        let more = format!("(allow process-exec* (literal \"/bin/bash\")){more}");
        let args = [&["git"], args].concat();
        let mut command = self.named(&format!("jutils:{lines}"), at, &args, &more);
        let done = command.output().unwrap();
        (done.status.code() != Some(126)).then_some(done)
    }

    fn alone(&self, at: &Path, args: &[&str]) -> Option<Output> {
        let done = self.tried(at, args);
        done.status.success().then_some(done)
    }

    fn tried(&self, at: &Path, args: &[&str]) -> Output {
        let done = self.sandbox(at, args).output().unwrap();
        // Without Git it ends with an error, but never through a signal or a panic.
        let code = done.status.code().filter(|&code| code != 101);
        let quiet = !String::from_utf8_lossy(&done.stderr).contains("panicked");
        assert!(code.is_some() && quiet, "{args:?} {done:?}");
        done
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

/// What `head` shows of an answer, and its code.
fn top(output: &Output, lines: usize) -> (Option<i32>, String) {
    let lines = output.stdout.split_inclusive(|&b| b == b'\n').take(lines);
    let text = lines.flatten().copied().collect::<Vec<_>>();
    (output.status.code(), text.escape_ascii().to_string())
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

/// What is staged stands in front of what only the files have, for all of them or for some paths.
#[test]
fn a_status_of_staged_files_or_of_paths_is_the_one_of_git() {
    let check = |git: &'static str| {
        let place = usual(git);
        let repo = place.repo();
        let words = |line: &'static str| line.split(' ').collect::<Vec<_>>();
        let same = |line| place.same(&repo, &words(line));
        let left = |line| {
            let args = words(line);
            place.left_to_git(&args);
            assert_eq!(place.own(&repo, &args), place.real(&repo, &args), "{line}");
        };
        for path in [
            "same",
            "top.txt",
            "some/001.txt",
            "src/new.rs",
            "src/deep/new file",
        ] {
            place.write(path, "staged\n");
        }
        place.run(&["add", "-A"]);
        same("status --short");
        // Changed, gone or with other rights after that, and some that are not staged.
        place.change("top.txt", "changed again\n");
        place.change("src/new.rs", "changed\n");
        place.change("many/007.txt", "changed\n");
        fs::remove_file(repo.join("some/001.txt")).unwrap();
        fs::remove_file(repo.join("src/image.png")).unwrap();
        let run = repo.join("src/run.sh");
        fs::set_permissions(run, fs::Permissions::from_mode(0o755)).unwrap();
        place.write("src/deep/other", "x");
        place.write("many/more/x", "x");
        for line in [
            "status --porcelain",
            "status --short",
            "status --short src",
            "status --short -- src top.txt",
            "status --porcelain -- src/deep/ same",
            "status --porcelain -- .",
            "status --short -- many/",
            "status --short -- many/007.txt many/008.txt",
            "status --short -- some/001.txt src/image.png",
            "-C src status --porcelain -- . ../same",
            "-C src status --porcelain -- deep/er",
        ] {
            same(line);
        }
        left("status --short -- src/deep/other");
        // Git looks for a new file among those that are gone, here only among these paths.
        place.run(&["rm", "-q", "--cached", "same"]);
        left("status --short");
        same("status --short -- top.txt some");
        place.commit();
        // Not tracked any more, but still there.
        place.run(&["rm", "-rq", "--cached", "src/empty", "some"]);
        same("status --short");
        same("status --short -- src");
        left("status --short -- some");
        // Git complains about a folder that is gone when it is in front of all paths.
        fs::remove_dir_all(repo.join("src/deep/er")).unwrap();
        same("status --short -- src/deep/er");
        left("status --short -- src/deep/er/");
        // A folder in place of a tracked file, and a file in place of a tracked folder.
        fs::remove_file(repo.join("top.txt")).unwrap();
        place.write("top.txt/x", "x");
        left("status --short -- top.txt");
        fs::remove_dir_all(repo.join("many")).unwrap();
        place.write("many", "x");
        left("status --short -- many");
    };
    std::thread::scope(|scope| gits().for_each(|git| drop(scope.spawn(move || check(git)))));
}

/// As after `git rm -r --cached .`, or after a first commit without files.
#[test]
fn new_names_are_shown_when_no_file_is_tracked() {
    for git in gits() {
        let place = Place::new(git);
        let repo = place.repo();
        let forms = || {
            place.same(&repo, SHORT);
            place.same(&repo, STATUS);
            place.same(&repo, &["-C", "src", "status", "--porcelain"]);
            for line in [
                "status -sb",
                "status --short -- .",
                "status --short -- new.txt",
                "diff --stat HEAD",
                "diff --check",
                "grep x",
            ] {
                let args: Vec<_> = line.split(' ').collect();
                assert_eq!(place.own(&repo, &args), place.real(&repo, &args), "{line}");
            }
        };
        place.run(&["commit", "-q", "--allow-empty", "-m", "none"]);
        place.write("new.txt", "x\n");
        place.write("src/new.txt", "x\n");
        forms();
        place.commit();
        place.run(&["rm", "-rq", "--cached", "."]);
        forms();
    }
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
    let text = place.real(&repo, &["diff", "-U1", "--", "top.txt"]);
    assert_eq!(run("batch git diff -U1 -- top.txt"), show(&text));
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
    // The names of staged files need no content.
    place.run(&["add", ".env.example"]);
    place.same(&place.repo(), &["diff", "--cached", "--name-only"]);
    place.left_to_git(&["diff", "--cached"]);
    place.left_to_git(&["diff", "--cached", "--stat"]);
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
        &["status", "--porcelain", "nothere"],
        &["status", "--porcelain", "--", "*.txt"],
        &["status", "--porcelain", "--", ":!src"],
        &["diff", "--stat=60"],
        &["diff", "--numstat"],
        &["diff", "--stat", "-p"],
        &["diff", "-w"],
        &["diff", "-U"],
        &["diff", "src", "--stat"],
        &["diff", "nothere"],
        &["diff", "HEAD", "nothere"],
        &["diff", "top.txt/"],
        &["diff", "top.txt/x"],
        &["diff", "--quiet", "HEAD", "top.txt/x"],
        &["diff", "top.txt", &"x".repeat(300)],
        &["diff", "nothere", "--"],
        &["diff", "HEAD:top.txt", "HEAD:same"],
        &["diff", "--cached", "HEAD", "HEAD"],
        &["-C", "src", "diff", "--", "../../x"],
        &["-c", "core.quotepath=off", "status", "--porcelain"],
        &["-C", "none", "status", "--porcelain"],
    ] {
        compare(&place.repo(), args);
    }
    // Paths as seen from another folder.
    assert_eq!(compare(&place.repo().join("src"), SHORT), " M ../top.txt\n");
}

/// Adds commits with one or two parents or none, some of them in one second. All have the same file,
/// and with `more` each adds another one. `back` in 20 are older than their parents.
fn history(place: &Place, seed: &mut Seed, back: usize, more: bool) -> Vec<String> {
    let mut text = String::new();
    let mut dates = vec![1_700_000_000];
    for i in 1..=80 {
        let parent = i - 1 - seed.below(i.min(4));
        let mut date = dates[parent] + seed.below(3);
        let mut from = "M 100644 inline sub/a.txt\ndata 2\na\n".to_owned();
        if parent > 0 {
            from = format!("from :{parent}\n");
            let other = 1 + seed.below(parent);
            if seed.below(4) == 0 && other != parent {
                from += &format!("merge :{other}\n");
                date = date.max(dates[other]);
            }
        }
        if more {
            from += &format!("M 100644 inline {i}\ndata 0\n");
        }
        if seed.below(20) < back {
            date -= 40;
        }
        dates.push(date);
        text += &format!("commit refs/heads/x{i}\nmark :{i}\n");
        text += &format!("committer A <a@example.com> {date} +0000\ndata 0\n{from}\n");
    }
    import(place, &text)
}

/// Adds the commits of a text for `git fast-import` and gives their names.
fn import(place: &Place, text: &str) -> Vec<String> {
    let [history, marks] = ["history", "marks"].map(|name| place.home().join(name));
    fs::write(&history, text).unwrap();
    let mut import = place.command(place.program(), &place.repo());
    import.args(["fast-import", "--quiet", "--export-marks=../marks"]);
    import.stdin(File::open(history).unwrap());
    assert!(import.status().unwrap().success());
    let marks = fs::read_to_string(marks).unwrap();
    let ids = marks.lines().map(|line| line.split_once(' ').unwrap().1);
    ids.map(str::to_owned).collect()
}

/// A commit is older than its parent when a clock was wrong. Here the last one of a branch is, and
/// the other branch has the parent from another side as well.
#[test]
fn commits_with_wrong_dates_are_counted_by_git() {
    const ARGS: &[&str] = &["status", "-sb"];
    // Date and parents of each. The third is the last one of a branch, the fifth of the other.
    const PARENT: &str = "1000;1100 1;500 2;1200 2;1300 3 4";
    // It is further down, and the first commit of all.
    const FIRST: &str = "1000;400 1;500 2;1200 1;1300 3 4";
    let two = [(4, 2, "ahead 2"), (2, 4, "behind 2")];
    // The dates are right, but each branch merges the other again and again. So all paths meet only
    // in the first commit, and Git stops long before that one.
    let mut cross = "1000;1010 1;1015 1".to_owned();
    for i in 1..150 {
        let (one, other) = (2 * i, 2 * i + 1);
        cross += &format!(";{} {one} {other}", 1010 + 10 * i);
        cross += &format!(";{} {other} {one}", 1015 + 10 * i);
    }
    let last = [(299, 300, "ahead 1, behind 1")];
    let cases = [(PARENT, &two[..]), (FIRST, &two), (&cross, &last)];
    for (git, (commits, places)) in gits().flat_map(|git| cases.map(|case| (git, case))) {
        let mut place = Place::new(git);
        place.extra = vec![("LANG", "en_US.UTF-8".into())];
        let repo = place.repo();
        place.write("a.txt", "a\n");
        place.commit();
        place.run(&["remote", "add", "origin", "https://example.com/a.git"]);
        place.run(&["config", "branch.main.remote", "origin"]);
        place.run(&["config", "branch.main.merge", "refs/heads/main"]);
        let mut text = String::new();
        for (i, row) in commits.split(';').enumerate() {
            let (date, parents) = row.split_once(' ').unwrap_or((row, ""));
            text += &format!("commit refs/heads/x{i}\nmark :{}\n", i + 1);
            text += &format!("committer A <a@example.com> {date} +0000\ndata 0\n");
            for (parent, word) in parents.split_whitespace().zip(["from", "merge"]) {
                text += &format!("{word} :{parent}\n");
            }
            text += "M 100644 inline a.txt\ndata 2\na\n\n";
        }
        let ids = import(&place, &text);
        fs::create_dir_all(repo.join(".git/refs/remotes/origin")).unwrap();
        let stand = |own: usize, other: usize| {
            for (name, at) in [("heads/main", own), ("remotes/origin/main", other)] {
                fs::write(repo.join(".git/refs").join(name), format!("{}\n", ids[at])).unwrap();
            }
        };
        stand(4, 4);
        place.same(&repo, ARGS);
        for &(own, other, line) in places {
            stand(own, other);
            place.left_to_git(ARGS);
            let real = place.command(git, &repo).args(ARGS).output().unwrap();
            assert_eq!(show(&real), format!("## main...origin/main [{line}]\n"));
        }
    }
}

/// The line in front of the files counts the commits that only one of the two histories has.
#[test]
fn the_line_of_the_branch_is_the_one_of_git() {
    const FORMS: [&[&str]; 4] = [
        &["status", "-sb"],
        &["status", "--short", "--branch"],
        &["status", "--porcelain", "-b"],
        &["-C", "sub", "status", "--porcelain", "--branch"],
    ];
    let check = |git: &'static str, back: usize| {
        let mut place = Place::new(git);
        place.extra = vec![("LANG", "en_US.UTF-8".into())];
        let repo = place.repo();
        place.write("sub/a.txt", "a\n");
        place.run(&["add", "-A"]);
        // No commit, and then nothing to follow.
        let compare = |place: &Place| {
            for args in FORMS {
                assert_eq!(place.own(&repo, args), place.real(&repo, args), "{args:?}");
            }
        };
        compare(&place);
        place.commit();
        place.change("sub/a.txt", "b\n");
        let same = |place: &Place| FORMS.iter().for_each(|args| place.same(&repo, args));
        same(&place);
        place.run(&["remote", "add", "origin", "https://example.com/a.git"]);
        place.run(&["config", "branch.main.remote", "origin"]);
        place.run(&["config", "branch.main.merge", "refs/heads/main"]);
        // The branch on the server is gone.
        same(&place);
        let mut seed = Seed::new(back as u64 + 1);
        let ids = history(&place, &mut seed, back, false);
        fs::create_dir_all(repo.join(".git/refs/remotes/origin")).unwrap();
        for round in 0..25 {
            if round == 12 {
                // As `clone --single-branch` writes it.
                let fetch = "+refs/heads/main:refs/remotes/origin/main";
                place.run(&["config", "remote.origin.fetch", fetch]);
            }
            for name in ["heads/main", "remotes/origin/main"] {
                let id = &ids[seed.below(ids.len())];
                fs::write(repo.join(".git/refs").join(name), format!("{id}\n")).unwrap();
            }
            if back == 0 {
                place.same(&repo, FORMS[0]);
            } else if let Some(own) = place.native(&repo, FORMS[0]) {
                assert_eq!(own, place.real(&repo, FORMS[0]));
            }
        }
        place.run(&["pack-refs", "--all"]);
        compare(&place);
        // It says nothing about this branch.
        let fetch = "+refs/heads/other:refs/remotes/origin/other";
        place.run(&["config", "remote.origin.fetch", fetch]);
        place.left_to_git(FORMS[0]);
        compare(&place);
        let fetch = "+refs/heads/*:refs/remotes/origin/*";
        place.run(&["config", "remote.origin.fetch", fetch]);
        // Another language, and a name that needs its long form.
        place.extra = vec![("LANG", "de_DE.UTF-8".into())];
        place.left_to_git(FORMS[0]);
        compare(&place);
        place.extra = vec![("LANG", "C".into())];
        place.run(&["branch", "origin/main"]);
        place.left_to_git(FORMS[0]);
        compare(&place);
        place.run(&["checkout", "-q", "--detach"]);
        same(&place);
    };
    std::thread::scope(|scope| {
        for git in gits() {
            for back in [0, 2] {
                scope.spawn(move || check(git, back));
            }
        }
    });
}

/// Three dots stand for the last commit that both have. There can be several of them or none.
#[test]
fn a_difference_from_the_common_commit_is_the_one_of_git() {
    let check = |git: &'static str, back: usize| {
        let place = Place::new(git);
        let repo = place.repo();
        place.write("sub/a.txt", "a\n");
        place.commit();
        let mut seed = Seed::new(back as u64 + 5);
        let ids = history(&place, &mut seed, back, true);
        let mut known = 0;
        for _ in 0..25 {
            let [one, two] = [(); 2].map(|()| &ids[seed.below(ids.len())][..]);
            let range = format!("{one}...{two}");
            let args = ["diff", "--name-only", &range];
            let own = place.native(&repo, &args);
            known += usize::from(own.is_some());
            let own = own.unwrap_or_else(|| place.own(&repo, &args));
            assert_eq!(own, place.real(&repo, &args), "{git} {range}");
        }
        assert!(known >= 8, "{known}");
    };
    std::thread::scope(|scope| {
        for git in gits() {
            for back in [0, 2] {
                scope.spawn(move || check(git, back));
            }
        }
    });
}

/// Commits, the index and the files, in the forms that agents use, each with its exit code.
#[test]
fn a_difference_between_two_states_is_the_one_of_git() {
    let check = |git: &'static str| {
        let place = usual(git);
        let repo = place.repo();
        let words = |line: &'static str| line.split(' ').collect::<Vec<_>>();
        let same = |line| place.same(&repo, &words(line));
        let left = |line| {
            let args = words(line);
            place.left_to_git(&args);
            assert_eq!(place.own(&repo, &args), place.real(&repo, &args), "{line}");
        };
        place.run(&["tag", "start"]);
        // Two branches from this commit.
        place.write(
            "src/deep/er/code.rs",
            "fn a() {}\nfn other() {}\n".repeat(20),
        );
        place.write("side.txt", "side\n");
        place.commit();
        place.run(&["branch", "side"]);
        place.run(&["reset", "-q", "--soft", "start"]);
        // A line without an end, and lines of functions that Git cuts inside of a sign.
        let long = format!(
            "fn {}(\u{e9}\u{e9}\u{e9}\u{e9}) {{\n1\n2\n3\n4\n5\n",
            "a".repeat(71)
        );
        place.write("top.txt", "one\ntwo\nthree\nfour");
        place.write("long.rs", &long);
        place.write("latin.rs", b"fn caf\xe9 x\n1\n2\n3\n4\n5\n");
        place.write("src/image.png", b"\x89PNG\0\0\x01\x02");
        place.commit();
        place.write("same", "same\nstaged\n");
        place.write("long.rs", long + "staged\n");
        place.write("new file.txt", "new\n");
        place.write("nothing", "");
        place.run(&["add", "-A"]);
        place.change("same", "changed\n");
        place.change("latin.rs", b"fn caf\xe9 x\n1\n2\n3\n4\n5\n6\n");
        place.change("src/empty", "no longer\n");
        place.change("many/007.txt", "seven\n");
        let run = repo.join("src/run.sh");
        fs::set_permissions(run, fs::Permissions::from_mode(0o755)).unwrap();
        place.link("link", "same");
        for line in [
            "diff",
            "diff -p",
            "diff -U0",
            "diff --unified=1 HEAD",
            "diff -U100 start",
            "diff HEAD",
            "diff --cached",
            "diff --staged --stat",
            "diff --cached --name-status",
            "diff --cached start",
            "diff --stat HEAD",
            "diff --name-only",
            "diff --name-status HEAD",
            "diff start side",
            "diff start..side",
            "diff --stat start...",
            "diff --name-only main...side",
            "diff HEAD~1 HEAD",
            "diff HEAD HEAD",
            "diff --exit-code",
            "diff --exit-code --stat HEAD HEAD",
            "diff --quiet",
            "diff --quiet --cached",
            "diff --quiet HEAD -- top.txt",
            "diff --quiet HEAD -- top.txt same",
            "diff -- src",
            "diff src",
            "diff --stat HEAD src many",
            "diff --stat HEAD --exit-code -- *.txt",
            "diff --stat start -- :!src",
            "diff HEAD -- nothere",
            "-C src diff --stat",
            "-C src diff HEAD -- . ../same",
            "--no-pager diff --no-color --no-ext-diff",
            "--no-optional-locks diff --cached -- same",
        ] {
            same(line);
        }
        // Several threads for one call, and one for each when others are at work.
        let index = File::open(repo.join(".git/index")).unwrap();
        // SAFETY: the descriptor is open.
        assert_eq!(unsafe { libc::flock(index.as_raw_fd(), libc::LOCK_EX) }, 0);
        same("diff HEAD");
        // Git writes a part of its answer into this file before it reads it.
        let target = repo.join("many/008.txt");
        let mut own = place.sandbox(&repo, &["git", "diff"]);
        own.stdout(File::create(target).unwrap());
        assert_eq!(own.status().unwrap().code(), Some(126));
        // A new file can be one that is gone. That matters only when somebody wants its name.
        fs::remove_file(repo.join("some/007.txt")).unwrap();
        for line in [
            "diff",
            "diff --quiet HEAD",
            "diff --no-renames HEAD",
            "diff --no-renames --name-status start",
            "diff --stat HEAD -- some same",
        ] {
            same(line);
        }
        left("diff HEAD");
        left("diff --name-status start");
        // A word with two meanings.
        place.run(&["branch", "src"]);
        left("diff src");
        same("diff src -- src");
        // Git shows this as two changes.
        place.link("same", "top.txt");
        left("diff");
        left("diff --name-status HEAD -- same");
        // Git looks at the attributes of a file for the exit code alone too, and can complain.
        place.write(".gitattributes", "!top.txt text\n");
        left("diff --quiet start HEAD -- top.txt");
        left("diff --exit-code --name-only start HEAD -- top.txt");
        left("diff --cached --name-status --exit-code start -- top.txt");
        same("diff --name-only start HEAD -- top.txt");
        // A file that was only touched behind one that differs. Git writes its index then.
        for path in [".gitattributes", "same"] {
            fs::remove_file(repo.join(path)).unwrap();
        }
        same("diff --quiet HEAD -- many");
        old(&repo.join("many/009.txt"), 5);
        left("diff --quiet HEAD -- many");
        // So many lines take more memory here than in Git, but not one small file after the other.
        for i in 10..60 {
            place.change(&format!("many/{i:03}.txt"), "a\n".repeat(50_000));
        }
        same("diff --stat -- many/01* many/02* many/03* many/04* many/05*");
        place.change("many/008.txt", "a\n".repeat(2_200_000));
        left("diff --stat -- many/008.txt");
        let lose = |name: &str| {
            let id = show(&place.real(&repo, &["rev-parse", name]));
            let folder = repo.join(".git/objects").join(&id[..2]);
            fs::remove_file(folder.join(id[2..].trim_end())).unwrap();
        };
        // A commit that has lost the text of a file. Git reads it for the exit code.
        lose("start:top.txt");
        same("diff --name-only start HEAD -- top.txt");
        left("diff --quiet start HEAD -- top.txt");
        left("diff --exit-code --name-only start HEAD -- top.txt");
        left("diff --quiet --cached start -- top.txt");
        // One that has lost its files.
        lose("side^{tree}");
        left("diff side side");
    };
    std::thread::scope(|scope| gits().for_each(|git| drop(scope.spawn(move || check(git)))));
}

/// Git writes about every mistake in a new line. Only when there is none the answer comes from here.
#[test]
fn a_check_finds_every_mistake_that_git_finds() {
    const CHECK: &[&str] = &["diff", "--check"];
    let place = Place::new(APPLE);
    let old = "a\nb \n \tc\n======= d\n\nend\n\n";
    place.write("text", old);
    place.write("binary", "a\n");
    place.write("gone", "a \n");
    place.commit();
    place.change("binary", b"a \n\0");
    fs::remove_file(place.repo().join("gone")).unwrap();
    for (text, clean) in [
        (format!("new\n{old}"), true),
        ("no end".to_owned(), true),
        ("\ta\n\t  b\n".to_owned(), true),
        ("a\tb \tc\n".to_owned(), true),
        ("<<<<<<<a\n========\n======\n".to_owned(), true),
        ("a\n\nb\n\n".to_owned(), true),
        ("a \n".to_owned(), false),
        ("a\t\n".to_owned(), false),
        ("a\r\n".to_owned(), false),
        ("a ".to_owned(), false),
        (" \ta\n".to_owned(), false),
        ("\t \ta\n".to_owned(), false),
        ("<<<<<<< a\n".to_owned(), false),
        ("|||||||\ta\n".to_owned(), false),
        ("=======\n".to_owned(), false),
        (">>>>>>> a\n".to_owned(), false),
        // The last line without its end.
        ("a\n======".to_owned(), true),
        ("a\n========".to_owned(), true),
        ("a\n=======".to_owned(), false),
        ("a\n|||||||".to_owned(), false),
        ("a\n<<<<<<<".to_owned(), false),
        (">>>>>>>".to_owned(), false),
        (format!("{old}\n"), false),
    ] {
        place.change("text", &text);
        let real = place.real(&place.repo(), CHECK);
        assert_eq!(real.status.success(), clean, "{text:?} {}", show(&real));
        assert_eq!(
            place.native(&place.repo(), CHECK),
            clean.then_some(real),
            "{text:?}"
        );
    }
}

/// Git shows no sizes when it knows that only the right to run the file is another one. It does not
/// know that for a file that it has to read.
#[test]
fn a_binary_file_with_other_rights_has_the_sizes_of_git() {
    for git in gits() {
        let place = Place::new(git);
        place.write("tool", b"\0\x01");
        place.commit();
        let tool = place.repo().join("tool");
        fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
        for sizes in [true, false] {
            for args in [
                STAT,
                TEXT,
                &["diff", "HEAD", "--stat"],
                &["diff", "--cached", "--stat"],
            ] {
                place.same(&place.repo(), args);
            }
            let shown = show(&place.real(&place.repo(), &["diff", "HEAD", "--stat"]));
            assert_eq!(shown.contains("2 -> 2"), sizes, "{shown}");
            place.run(&["add", "-A"]);
        }
    }
}

/// A search reads the files as they are now, in the order of the index and with Git's own words.
#[test]
fn a_search_in_tracked_files_has_the_lines_of_git() {
    let check = |git: &'static str, locale: &str| {
        let mut place = Place::new(git);
        place.extra = vec![("LC_ALL", locale.into())];
        place.write("a.txt", "old foo\n");
        place.write("a b/c.md", "caf\u{e9} foo\n");
        place.write("bin.dat", b"foo\0\nfoo\n");
        place.write("broken.txt", b"foo \xff\nbad \xff byte\nfoo\n");
        place.write("fold.txt", "\u{212a}ey\nmi\u{17f}s\nKEY\nMISS key\n");
        place.write("gone.txt", "foo\n");
        place.write(
            "late.txt",
            [&[b'x'; 9000][..], b"\nfoo\n\0\nfoo\n"].concat(),
        );
        place.write("long.txt", "some words\n".repeat(9000) + "foo\n");
        place.write("made.lock", "foo\n");
        place.write("src/deep/b.test.ts", "foo\n");
        place.write("src/deep/b.ts", "foo bar\r\nfoo|bar\n(foo)\n");
        place.write("topic/x.ts", "foo\n");
        place.write(".gitattributes", "*.lock -diff\n");
        place.link("link", "a.txt");
        place.commit();
        place.run(&["branch", "topic"]);
        fs::remove_file(place.repo().join("gone.txt")).unwrap();
        place.change("a.txt", "foo one\nbar\n\nx.y foo\nno end foo");
        place.write("untracked.txt", "foo\n");
        let repo = place.repo();
        let words = |line: &'static str| line.split(' ').collect::<Vec<_>>();
        let own = |at: &Path, line| {
            let args = words(line);
            let real = place.real(at, &args);
            let own = place.native(at, &args);
            assert_eq!(
                own.as_ref(),
                Some(&real),
                "{git} {locale} {line}\n{}",
                show(&real)
            );
        };
        for line in [
            "grep -n foo",
            "grep zzz",
            "grep -hn foo",
            "grep -nI foo",
            "grep -q foo",
            "grep -c foo",
            "grep -l foo -- *.ts *.dat",
            "grep -n -e foo -e key",
            "grep -ni key",
            "grep -niE k[e]y|foo",
            "grep -nE foo|bar",
            "grep -nE [a-z]{3} -- a.txt broken.txt",
            "grep -n \\bfoo\\b",
            "grep -nF x.y",
            "grep -c -e (",
            "grep -nC1 bar -- *.txt",
            "grep -no foo",
            "grep -oh foo -- *.txt *.ts",
            "grep -noE .{0,3}(foo|bar).{0,2} -- a.txt *.md *.ts",
            "grep -oE foo. -- bin.dat a.txt",
            "grep -hoiE [a-f]+o+ -- src a.txt",
            "grep --only-matching -c foo",
            "grep -lo foo",
            "grep -n foo a.txt src/deep",
            "grep foo -- nothere",
            "--no-optional-locks grep -n foo -- *.ts :!*.test.ts",
            "-C src grep -n foo",
            // As it was in a commit.
            "grep -n foo HEAD",
            "grep -c foo main",
            "grep -hin key HEAD -- fold.txt a.txt",
            "grep -l foo HEAD~0 -- *.ts *.dat :!src/deep/b.test.ts",
            "grep -nC1 foo topic -- src",
            "grep -no o. HEAD -- src",
            "grep -nI foo HEAD --",
            "grep foo HEAD -- nothere src/dee",
            "-C src grep -n foo HEAD -- .. :!../topic",
        ] {
            own(&repo, line);
        }
        for line in [
            "grep -n foo",
            "grep -n foo -- ../a.txt deep",
            "grep -l foo -- :!deep/*.test.ts",
        ] {
            own(&repo.join("src"), line);
        }
        let left = |line| {
            let args = words(line);
            place.left_to_git(&args);
            assert_eq!(place.own(&repo, &args), place.real(&repo, &args), "{line}");
        };
        for line in [
            "grep -nw foo",
            "grep ( -- a.txt",
            "grep -n -e foo ) a.txt",
            "grep -A 010 foo -- a.txt",
            "grep -B 08 foo a.txt",
            "grep -lin foo a.txt",
            "grep -oC1 foo a.txt",
            "grep -o -e foo -e bar",
            "grep -oE x*",
            "grep -head a.txt",
            "grep -nE foo|",
            "grep -nE \\bfoo",
            "grep -n ^$",
            "grep -n foo HEAD main",
            "grep -n foo HEAD:src --",
            "grep -n foo nothere",
            "grep -n foo nothere --",
            // Nothing can be below a file.
            "grep -n foo a.txt/",
            "grep foo src a.txt/x",
            // A branch and a folder.
            "grep -n foo topic",
        ] {
            left(line);
        }
        // Only Git knows which parts of a line match when its bytes are no text.
        match locale {
            "C" => own(&repo, "grep -noE o. -- broken.txt"),
            _ => left("grep -noE o. -- broken.txt"),
        }
        // Git ends with an error for a name that no file can have.
        place.left_to_git(&["grep", "foo", "a.txt", &"x".repeat(300)]);
        // Git alone opens a private file, and its lines stand in their place.
        place.write(".env.example", "foo\n");
        place.write("server.pem", "foo\n");
        place.run(&["add", ".env.example", "server.pem"]);
        for line in [
            "grep -n foo",
            "grep -no foo",
            "grep -c foo",
            "grep -l foo",
            "grep -hn foo",
        ] {
            left(line);
        }
        place.commit();
        left("grep -n foo HEAD");
        own(&repo, "grep -n foo HEAD -- src a.txt");
        // Neither a link nor a file without the right to read it is read for a tracked file.
        place.run(&["rm", "-q", "--cached", ".env.example", "server.pem"]);
        place.link("late.txt", "a.txt");
        left("grep -n foo");
        place.write("late.txt", "foo\n");
        fs::remove_file(repo.join("late.txt")).unwrap();
        place.write("late.txt", "foo\n");
        fs::set_permissions(repo.join("late.txt"), fs::Permissions::from_mode(0o0)).unwrap();
        left("grep -n foo");
    };
    std::thread::scope(|scope| {
        for git in gits() {
            for locale in ["C", "en_US.UTF-8"] {
                scope.spawn(move || check(git, locale));
            }
        }
    });
}

/// A file that is as Git left it comes out of a pack, and every write after that shows.
#[test]
fn a_search_takes_untouched_files_out_of_packs() {
    const LINES: &[&str] = &["grep", "-n", "foo [1-5]"];
    const COUNTS: &[&str] = &["grep", "-c", "foo"];
    let check = |git: &'static str| {
        let mut place = Place::new(git);
        place.extra = vec![("LC_ALL", "en_US.UTF-8".into())];
        let repo = place.repo();
        for i in 0..90 {
            let text = format!("line {i}\nfoo {}\nsome more words\n", i % 7);
            place.write(&format!("many/{i:03}.txt"), text.repeat(1 + i % 5));
        }
        place.write("many/large.txt", "foo and more\n".repeat(20_000));
        place.write("many/zero.dat", b"foo\0foo\n");
        // Git keeps its lines without the carriage return.
        place.write("ends/dos.txt", "foo one\r\nfoo two\r\n");
        place.write("ends/.gitattributes", "*.txt text\n");
        place.commit();
        place.run(&["repack", "-adq"]);
        // Whoever opens one of the many files gets an error.
        let shut_but = |args: &[&str], more: &str| {
            let many = repo.join("many");
            let rule = format!(
                "(deny file-read-data (require-all (subpath \"{}\") (vnode-type REGULAR-FILE))){more}",
                many.display()
            );
            let args = [&["git"], args].concat();
            place.sandbox_and(&repo, &args, &rule).output().unwrap()
        };
        let shut = |args: &[&str]| shut_but(args, "");
        for args in [
            &["grep", "-n", "foo [1-5]", "--", ":!many/large.txt"][..],
            &["grep", "-c", "foo", "--", "many/0*"],
            &["grep", "-ni", "FOO", "--", "many/*.dat", "many/0*"],
        ] {
            assert_eq!(shut(args), place.real(&repo, args), "{args:?}");
        }
        let same = || {
            [LINES, COUNTS]
                .iter()
                .for_each(|args| place.same(&repo, args))
        };
        assert_eq!(
            shut(LINES).status.code(),
            Some(126),
            "the large one has to be opened"
        );
        same();
        // Git reads the private files and no other one, also when no name is in front of a line.
        place.write("keys/a", "foo 2: foo 3\n");
        place.write("many/.env.example", "foo 4\nfoo\0");
        place.run(&["add", "."]);
        for options in ["-n", "-hn", "-ho", "-hc", "-l"] {
            let args = ["grep", options, "foo [1-5]", "--", ":!many/large.txt"];
            let env = repo.join("many/.env.example");
            let more = format!(
                "(allow process-exec*)(allow file-read-data (literal \"{}\"))",
                env.display()
            );
            assert_eq!(shut_but(&args, &more), place.real(&repo, &args), "{args:?}");
        }
        place.run(&["rm", "-qf", "keys/a", "many/.env.example"]);
        same();
        // Another text of the same length and with the old time, in the second of the first one.
        // Not even `git status` sees that.
        let path = repo.join("many/007.txt");
        let text = fs::read_to_string(&path).unwrap().replace("foo", "bar");
        fs::write(&path, text).unwrap();
        old(&path, 0);
        same();
        // One that is gone, a longer one, and in the end a pack with other bytes than its index says.
        fs::remove_file(repo.join("many/008.txt")).unwrap();
        place.write("many/009.txt", "foo 3\n".repeat(50));
        same();
        let packs = fs::read_dir(repo.join(".git/objects/pack")).unwrap();
        let mut packs = packs.map(|entry| entry.unwrap().path());
        let pack = packs
            .find(|path| path.extension().unwrap() == "pack")
            .unwrap();
        let mut data = fs::read(&pack).unwrap();
        let end = data.len() - 20;
        data[12..end].iter_mut().for_each(|b| *b ^= 0x55);
        fs::remove_file(&pack).unwrap();
        fs::write(&pack, &data).unwrap();
        same();
    };
    std::thread::scope(|scope| gits().for_each(|git| drop(scope.spawn(move || check(git)))));
}

/// `head` takes a few lines. Nobody opens the files behind them, and what Git has to say about
/// those does not count.
#[test]
fn a_search_ends_when_its_reader_has_all_lines() {
    let check = |git: &'static str| {
        let mut place = Place::new(git);
        place.extra = vec![("LC_ALL", "en_US.UTF-8".into())];
        let repo = place.repo();
        for (name, text) in [
            ("few/a", "foo\nbar\nfoo\n"),
            ("few/b", "bar\n"),
            ("few/c", "foo\nfoo\n"),
            ("few/shut", "foo\n"),
        ] {
            place.write(name, text);
        }
        for i in 0..600 {
            place.write(
                &format!("many/{i:03}"),
                format!("line {i}\nfoo {}\n", i % 7),
            );
        }
        // Too large for a look into the pack.
        place.write("many/100", "foo and more\n".repeat(4000));
        place.write("many/520", "rare\nfoo\n");
        place.write("many/590", "rare\n");
        place.commit();
        place.run(&["repack", "-adq"]);
        place.change("many/003", "foo is new\nrare\n");
        let shut = |path: &str| {
            fs::set_permissions(repo.join(path), fs::Permissions::from_mode(0o0)).unwrap();
        };
        shut("few/shut");
        let first = |lines, args: &str, more: &str| {
            let args: Vec<_> = args.split(' ').collect();
            let own = place.first(&repo, lines, &args, more)?;
            let real = place.real(&repo, &args);
            assert_eq!(
                top(&own, lines),
                top(&real, lines),
                "{git} {lines} {args:?}"
            );
            assert!(own.stderr.is_empty(), "{git} {lines} {args:?} {own:?}");
            Some(())
        };
        for (lines, args) in [
            (4, "grep -n foo -- few"),
            (1, "grep foo few"),
            (4, "grep -h foo -- few"),
            (2, "grep -c foo -- few"),
            (2, "grep -l foo -- few"),
            (5, "grep -nC1 foo -- few"),
            (4, "-C few grep -n foo"),
        ] {
            assert!(first(lines, args, "").is_some(), "{args}");
        }
        assert!(first(5, "grep -n foo -- few", "").is_none());
        // These are opened, and no other one of the many.
        let but = |names: &str| {
            let many = repo.join("many");
            let many = many.display();
            let rule = "(deny file-read-data (require-all (vnode-type REGULAR-FILE)";
            format!("{rule} (regex #\"^{many}/\") (require-not (regex #\"/({names})$\"))))")
        };
        for lines in [1, 3, 4, 40, 99] {
            let known = first(lines, "grep -n foo -- many", &but("003"));
            assert!(known.is_some(), "{lines}");
        }
        assert!(first(101, "grep -n foo -- many", &but("003")).is_none());
        for lines in [101, 4100, 5000] {
            let known = first(lines, "grep -n foo -- many", &but("003|100"));
            assert!(known.is_some(), "{lines}");
        }
        for lines in 1..5 {
            let known = first(lines, "grep -n rare -- many", &but("003|100"));
            assert!(known.is_some(), "{lines}");
        }
        // Git alone opens a private file. Its lines count in front of the last one, and behind that
        // nobody waits for them or for a message.
        place.write("few/.env.example", "foo 1\n");
        place.write("few/zz.pem", "foo 2\n");
        place.run(&["add", "few/.env.example", "few/zz.pem"]);
        shut("few/zz.pem");
        for lines in 1..3 {
            for path in ["zz.pem", ".env.example"] {
                let args = format!("grep -n foo -- few :!few/{path}");
                first(lines, &args, "(allow process-exec*)").unwrap();
            }
        }
    };
    std::thread::scope(|scope| gits().for_each(|git| drop(scope.spawn(move || check(git)))));
}

/// Random searches in random files, in many of them right after a change.
#[test]
fn random_searches_have_the_lines_of_git() {
    const WORDS: [&str; 16] = [
        "foo",
        "bar",
        "Key",
        "set",
        "x.y",
        "a|b",
        "fn main",
        "caf\u{e9}",
        "SET",
        "\u{212a}ey",
        "mi\u{17f}s",
        "(foo)",
        "foo_bar",
        "",
        "12 34",
        "Foo",
    ];
    const PATTERNS: [&str; 25] = [
        "foo",
        "key",
        "set",
        "x.y",
        "a|b",
        "^foo",
        "bar$",
        "[a-f]oo",
        "foo|bar",
        "fo+",
        "\\bfoo\\b",
        "foo\\|bar",
        "s.t",
        "k[e]y",
        ".",
        "^$",
        "caf.",
        "(foo)",
        "x*",
        "[[:space:]]foo",
        "zzz",
        "fn main",
        "foo$",
        "[0-9]{2}",
        ".{0,2}(foo|key|f).{0,3}",
    ];
    const PATHS: [&str; 12] = [
        "src",
        "src/",
        "*.rs",
        "docs/*.md",
        ".",
        "a b",
        ":!*.txt",
        ":^src/deep",
        "f3.rs",
        "nothere",
        "*1*",
        "../src",
    ];
    let known = std::sync::atomic::AtomicU64::new(0);
    let early = std::sync::atomic::AtomicU64::new(0);
    let all = rounds(4);
    let least = 10 * (all.end - all.start);
    each(all, |round| {
        let mut seed = Seed::new(round);
        let mut place = Place::new(gits().nth(round as usize % 2).unwrap_or(APPLE));
        place.extra = vec![("LC_ALL", ["C", "en_US.UTF-8"][seed.below(2)].into())];
        let repo = place.repo();
        let text = |seed: &mut Seed| {
            let mut text = String::new();
            for _ in 0..seed.below(12) {
                let words = (0..seed.below(5)).map(|_| WORDS[seed.below(WORDS.len())]);
                text += &words.collect::<Vec<_>>().join(" ");
                text += ["\n", "\n", "\n", "\r\n"][seed.below(4)];
            }
            let mut data = text.into_bytes();
            if seed.below(3) == 0 {
                data.pop();
            }
            let at = seed.below(data.len() + 1);
            match seed.below(12) {
                0 => data.insert(at, 0),
                1 => data.insert(at, 0xff),
                2 => data = [&[b'x'; 9000][..], b"\n", &data, b"\0"].concat(),
                3 => data = data.repeat(300),
                _ => {}
            }
            data
        };
        let mut files = Vec::new();
        for i in 0..100 {
            let folder = ["", "src/", "src/deep/", "a b/", "docs/"][seed.below(5)];
            let path = format!("{folder}f{i}.{}", ["txt", "rs", "md"][seed.below(3)]);
            place.write(&path, text(&mut seed));
            files.push(repo.join(path));
        }
        let attributes = [
            "*.md -diff\n",
            "*.txt text\n",
            "docs/* diff\n",
            "*.rs filter=x\n",
        ];
        if let Some(line) = attributes.get(seed.below(8)) {
            place.write(".gitattributes", line);
        }
        place.commit();
        if seed.below(4) > 0 {
            place.run(&["repack", "-adq"]);
        }
        for _ in 0..30 {
            let path = &files[seed.below(files.len())];
            match (seed.below(10), fs::read(path)) {
                (0, Ok(_)) => fs::remove_file(path).unwrap(),
                (1, _) => fs::write(path, text(&mut seed)).unwrap(),
                (2..5, Ok(mut data)) => {
                    // As long as before and with the old time.
                    data.iter_mut()
                        .filter(|b| b"ao".contains(b))
                        .for_each(|b| *b ^= b'a' ^ b'o');
                    fs::write(path, data).unwrap();
                    old(path, 0);
                }
                _ => {}
            }
            let mut args = vec!["grep"];
            for option in ["-n", "-i", "-I", "-h", "-l", "-c", "-C1", "-o"] {
                args.extend((seed.below(5) == 0).then_some(option));
            }
            args.extend([Some("-E"), Some("-F"), None, None][seed.below(4)]);
            args.extend(["-e", PATTERNS[seed.below(PATTERNS.len())]]);
            args.extend([Some("HEAD"), None, None][seed.below(3)]);
            args.push("--");
            args.extend((0..seed.below(3)).map(|_| PATHS[seed.below(PATHS.len())]));
            let at = [&repo, &repo.join("src")][seed.below(2)].clone();
            let real = place.real(&at, &args);
            let own = place.native(&at, &args);
            known.fetch_add(own.is_some().into(), std::sync::atomic::Ordering::Relaxed);
            let own = own.unwrap_or_else(|| place.own(&at, &args));
            assert_eq!(own, real, "round {round} {} {args:?}", place.git);
            let lines = 1 + seed.below(9);
            if let Some(own) = place.first(&at, lines, &args, "") {
                let at = format!("round {round} {} {lines} {args:?}", place.git);
                assert_eq!(top(&own, lines), top(&real, lines), "{at}");
                assert_eq!(own.stderr, real.stderr, "{at}");
                early.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    });
    assert!(known.into_inner() >= least && early.into_inner() >= least);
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
        (&["add", "-N", "later"][..], &ALL[..]),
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
    // Git names a folder in this list that is gone, also when no file has changed.
    let others = place.repo().join(".git/objects/info/alternates");
    fs::write(&others, "/none\n").unwrap();
    place.left_to_git(STAT);
    fs::remove_file(&others).unwrap();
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

/// Without lines in the answer Git reads a changed file only when it has the size of the old one.
#[test]
fn another_size_is_enough_for_a_name() {
    let place = usual(APPLE);
    let repo = place.repo();
    let text = |i: usize| format!("{i}\n{}", "some words in a line\n".repeat(200 + i));
    for i in 0..3 {
        place.write(&format!("near/{i}"), text(i));
    }
    place.commit();
    let mode = |path: &str, mode| {
        fs::set_permissions(repo.join(path), fs::Permissions::from_mode(mode)).unwrap();
    };
    for pack in [false, true] {
        if pack {
            // Git stores two of them as steps from the third one.
            place.run(&["repack", "-qadf"]);
        }
        for i in 0..3 {
            let path = &format!("near/{i}");
            place.change(path, "other\n");
            // Nobody can read it.
            mode(path, 0o200);
            for form in ["--name-only", "--name-status"] {
                place.same(&repo, &["diff", form, "--", path]);
            }
            // For an exit code Git wants to read it all the same, and complains.
            place.left_to_git(&["diff", "--quiet", "--", path]);
            place.left_to_git(&["diff", "--exit-code", "--name-only", "--", path]);
            mode(path, 0o644);
            place.same(&repo, &["diff", "--quiet", "--", path]);
            place.run(&["add", path]);
            // The file is the one of the commit again, and only its content shows that.
            place.change(path, text(i));
            place.left_to_git(&["diff", "--name-only", "HEAD", "--", path]);
            place.run(&["add", path]);
        }
    }
    // The first change is enough for a code without names.
    place.change("near/0", "other\n");
    place.change("near/1", "other\n");
    mode("near/1", 0o200);
    place.same(&repo, &["diff", "--quiet", "--", "near"]);
    place.left_to_git(&["diff", "--exit-code", "--name-only", "--", "near"]);
    mode("near/1", 0o644);
    place.same(&repo, &["diff", "--exit-code", "--name-only", "--", "near"]);
}

/// Git follows no such link and says so, also when nothing new is there.
#[test]
fn an_ignore_file_that_is_a_link_is_left_to_git() {
    let place = usual(APPLE);
    let below = &["status", "--short", "--", "src/deep/er"];
    place.same(&place.repo(), below);
    place.link("src/deep/.gitignore", "er/code.rs");
    place.left_to_git(below);
    place.commit();
    place.left_to_git(SHORT);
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

/// Lines out of a small set, so that many of them are equal. Without a number of kinds they look
/// like code, with empty ones and indentations.
fn lines(seed: &mut Seed, most: usize, kinds: usize) -> Vec<String> {
    const CODE: [&str; 8] = ["", "", "}", "x", "fn a() {", "_y = 1  ", "if b {", "$z"];
    const SPACE: [&str; 6] = ["", "", "  ", "    ", "\t", "        "];
    let count = seed.below(most) + 1;
    let line = |_| match kinds {
        0 if seed.below(40) == 0 => "a".repeat(74 + seed.below(5)) + "\u{e9}\u{e9}\u{e9}\n",
        0 => format!("{}{}\n", SPACE[seed.below(6)], CODE[seed.below(8)]),
        _ => format!("line {}\n", seed.below(kinds)),
    };
    (0..count).map(line).collect()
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

/// Git finds the lines of a difference in its own way, which is not always the shortest one, and has
/// rules for the place where it shows them.
#[test]
fn random_texts_have_the_same_changed_lines() {
    each(rounds(2), |round| {
        let mut seed = Seed::new(round);
        let mut place = Place::new(gits().nth(round as usize % 2).unwrap_or(APPLE));
        // Wide enough to see every single line.
        place.extra = vec![("COLUMNS", "9999".into())];
        let mut files = Vec::new();
        for i in 0..150 {
            let kinds = [2, 5, 30, 3000, 0, 0, 0][seed.below(7)];
            let most = if i % 50 == 0 {
                3000
            } else {
                [4, 30, 200][seed.below(3)]
            };
            let text = lines(&mut seed, most, kinds);
            let data = whole(&mut seed, &text);
            place.write(&format!("{i}"), &data);
            files.push((text, kinds, data));
        }
        place.commit();
        for (i, (text, kinds, data)) in files.iter().enumerate() {
            let text = edited(&mut seed, text, *kinds);
            let text = whole(&mut seed, &text);
            // Git would write its index for a file that was only touched.
            if text != *data {
                place.change(&format!("{i}"), text);
            }
        }
        for args in [
            STAT,
            TEXT,
            &["diff", "-U0"],
            &["diff", "-U1"],
            &["diff", "-U8"],
        ] {
            let own = place.native(&place.repo(), args).unwrap();
            let real = place.real(&place.repo(), args);
            let texts = [show(&own), show(&real)];
            let mut file = "";
            for (own, real) in texts[0].lines().zip(texts[1].lines()) {
                if real.starts_with("diff ") {
                    file = real;
                }
                assert_eq!(own, real, "round {round} {args:?} {file}");
            }
            assert!(own == real, "round {round} {args:?}");
        }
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
        let args = [STATUS, STAT, &["diff", "--cached"]][seed.below(3)];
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

/// A question about the state of these files or about the differences between two states.
fn question(seed: &mut Seed, paths: &[String]) -> Vec<String> {
    const SHOWS: [&[&str]; 10] = [
        &[],
        &[],
        &["-U0"],
        &["-U1"],
        &["--stat"],
        &["--name-only"],
        &["--name-status"],
        &["--check"],
        &["--quiet"],
        &["--stat", "--exit-code"],
    ];
    const STATES: [&[&str]; 8] = [
        &[],
        &[],
        &["HEAD"],
        &["HEAD~1"],
        &["--cached"],
        &["--cached", "HEAD~1"],
        &["HEAD~1..HEAD"],
        &["HEAD", "HEAD~1"],
    ];
    let mut args = vec!["status", ["--short", "--porcelain"][seed.below(2)]];
    if seed.below(3) > 0 {
        args = vec!["diff"];
        args.extend(SHOWS[seed.below(SHOWS.len())]);
        args.extend((seed.below(2) == 0).then_some("--no-renames"));
        args.extend(STATES[seed.below(STATES.len())]);
    }
    if seed.below(3) == 0 {
        args.push("--");
        for _ in 0..1 + seed.below(2) {
            let path = &paths[seed.below(paths.len())];
            let folder = path.split('/').next().unwrap();
            args.push([path, folder, "*.txt"][seed.below(3)]);
        }
    }
    args.into_iter().map(str::to_owned).collect()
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
        // Changes for a second commit, then for the index, and in the end for the files alone.
        for turn in 0..3 {
            for _ in 0..seed.below(8) {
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
            let path = &paths[seed.below(paths.len())][..];
            let ways: [&[&str]; 4] = [
                &["add", "-u"],
                &["add", "-f", "--", path],
                &["rm", "-q", "--cached", "--", path],
                &["reset", "-q"],
            ];
            if turn == 0 {
                place.run(&["commit", "-q", "--allow-empty", "-am", "y"]);
            } else if turn == 1 {
                let way = ways[seed.below(ways.len())];
                place.real(&repo, &[&["--literal-pathspecs"], way].concat());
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
        let more: Vec<_> = (0..10).map(|_| question(&mut seed, &paths)).collect();
        let more: Vec<Vec<_>> = more
            .iter()
            .map(|args| args.iter().map(|word| &word[..]).collect())
            .collect();
        let usual = [
            (STATUS, &repo),
            (SHORT, &repo),
            (STAT, &repo),
            (STATUS, &below),
            (STAT, &below),
        ];
        let more = more
            .iter()
            .map(|args| (&args[..], [&repo, &below][args.len() % 2]));
        for (args, at) in usual.into_iter().chain(more) {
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
