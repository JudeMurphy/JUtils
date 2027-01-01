//! `jutils git log` and `jutils git rev-parse` against the real Git.
#![cfg(target_os = "macos")]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    /// An empty repository. The Git on PATH is the real one here.
    fn empty() -> Self {
        let place = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(place.repo()).unwrap();
        place.git(&["init", "-q", "-b", "main"]);
        place
    }

    /// Homebrew installs Git like this. Whoever gets here has started Git.
    fn fake(&self) {
        let git = self.home().join("Cellar/git/2.99/bin/git");
        fs::create_dir_all(git.parent().unwrap()).unwrap();
        fs::write(&git, "#!/bin/sh\necho started\nexit 77\n").unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Two commits and one file.
    fn small() -> Self {
        let place = Self::empty();
        place.fake();
        fs::write(place.repo().join("a.txt"), "a\n").unwrap();
        place.git(&["add", "a.txt"]);
        place.commit("one", "1700000000 +0000");
        place.commit("two", "1700000100 +0000");
        place
    }

    /// A repository with a merge, a tag, equal dates and unusual messages.
    fn new() -> Self {
        let place = Self::empty();
        place.fake();
        fs::create_dir(place.repo().join("sub")).unwrap();
        for (message, date) in [
            ("one", "1700000000 +0000"),
            ("two\nin two lines\n\nbody", "1700000100 +0000"),
            ("  \u{e9}t\u{e9}  ", "1700000100 -0330"),
        ] {
            place.commit(message, date);
        }
        fs::create_dir(place.repo().join("dir")).unwrap();
        fs::write(place.repo().join("dir/a b"), "one\ntwo\nthree\n").unwrap();
        fs::write(place.repo().join("dir/binary"), b"\0\xff no end").unwrap();
        fs::write(place.repo().join("empty"), "").unwrap();
        std::os::unix::fs::symlink("dir/a b", place.repo().join("link")).unwrap();
        place.git(&["add", "-A"]);
        place.commit("files", "1700000120 +0000");
        place.git(&["checkout", "-q", "-b", "side", "HEAD~1"]);
        place.commit("side", "1700000050 +0000");
        place.git(&["tag", "-a", "-m", "a tag", "v1"]);
        place.git(&["checkout", "-q", "main"]);
        place.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        place.git(&["branch", "joined"]);
        place
    }

    fn home(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn repo(&self) -> PathBuf {
        self.home().join("repo")
    }

    fn real(&self, at: &Path, args: &[&str], date: &str) -> Output {
        Command::new("/usr/bin/git")
            .args(args)
            .current_dir(at)
            .env_clear()
            .env("HOME", self.home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs(["AUTHOR", "COMMITTER"].into_iter().flat_map(|who| {
                [
                    (format!("GIT_{who}_NAME"), "A"),
                    (format!("GIT_{who}_EMAIL"), "a@example.com"),
                    (format!("GIT_{who}_DATE"), date),
                ]
            }))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        let done = self.real(&self.repo(), args, "1700000200 +0000");
        assert!(done.status.success(), "{args:?} {done:?}");
        String::from_utf8(done.stdout).unwrap().trim().to_owned()
    }

    fn commit(&self, message: &str, date: &str) {
        let args = [
            "commit",
            "-q",
            "--allow-empty",
            "--cleanup=verbatim",
            "-m",
            message,
        ];
        let done = self.real(&self.repo(), &args, date);
        assert!(done.status.success(), "{done:?}");
    }

    fn own(&self, at: &Path, args: &[&str], extra: Option<(&str, &str)>) -> Output {
        self.jutils(at, &[&["git"], args].concat(), extra)
    }

    fn jutils(&self, at: &Path, args: &[&str], extra: Option<(&str, &str)>) -> Output {
        self.command(at, args, extra).output().unwrap()
    }

    fn command(&self, at: &Path, args: &[&str], extra: Option<(&str, &str)>) -> Command {
        let path = self.home().join("Cellar/git/2.99/bin");
        let mut command = Command::new(env!("CARGO_BIN_EXE_jutils"));
        command
            .args(args)
            .current_dir(at)
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", format!("{}:/usr/bin:/bin", path.display()))
            .envs(extra)
            .stdin(Stdio::null());
        command
    }

    #[track_caller]
    fn same(&self, at: &Path, args: &[&str]) {
        let own = self.own(at, args, None);
        assert_eq!(own, self.real(at, args, "1700000200 +0000"), "{args:?}");
        assert!(own.status.success(), "{args:?}");
    }

    #[track_caller]
    fn left_to_git(&self, args: &[&str], extra: Option<(&str, &str)>) {
        let own = self.own(&self.repo(), args, extra);
        assert_eq!(own.stdout, b"started\n", "{args:?} {extra:?}");
        assert_eq!(own.status.code(), Some(77), "{args:?}");
    }

    fn compare(&self) {
        let id = self.git(&["rev-parse", "HEAD~1"]);
        for args in [
            &["log", "--oneline", "-5"][..],
            &["log", "--oneline", "-n", "1"],
            &["log", "--oneline", "-n2", "side"],
            &["log", "-100", "--oneline", "v1"],
            &["log", "-3", "--format=%H%n%h|%s|%%"],
            &["log", "-3", "--pretty=tformat:%s", "joined^2~1"],
            &["log", "-9", "--pretty=%h %ad %s", "--date=short"],
            &["log", "-9", "--format=%as|%cd|%cs|%ad", "--date=short"],
            &["log", "-9", "--format=%ai|%ci|%at|%ct|%ad|%cd"],
            &["log", "-1", "--format=%aI|%cI", "joined~2"],
            &["log", "-9", "--format=%b|%B|"],
            &["--no-pager", "log", "-2", "--oneline", &id],
            &["log", "-2", "--oneline", &id[..9]],
            &["rev-parse", "HEAD"],
            &["rev-parse", "HEAD", "side", "v1", "refs/heads/main"],
            &["rev-parse", "--short", "joined^2"],
            &["rev-parse", "--short=12", "v1"],
            &["rev-parse", &id[..7].to_uppercase()],
            &["rev-parse", "main:dir", "main:dir/binary"],
            &["rev-parse", "--is-inside-work-tree"],
            &["rev-parse", "--show-toplevel"],
            &["branch", "--show-current"],
            &["show", "main:dir/a b"],
            &["show", "main:dir/binary"],
            &["show", "main:empty"],
            &["show", "main:link"],
            &["cat-file", "-e", "main"],
            &["cat-file", "-e", "main:empty"],
            &["cat-file", "-t", "v1"],
            &["cat-file", "-t", "main:dir"],
            &["cat-file", "-p", "main"],
            &["cat-file", "-p", "main:dir/a b"],
            &["cat-file", "blob", "main:dir/binary"],
        ] {
            self.same(&self.repo(), args);
        }
    }
}

#[test]
fn commits_are_read_like_git_loose_packed_and_as_differences() {
    let place = Place::new();
    place.compare();
    place.git(&["repack", "-q", "-a", "-d", "-f", "--depth=10"]);
    place.git(&["pack-refs", "--all"]);
    place.commit("newest", "1700000300 +0000");
    place.compare();
    place.git(&["repack", "-q"]);
    place.git(&["multi-pack-index", "write"]);
    place.compare();
    // From a folder below, with -C and in a second working tree.
    place.same(&place.repo().join("sub"), &["log", "--oneline", "-2"]);
    place.same(
        &place.home(),
        &["-C", "repo", "-C", "sub", "rev-parse", "HEAD"],
    );
    place.git(&["worktree", "add", "-q", "--detach", "../second", "side"]);
    let second = place.home().join("second");
    place.same(&second, &["log", "--oneline", "-3"]);
    place.same(&second, &["rev-parse", "--show-toplevel"]);
    // It stands on a commit, so there is no branch.
    place.same(&second, &["branch", "--show-current"]);
    // A shallow clone ends early.
    let from = format!("file://{}", place.repo().display());
    place.git(&["clone", "-q", "--depth=2", &from, "../cut"]);
    place.same(&place.home().join("cut"), &["log", "--oneline", "-9"]);
}

/// Adds empty commits on a branch of their own. Git keeps fewer than 100 of them as single files.
fn import(place: &Place, branch: &str, count: usize) {
    let commits: String = (0..count)
        .map(|i| {
            let time = 1_700_001_000 + i;
            let text = format!("{branch} {i}");
            let from = format!("commit refs/heads/{branch}\ncommitter A <a@example.com> {time}");
            format!("{from} +0000\ndata {}\n{text}\n", text.len())
        })
        .collect();
    feed(place, &[], &commits);
}

fn feed(place: &Place, options: &[&str], commits: &str) {
    let stream = place.home().join("stream");
    fs::write(&stream, commits).unwrap();
    let done = Command::new("/usr/bin/git")
        .args(options)
        .args(["fast-import", "--quiet"])
        .current_dir(place.repo())
        .stdin(fs::File::open(stream).unwrap())
        .status();
    assert!(done.unwrap().success());
}

/// From 16,384 objects on a short name has 8 letters. Git counts only those in packs.
#[test]
fn single_files_do_not_lengthen_the_short_names() {
    let place = Place::new();
    let args = ["rev-parse", "--short", "HEAD"];
    let letters = |count: usize| {
        place.same(&place.repo(), &args);
        assert_eq!(place.git(&args).len(), count);
    };
    import(&place, "packed", 8_150);
    // The second pack holds the objects of the first one again, and they count twice.
    place.git(&["repack", "-q", "-a"]);
    import(&place, "single", 90);
    let counts = place.git(&["count-objects", "-v"]);
    let count = |name: &str| -> usize {
        let mut lines = counts.lines();
        let count = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(": "));
        count.unwrap().parse().unwrap()
    };
    let packed = count("in-pack");
    assert!(packed < 16_384 && packed + count("count") >= 16_384);
    letters(7);
    import(&place, "more", 200);
    letters(8);
    // With one index for all packs they count once.
    place.git(&["multi-pack-index", "write"]);
    assert_eq!(place.git(&args).len(), 7);
    place.left_to_git(&args, None);
}

#[test]
fn short_names_grow_until_they_are_the_only_ones() {
    let place = Place::new();
    place.git(&["config", "core.abbrev", "4"]);
    // With 700 objects several of them start with the same four letters.
    import(&place, "many", 700);
    let ids = place.git(&["rev-list", "many"]);
    let mut ids: Vec<_> = ids.lines().collect();
    ids.sort_unstable();
    let mut pairs = ids.windows(2);
    let pair = pairs.find(|pair| pair[0][..4] == pair[1][..4]).unwrap();
    let first = (5..).find(|&n| pair[0][..n] != pair[1][..n]).unwrap();
    let compare = || {
        let args = ["log", "--oneline", "-700", "many"];
        place.same(&place.repo(), &args);
        let lines = place.own(&place.repo(), &args, None).stdout;
        let lines = String::from_utf8(lines).unwrap();
        assert!(lines.lines().any(|line| line.find(' ') > Some(4)));
        // Git says that the start of a name has two meanings.
        place.left_to_git(&["rev-parse", &pair[0][..4]], None);
        for id in pair {
            place.same(&place.repo(), &["rev-parse", &id[..first]]);
        }
    };
    compare();
    // The same with a file for each object.
    let folder = place.repo().join(".git/objects/pack");
    let packs = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap());
    let away = place.home().join("away");
    fs::create_dir(&away).unwrap();
    for entry in packs {
        fs::rename(entry.path(), away.join(entry.file_name())).unwrap();
    }
    for entry in fs::read_dir(&away).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|end| end == "pack") {
            let done = Command::new("/usr/bin/git")
                .args(["unpack-objects", "-q"])
                .current_dir(place.repo())
                .stdin(fs::File::open(path).unwrap())
                .status();
            assert!(done.unwrap().success());
        }
    }
    compare();
}

/// Folders without some rights. They get them back also when a test fails, else nobody can remove
/// what it leaves behind.
struct Closed(Vec<PathBuf>);

impl Closed {
    fn new(folders: Vec<PathBuf>, mode: u32) -> Self {
        for folder in &folders {
            fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        }
        Self(folders)
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        for folder in &self.0 {
            let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o755));
        }
    }
}

/// A repository can hold 256 folders of objects, and macOS opens folders one after the other for
/// all programs. A short name needs only the one that holds names like it.
#[test]
fn a_short_name_opens_only_the_folder_that_can_hold_equal_ones() {
    let place = Place::new();
    let objects = place.repo().join(".git/objects");
    let id = place.git(&["rev-parse", "HEAD"]);
    let folders = fs::read_dir(&objects).unwrap();
    let mut folders: Vec<_> = folders.map(|entry| entry.unwrap().path()).collect();
    folders.retain(|path| path.file_name().unwrap().len() == 2 && !path.ends_with(&id[..2]));
    assert!(folders.len() > 5);
    let _closed = Closed::new(folders, 0o000);
    place.same(&place.repo(), &["rev-parse", "--short", "HEAD"]);
    // The parents are in the other folders.
    place.left_to_git(&["log", "--oneline", "-1"], None);
}

/// Each of these can change the answer, the messages or the exit code.
#[test]
fn everything_unusual_is_left_to_git() {
    let place = Place::new();
    for args in [
        &["log", "--oneline"][..],
        &["log", "--oneline", "-5", "--all"],
        &["log", "--oneline", "-5", "--", "sub"],
        &["log", "--oneline", "-5", "sub"],
        &["log", "--oneline", "-5", "none"],
        &["log", "--oneline", "-5", "side..main"],
        &["log", "--oneline", "-5", "HEAD~9"],
        &["log", "-5"],
        &["log", "-5", "--format=%an"],
        &["log", "-5", "--format=%ar"],
        // It depends on the version of Git how it writes this zone.
        &["log", "-1", "--format=%aI"],
        &["log", "-5", "--format=%cd", "--date=iso"],
        &["log", "-5", "--format=%h", "--oneline"],
        &["log", "-5", "--format=short"],
        &["log", "-5", "--format=format:%h"],
        &["rev-parse", "HEAD@{0}"],
        &["rev-parse", "config"],
        &["rev-parse", "--show-prefix"],
        &["rev-parse", "--short", "HEAD", "side"],
        &["rev-parse"],
        &["rev-parse", "main:none"],
        &["rev-parse", "main:./empty"],
        &["show", "main"],
        &["show", "main:dir"],
        &["show", "main:dir/none"],
        &["show", "main:dir/a"],
        &["show", "main:empty/none"],
        &["show", ":empty"],
        &["show", "main:empty", "main:link"],
        &["cat-file", "-e", "none"],
        &["cat-file", "-p", "main:dir"],
        &["cat-file", "-s", "main"],
        &["cat-file", "blob", "main"],
        &["branch"],
        &["branch", "--show-current", "x"],
        &["status"],
        &["-c", "log.decorate=full", "log", "--oneline", "-5"],
    ] {
        place.left_to_git(args, None);
    }
    let log = ["log", "--oneline", "-5"];
    for extra in [("GIT_DIR", ".git"), ("GIT_TRACE", "0"), ("GIT_NEW", "1")] {
        place.left_to_git(&log, Some(extra));
    }
    assert!(place.own(&place.repo(), &log, None).status.success());
    // A setting of the repository, the user or the machine.
    let config = place.repo().join(".git/config");
    let usual = fs::read_to_string(&config).unwrap();
    for (key, value) in [
        ("log.decorate", "full"),
        ("color.ui", "always"),
        ("format.pretty", "%an"),
        ("include.path", "other"),
        ("extensions.partialClone", "origin"),
        ("core.abbrev", "no"),
        ("diff.textconv", "cat"),
        ("extensions.worktreeConfig", "no"),
    ] {
        for file in [&config, &place.home().join(".gitconfig")] {
            let mut text = fs::read_to_string(file).unwrap_or_default();
            let (section, name) = key.split_once(".").unwrap();
            text += &format!("[{section}]\n\t{name} = {value}\n");
            fs::write(file, text).unwrap();
            place.left_to_git(&log, None);
            let before = if *file == config { &usual[..] } else { "" };
            fs::write(file, before).unwrap();
        }
    }
    let machine = place.home().join("etc/gitconfig");
    fs::create_dir(place.home().join("etc")).unwrap();
    fs::write(&machine, "[log]\ndecorate = full\n").unwrap();
    place.left_to_git(&log, None);
    fs::remove_file(machine).unwrap();
    assert!(place.own(&place.repo(), &log, None).status.success());
    // Two meanings, replaced history and objects of another repository.
    place.git(&["tag", "side", "HEAD~1"]);
    place.left_to_git(&["log", "--oneline", "-5", "side"], None);
    // A branch with the short name of a commit. Git warns about that.
    let short = &place.git(&["rev-parse", "HEAD"])[..7];
    place.git(&["branch", short]);
    place.left_to_git(&["log", "--oneline", "-5", short], None);
    place.left_to_git(&["rev-parse", short], None);
    let other = place.repo().join(".git/objects/info/alternates");
    fs::write(&other, "/none\n").unwrap();
    place.left_to_git(&log, None);
    fs::remove_file(other).unwrap();
    assert!(place.own(&place.repo(), &log, None).status.success());
    place.git(&["replace", "HEAD", "HEAD~1"]);
    place.left_to_git(&log, None);
}

/// Settings whose words mean something else to Git than at first sight.
#[test]
fn rare_settings_mean_the_same_as_in_git() {
    let place = Place::new();
    let repo = place.repo();
    let config = repo.join(".git/config");
    let usual = fs::read_to_string(&config).unwrap();
    let short = ["rev-parse", "--short", "HEAD"];
    for lines in [
        "[core]\nabbrev = 010",
        "[core]\nabbrev = 0x9",
        "[core \"x\"]\nabbrev = 9",
        "[user]\nname = \"a",
        "[user]\nname = a\\x",
    ] {
        fs::write(&config, format!("{usual}{lines}\n")).unwrap();
        place.left_to_git(&short, None);
    }
    // Quotes, escapes and comments that are complete.
    fs::write(
        &config,
        format!("{usual}[user]\nname = \"a \\\" b\" c ; it's \"\n"),
    )
    .unwrap();
    place.same(&repo, &short);
    fs::write(&config, usual).unwrap();
    // Git opens it from the top folder.
    fs::write(repo.join("own"), "[core]\nabbrev = 12\n").unwrap();
    fs::create_dir(repo.join("home")).unwrap();
    fs::copy(repo.join("own"), repo.join("home/.gitconfig")).unwrap();
    place.left_to_git(&short, Some(("GIT_CONFIG_GLOBAL", "own")));
    place.left_to_git(&short, Some(("XDG_CONFIG_HOME", "own")));
    place.left_to_git(&short, Some(("HOME", "home")));
    place.same(&repo, &short);
    // A folder that Git cannot open makes no repository.
    let closed = Closed::new(vec![repo.join(".git/objects")], 0o600);
    place.left_to_git(&["branch", "--show-current"], None);
    drop(closed);
    place.same(&repo, &["branch", "--show-current"]);
}

/// The first stage of a batch, alone and in front of filters that stop early.
/// Git lifts a block of SIGPIPE and takes its default, whatever the caller has set.
#[test]
fn a_closed_pipe_ends_a_read_as_it_ends_git() {
    use std::os::unix::process::CommandExt as _;
    let place = Place::empty();
    changes(&place);
    for how in ["default", "ignored", "blocked"] {
        let run = |program: &str, args: &[&str]| {
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            let mut cmd = Command::new(program);
            cmd.args(args);
            cmd.current_dir(place.repo()).stdout(writer);
            // SAFETY: these functions may be called there.
            unsafe {
                cmd.pre_exec(move || {
                    if how == "ignored" {
                        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                    } else if how == "blocked" {
                        let pipe = 1 << (libc::SIGPIPE - 1);
                        libc::pthread_sigmask(libc::SIG_BLOCK, &pipe, std::ptr::null_mut());
                    }
                    Ok(())
                });
            }
            let done = cmd.output().unwrap();
            (done.status, String::from_utf8(done.stderr).unwrap())
        };
        // A search writes the commits itself, or passes on what Git writes.
        for args in [
            &["rev-parse", "HEAD"][..],
            &["log", "--oneline", "-Sline 5"],
            &["log", "--stat", "-Sline 5"],
        ] {
            let want = run("/usr/bin/git", args);
            assert!(want.0.code().is_none(), "{want:?}");
            let own = [&["git"], args].concat();
            assert_eq!(
                run(env!("CARGO_BIN_EXE_jutils"), &own),
                want,
                "{how} {args:?}"
            );
        }
    }
}

#[test]
fn a_batch_reads_commits_and_files_without_git() {
    let place = Place::new();
    let long: String = (0..40_000).map(|i| format!("line {i}\n")).collect();
    fs::write(place.repo().join("long"), &long).unwrap();
    place.git(&["add", "-A"]);
    place.commit("long", "1700000400 +0000");
    let run = |args: &str| {
        let args: Vec<_> = args.split(' ').collect();
        let done = place.jutils(&place.repo(), &args, None);
        let err = String::from_utf8(done.stderr).unwrap();
        (
            done.status.code(),
            String::from_utf8(done.stdout).unwrap(),
            err,
        )
    };
    let whole = |text: &str| (Some(0), text.to_owned(), String::new());
    assert_eq!(run("batch git show main:long"), whole(&long));
    let head = place.git(&["rev-parse", "HEAD"]);
    let got = run("batch git log -1 --format=%s ::: git rev-parse HEAD");
    assert_eq!(got, whole(&format!("long\n{head}\n")));
    assert_eq!(
        run("batch git show main:long :: head -n 1"),
        whole("line 0\n")
    );
    let got = run("batch git show main:long :: grep -F 9999 :: tail -n 1");
    assert_eq!(got, whole("line 39999\n"));
    assert_eq!(run("batch git show main:empty :: wc -l").1.trim(), "0");
    // What a batch does not allow stays out of reach.
    for args in ["branch --show-current", "cat-file -p main:empty"] {
        let (code, out, err) = run(&format!("batch git {args}"));
        assert_eq!((code, &out[..]), (Some(2), ""), "{args}");
        assert!(err.contains("unavailable"), "{err}");
    }
    // All other forms still start Git.
    assert_eq!(run("batch git log -1").1, "started\n");
}

/// Broken data must neither end the program nor give a wrong answer.
#[test]
fn damaged_files_are_left_to_git() {
    let place = Place::new();
    place.git(&["repack", "-q", "-a", "-d", "-f"]);
    let log = ["log", "--oneline", "-5"];
    let whole = place.own(&place.repo(), &log, None);
    assert!(whole.status.success());
    let mut files: Vec<_> = fs::read_dir(place.repo().join(".git/objects/pack"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "idx" || e == "pack"))
        .collect();
    assert_eq!(files.len(), 2);
    files.push(place.repo().join(".git/HEAD"));
    for file in files {
        let good = fs::read(&file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        for (start, len) in [(0, 8), (12, 30), (good.len() / 2, 40), (0, good.len())] {
            let mut bad = good.clone();
            for byte in bad.iter_mut().skip(start).take(len) {
                *byte ^= 0xff;
            }
            for data in [&bad[..], &good[..start]] {
                fs::write(&file, data).unwrap();
                let got = place.own(&place.repo(), &log, None);
                match got.status.code() {
                    Some(77) => {}
                    // Damage in a part that this answer does not need.
                    Some(0) => assert_eq!(got, whole, "{file:?} {start}"),
                    _ => panic!("{file:?} {start} {got:?}"),
                }
            }
        }
        // A pack and its index that do not belong together.
        if file.extension().is_some() {
            fs::write(&file, [&good[..], b"x"].concat()).unwrap();
            place.left_to_git(&log, None);
        }
        fs::write(&file, &good).unwrap();
    }
}

/// More digits than a name has. The first one of them ended the program.
#[test]
fn a_name_with_too_many_digits_is_left_to_git() {
    let place = Place::small();
    let id = place.git(&["rev-parse", "HEAD"]);
    for more in ["0", "f", "0~1", &id] {
        let word = format!("{id}{more}");
        for args in [
            &["rev-parse", &word][..],
            &["log", "--oneline", "-1", &word],
            &["cat-file", "-p", &word],
        ] {
            place.left_to_git(args, None);
        }
    }
    place.left_to_git(&["show", &format!("{id}0:a.txt")], None);
    for len in [2, 3] {
        place.left_to_git(&["rev-parse", &id[..len]], None);
    }
    for word in [&id[..39], &id, &format!("{id}~1"), &format!("{id}:a.txt")] {
        place.same(&place.repo(), &["rev-parse", word]);
    }
}

/// An object as a pack holds it. `from` says where a difference starts.
fn packed(kind: u8, from: &[u8], data: &[u8]) -> Vec<u8> {
    let size = data.len();
    let start = [
        0x80 | kind << 4 | (size & 15) as u8,
        0x80 | (size >> 4) as u8,
        (size >> 11) as u8,
    ];
    // One block of zlib that is not compressed, and the sum of its bytes.
    let len = u16::try_from(size).unwrap();
    let (mut a, mut b) = (1, 0);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    [
        &start[..],
        from,
        b"\x78\x01\x01",
        &len.to_le_bytes(),
        &(!len).to_le_bytes(),
        data,
        &(b << 16 | a).to_be_bytes(),
    ]
    .concat()
}

/// `git index-pack` takes such a pack. It ended the program.
#[test]
fn an_object_twice_in_one_pack_has_the_short_name_of_git() {
    unsafe extern "C" {
        fn CC_SHA1(data: *const u8, length: u32, digest: *mut u8) -> *mut u8;
    }
    let place = Place::empty();
    place.commit("one", "1700000000 +0000");
    let commit = place.real(&place.repo(), &["cat-file", "commit", "HEAD"], "");
    let commit = packed(1, &[], &commit.stdout);
    let mut pack = [b"PACK\0\0\0\x02\0\0\0\x02", &commit[..], &commit].concat();
    let mut sum = [0; 20];
    // SAFETY: the input is alive, and the result has 20 bytes.
    unsafe { CC_SHA1(pack.as_ptr(), pack.len() as u32, sum.as_mut_ptr()) };
    pack.extend(sum);
    fs::write(place.repo().join(".git/objects/pack/pack-1.pack"), pack).unwrap();
    place.git(&["index-pack", ".git/objects/pack/pack-1.pack"]);
    assert!(place.git(&["count-objects", "-v"]).contains("in-pack: 2\n"));
    place.same(&place.repo(), &["log", "--oneline", "-1"]);
    place.same(&place.repo(), &["rev-parse", "--short", "HEAD"]);
}

/// Git ends with an error at each of these or reads it in another way.
#[test]
fn what_git_does_not_accept_is_left_to_it() {
    let place = Place::small();
    let git = place.repo().join(".git");
    let show = ["show", "HEAD:a.txt"];
    let with = |path: &Path, change: &dyn Fn(&mut Vec<u8>)| {
        println!("{}", path.display());
        let old = fs::read(path).ok();
        let mut data = old.clone().unwrap_or_default();
        change(&mut data);
        if old.is_some() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        fs::write(path, data).unwrap();
        place.left_to_git(&show, None);
        match old {
            Some(old) => fs::write(path, old).unwrap(),
            None => fs::remove_file(path).unwrap(),
        }
        place.same(&place.repo(), &show);
    };
    // A space behind the name of a section, a shared folder without a name, an empty line in the
    // list of a shallow clone, more than an object.
    with(&git.join("config"), &|text| text.extend(b"[user ]\n"));
    with(&git.join("commondir"), &|_| {});
    with(&git.join("shallow"), &|list| list.push(b'\n'));
    let id = place.git(&["rev-parse", "HEAD"]);
    let commit = git.join("objects").join(&id[..2]).join(&id[2..]);
    with(&commit, &|data| data.push(b'x'));
    // The branch as a symbolic link, from `core.preferSymlinkRefs` or to any other place.
    let head = git.join("HEAD");
    let target = git.join("refs/heads/main");
    for target in [Path::new("refs/heads/main"), &target] {
        fs::remove_file(&head).unwrap();
        std::os::unix::fs::symlink(target, &head).unwrap();
        place.left_to_git(&["branch", "--show-current"], None);
        place.left_to_git(&["rev-parse", "main"], None);
    }
    fs::remove_file(&head).unwrap();
    fs::write(&head, "ref: refs/heads/main\n").unwrap();
    // Another number of objects in a pack than in its index, and an index that is too long for its
    // four objects. Git knows a table of 8 bytes for each but the first.
    place.git(&["repack", "-adq"]);
    let file = |end: &str| {
        let files = fs::read_dir(git.join("objects/pack")).unwrap();
        let mut files = files.map(|entry| entry.unwrap().path());
        files
            .find(|path| path.extension().is_some_and(|e| e == end))
            .unwrap()
    };
    with(&file("pack"), &|data| data[11] = 9);
    let index = file("idx");
    let longer = |more: usize| {
        move |data: &mut Vec<u8>| {
            let sums = data.len() - 40;
            data.splice(sums..sums, vec![0; more]);
        }
    };
    with(&index, &longer(100));
    with(&index, &longer(4 * 8));
    let mut data = fs::read(&index).unwrap();
    longer(3 * 8)(&mut data);
    fs::write(&index, data).unwrap();
    place.same(&place.repo(), &show);
}

/// Numbers in a pack that no Git writes. They must not end the program or take all its memory.
#[test]
fn a_pack_made_on_purpose_is_left_to_git() {
    let place = Place::small();
    let folder = place.repo().join(".git/objects/pack");
    let id = place.git(&["rev-parse", "HEAD"]);
    let bytes = |id: &str| -> Vec<u8> {
        let pairs = (0..40).step_by(2).map(|at| &id[at..at + 2]);
        pairs
            .map(|pair| u8::from_str_radix(pair, 16).unwrap())
            .collect()
    };
    let first = bytes(&id)[0];
    let start = |count: u32| {
        let ends = (0..=255).flat_map(|byte| if byte < first { 0 } else { count }.to_be_bytes());
        [b"\xfftOc\0\0\0\x02".to_vec(), ends.collect()].concat()
    };
    // The commit in a pack of its own. Its checksums are wrong, but Git too only compares them with
    // each other.
    let forge = |before: &[u8], object: &[u8]| {
        let at = 12 + before.len() as u32;
        let index = [
            &start(1)[..],
            &bytes(&id),
            &[0; 4],
            &at.to_be_bytes(),
            &[0; 40],
        ];
        let pack = [b"PACK\0\0\0\x02\0\0\0\x01", before, object, &[0; 20]];
        fs::write(folder.join("pack-1.idx"), index.concat()).unwrap();
        fs::write(folder.join("pack-1.pack"), pack.concat()).unwrap();
    };
    let log = ["log", "--format=%s", "-1"];
    let text = place
        .real(&place.repo(), &["cat-file", "commit", "HEAD"], "")
        .stdout;
    let mut whole = vec![1, 0x80 | text.len() as u8, (text.len() >> 7) as u8];
    for part in text.chunks(127) {
        whole.push(part.len() as u8);
        whole.extend(part);
    }
    // First a good one: it starts with the object before it.
    let before = packed(1, &[], b"x");
    let back = before.len() as u8;
    forge(&before, &packed(6, &[back], &whole));
    place.same(&place.repo(), &log);
    // The same distance after the largest number.
    let far = [&[0x80][..], &[0xfe; 8], &[0xff, back]].concat();
    forge(&before, &packed(6, &far, &whole));
    place.left_to_git(&log, None);
    // Small steps that ask for a large text again and again, more than the object may hold.
    let mut steps = vec![0x80, 125, 10];
    steps.extend([0xb0, 0x80, 0x3e].repeat(20_000));
    let large = packed(1, &[], &[b'x'; 16_000]);
    forge(&large, &packed(6, &[0xfc, 14], &steps));
    place.left_to_git(&log, None);
    // A batch starts Git beside itself, so its memory is known in the end. The other programs of these
    // tests stay far below.
    let args = ["batch", "git", "log", "--format=%s", "-1"];
    place.jutils(&place.repo(), &args, None);
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: the call fills the memory.
    let largest = unsafe {
        assert_eq!(
            libc::getrusage(libc::RUSAGE_CHILDREN, usage.as_mut_ptr()),
            0
        );
        usage.assume_init().ru_maxrss
    };
    assert!(largest < 100 << 20, "{largest} bytes");
    // A list of names that is larger than any memory could be.
    let index = fs::File::create(folder.join("pack-1.idx")).unwrap();
    std::io::Write::write_all(&mut &index, &start(500_000)).unwrap();
    index.set_len(8 + 1024 + 500_000 * 28 + 40).unwrap();
    place.left_to_git(&["rev-parse", "--short", "HEAD"], None);
    // A place behind the end of all numbers in the index of several packs.
    forge(&before, &packed(6, &[back], &whole));
    let joined = [b"MIDX\x01\x01\x01\0\0\0\0\0OIDF".to_vec(), vec![0xff; 8]].concat();
    fs::write(folder.join("multi-pack-index"), joined).unwrap();
    place.left_to_git(&["rev-parse", "--short", "HEAD"], None);
}

/// Changes, a merge that takes one side, one that has both, moved lines and files, a link instead of a
/// file, bytes that are no text and a file without a last line end.
fn changes(place: &Place) {
    let mut stream = String::new();
    let mut commit = |mark: usize, from: &[usize], time: usize, files: &[(&str, &str, &str)]| {
        let who = format!("committer A <a@example.com> {} +0000", 1_700_000_000 + time);
        stream += &format!("commit refs/heads/main\nmark :{mark}\n{who}\ndata 1\nc\n");
        for (i, from) in from.iter().enumerate() {
            stream += &format!("{} :{from}\n", ["from", "merge"][i]);
        }
        for (mode, name, text) in files {
            stream += &match *mode {
                "" => format!("D {name}\n"),
                mode => format!("M {mode} inline {name}\ndata {}\n{text}\n", text.len()),
            };
        }
    };
    const FILE: &str = "100644";
    let first = [
        (FILE, "src/a.c", "one\nword\ntwo\n"),
        (FILE, "src/deep/b.c", "word word\n"),
        (FILE, "note.txt", "caf\u{e9} au lait\nend"),
    ];
    commit(1, &[], 0, &first);
    commit(2, &[1], 60, &[(FILE, "src/a.c", "one\nword\nword\ntwo\n")]);
    // The same count, so only -G can see it.
    let moved = "one\ntwo\nword\nword\n";
    commit(3, &[2], 60, &[(FILE, "src/a.c", moved)]);
    commit(
        4,
        &[3],
        120,
        &[("", "src/a.c", ""), (FILE, "src/c.c", moved)],
    );
    let less = [
        (FILE, "src/deep/b.c", "word\n"),
        (FILE, "bytes", "\0word\n"),
    ];
    commit(5, &[4], 180, &less);
    let words = [(FILE, "note.txt", "caf\u{e9} au lait\nend word")];
    commit(6, &[4], 150, &words);
    commit(7, &[6, 5], 200, &less);
    commit(8, &[6], 400, &[(FILE, "src/deep/b.c", "gone\n")]);
    commit(9, &[7, 8], 420, &[]);
    commit(10, &[9], 500, &[("120000", "note.txt", "word")]);
    for i in 11..61 {
        let text = format!("{}line {i}\n", "same\n".repeat(40));
        commit(i, &[i - 1], 500 + i, &[(FILE, "src/n.c", &text)]);
    }
    // Each object in a file of its own.
    feed(place, &["-c", "fastimport.unpackLimit=9999"], &stream);
    place.git(&["reset", "-q", "--hard"]);
}

/// A history of its own, the oldest commit first. With `w` a word comes or goes. With `W` a
/// submodule changes too, so that only Git knows it is a hit, and `+` is such a commit without the
/// word. `x` is one with another file, and `m` brings as much text as a search reads before it
/// starts a Git for some of the commits.
fn more(place: &Place, marks: &str) {
    let (mut stream, mut word) = (String::new(), "none");
    let large = "\0".repeat(6 << 20);
    for (i, mark) in marks.char_indices() {
        if "wW".contains(mark) {
            word = if word == "none" { "word" } else { "none" };
        }
        let time = 1_700_000_000 + i;
        stream += "commit refs/heads/main\n";
        stream += &format!("committer A <a@example.com> {time} +0000\ndata 3\n{i:03}\n");
        stream += &match mark {
            'x' => format!("M 100644 inline other\ndata 3\n{i:03}\n"),
            'm' => format!("M 100644 inline much\ndata {}\n{large}\n", large.len()),
            _ => format!("M 100644 inline n\ndata 8\n{word}\n{i:03}\n"),
        };
        if "W+".contains(mark) {
            stream += &format!("M 160000 {:040x} sub\n", i + 1);
        }
    }
    // Each object in a file of its own.
    feed(place, &["-c", "fastimport.unpackLimit=9999"], &stream);
}

/// What the Git on PATH does.
fn acts(place: &Place, text: &str) {
    let git = place.home().join("Cellar/git/2.99/bin/git");
    fs::write(git, format!("#!/bin/sh\n{text}\n")).unwrap();
}

/// It notes its arguments and answers. Beside notes named `late` it says nothing before it gets
/// the commits that were found.
fn noted(place: &Place) {
    let late = "*late*--no-walk*) ;; *late*) exec perl -e 'sleep 20; exit 9' ;;";
    let text = format!("echo \"$*\" >>\"$NOTES\"\ncase \"$NOTES $*\" in {late} esac");
    let text = text + "\nexec /usr/bin/git \"$@\"";
    acts(place, &text);
}

/// How many commits each Git got.
fn ids(calls: &str) -> Vec<usize> {
    let ids = |call: &str| {
        call.split_whitespace()
            .filter(|word| word.len() == 40)
            .count()
    };
    calls.lines().map(ids).collect()
}

/// The calls that this command gave to Git. The answer must be the one of Git.
#[track_caller]
fn asked(place: &Place, args: &[&str]) -> String {
    calls(place, args, "notes")
}

/// The same for what only Git can write. The Git that gets the call as it is finds nothing here, so
/// this returns only the other one.
#[track_caller]
fn raced(place: &Place, args: &[&str]) -> String {
    let (calls, whole) = (calls(place, args, "late"), args.join(" "));
    calls.lines().filter(|call| *call != whole).collect()
}

#[track_caller]
fn calls(place: &Place, args: &[&str], name: &str) -> String {
    let notes = tempfile::Builder::new()
        .prefix(name)
        .tempfile_in(place.home())
        .unwrap();
    let extra = Some(("NOTES", notes.path().to_str().unwrap()));
    let own = place.own(&place.repo(), args, extra);
    assert_eq!(own, place.real(&place.repo(), args, ""), "{args:?}");
    fs::read_to_string(notes).unwrap()
}

#[test]
fn a_search_in_the_history_gives_git_only_the_commits_that_can_be_meant() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    noted(&place);
    let check = |(args, count): (&[&str], usize)| {
        let calls = raced(&place, args);
        // Without such a commit there is no other Git.
        let want: &[usize] = if count > 0 { &[count] } else { &[] };
        assert_eq!(ids(&calls), want, "{args:?} {calls}");
        // Behind the last word a count makes Git go on from there, some versions with other ones.
        let good = calls.contains(" -Sword -1 --no-walk=unsorted ");
        assert!(good || !args.contains(&"-1"), "{args:?} {calls}");
    };
    // How many commits Git still has to look at.
    let compare = || {
        std::thread::scope(|scope| {
            for call in [
                (&["log", "-Sword"][..], 5),
                (&["log", "--format=%h %p", "-S", "word", "--", "src"], 3),
                (&["log", "--stat", "-Sword", "--", "src/"], 3),
                (&["log", "-p", "-Gword", "--", "src/a.c"], 4),
                (&["log", "--oneline", "-s", "-G^wo+rd$", "--", "*.c"], 4),
                (&["log", "--reverse", "--name-only", "-Sword"], 5),
                (
                    &["log", "--reverse", "--reverse", "--format=%an", "-Sword"],
                    5,
                ),
                (&["log", "-1", "--raw", "-Sword", "--", "src/deep"], 1),
                (&["log", "-Scaf\u{e9}", "--", "note.txt"], 2),
                (&["log", "-Sword", "HEAD~50", "--", "note.txt"], 1),
                (&["log", "-Sword", "--", "byte*"], 1),
                (&["log", "-Sline 1", "--", "src/n*"], 2),
                (&["log", "-Snowhere"], 0),
                (&["log", "-Gno(where|w)|nobody", "--", "src"], 0),
                (&["-C", "src", "log", "-Sgone", "--", "deep"], 0),
            ] {
                scope.spawn(move || check(call));
            }
        });
    };
    compare();
    place.git(&["repack", "-q", "-a", "-d", "-f", "--depth=20"]);
    place.git(&["commit-graph", "write", "--reachable"]);
    compare();
    // A list of commits in two files, and a newer commit that is in none of them.
    place.git(&["checkout", "-q", "--detach"]);
    for (end, split) in [
        ("HEAD~6", "--split=replace"),
        ("HEAD~1", "--split=no-merge"),
    ] {
        place.git(&["branch", "-q", "-f", "main", end]);
        place.git(&["commit-graph", "write", "--reachable", split]);
    }
    let chain = place
        .repo()
        .join(".git/objects/info/commit-graphs/commit-graph-chain");
    assert_eq!(fs::read_to_string(chain).unwrap().lines().count(), 2);
    compare();
    // Some build servers name a tag after its commit, and Git warns about such a name.
    let args = ["log", "--stat", "-Sword", "--", "src/"];
    let calls = raced(&place, &args);
    let id = calls
        .split_whitespace()
        .find(|word| word.len() == 40)
        .unwrap();
    place.git(&["update-ref", &format!("refs/tags/{id}"), "HEAD"]);
    raced(&place, &args);
    // The state of a submodule is a text of its own, even when a file here has its name. And two
    // sides of a merge have equal dates, so Git writes the first parent first.
    let id = |file| place.git(&["rev-parse", &format!("HEAD:{file}")]);
    let (one, two) = (id("note.txt"), id("src/c.c"));
    let mut stream = String::new();
    for (mark, from, change) in [
        (
            1,
            "",
            format!("M 160000 {one} sub\nM 100644 inline old\ndata 4\nword\n"),
        ),
        (2, "from :1\n", format!("M 160000 {two} sub\n")),
        (
            3,
            "from :1\n",
            "M 100644 inline tie\ndata 4\ntie\n".to_owned(),
        ),
        (4, "from :3\nmerge :2\n", String::new()),
    ] {
        stream += &format!("commit refs/heads/more\nmark :{mark}\n");
        stream += "committer A <a@example.com> 1700000000 +0000\ndata 1\nc\n";
        stream += &format!("{from}{change}\n");
    }
    feed(&place, &[], &stream);
    for (word, count) in [
        (format!("-S{}", &two[..9]), 2),
        (format!("-G{}|tie", &two[..9]), 3),
    ] {
        let calls = raced(&place, &["log", &word, "more"]);
        assert_eq!(ids(&calls), [count], "{calls}");
    }
    // The file of that name has the word more often, but the submodule does not.
    let calls = raced(&place, &["log", "-1", "-Sword", "more"]);
    assert_eq!(ids(&calls), [2], "{calls}");
}

/// Certain commits need no Git, and of the others it only says which are hits. All of them come in
/// their order, and a count takes both kinds.
#[test]
fn a_search_in_the_history_writes_known_forms_itself() {
    let place = Place::empty();
    place.fake();
    more(&place, "wW+w+Ww.");
    noted(&place);
    let check = |(args, want): (&[&str], &[usize])| {
        let calls = asked(&place, args);
        assert_eq!(ids(&calls), want, "{args:?} {calls}");
    };
    std::thread::scope(|scope| {
        for call in [
            (&["log", "--oneline", "-Sword"][..], &[4][..]),
            // Without an index nobody knows if a rule makes a file binary.
            (
                &["log", "--format=%h %ad %s", "--date=short", "-Gword"],
                &[7],
            ),
            (&["log", "--reverse", "--pretty=%as%n%B|%b", "-Sword"], &[4]),
            (&["log", "-1", "--format=%cd", "-Sword"], &[]),
            // Git knows the second hit, and that the next commit is none.
            (&["log", "-2", "--format=%s", "-Sword"], &[2]),
            (&["log", "-3", "--format=%s", "-Sword"], &[4]),
            (&["log", "-9", "--format=%H", "-Sword"], &[4]),
        ] {
            scope.spawn(move || check(call));
        }
    });
    // Beside a long variable there is no room for the names of commits. The first one is written.
    let args = ["log", "--oneline", "-Sword"];
    let notes = place.home().join("notes");
    let extra = Some(("NOTES", notes.to_str().unwrap()));
    let mut own = place.command(&place.repo(), &[&["git"], &args[..]].concat(), extra);
    own.env("LONG", "x".repeat(512 << 10));
    assert_eq!(own.output().unwrap(), place.real(&place.repo(), &args, ""));
    let calls = fs::read_to_string(&notes).unwrap();
    assert!(
        calls.contains(" --skip=2 --oneline ") && ids(&calls) == [1],
        "{calls}"
    );
    // When Git ends with an error another one goes on, and says it when it is one for it too.
    let look = "echo \"$*\" >>\"$NOTES\"\ncase \"$*\" in *--format=%H*)";
    let bad = "/usr/bin/git \"$@\" | head -1; echo bad >&2; exit 7 ;; esac";
    acts(&place, &format!("{look} {bad}\nexec /usr/bin/git \"$@\""));
    for (args, want) in [
        (&["log", "--oneline", "-Sword"][..], " --skip=2 --oneline "),
        (
            &["log", "-3", "--format=%s", "-Sword"],
            " --skip=2 -2 --format=%s ",
        ),
        (
            &["log", "--reverse", "--format=%s", "-Sword"],
            "\nlog --reverse --format=%s -Sword\n",
        ),
    ] {
        let calls = asked(&place, args);
        assert!(
            calls.contains(want) && calls.lines().count() == 2,
            "{calls}"
        );
    }
    // Its other messages are for the caller.
    acts(&place, "echo note >&2\nexec /usr/bin/git \"$@\"");
    let own = place.own(&place.repo(), &args, None);
    assert_eq!(String::from_utf8(own.stderr).unwrap(), "note\n");
    assert_eq!(
        String::from_utf8(own.stdout).unwrap().trim_end(),
        place.git(&args)
    );
}

/// The first hits can be all that is wanted, with a count and for somebody who reads from a pipe.
/// So they come before anybody looks at the old commits. There a folder is missing.
#[test]
fn the_first_hits_in_the_history_come_before_the_old_commits_are_read() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    noted(&place);
    let id = place.git(&["rev-parse", "HEAD~45:src"]);
    let path = place
        .repo()
        .join(".git/objects")
        .join(&id[..2])
        .join(&id[2..]);
    fs::remove_file(path).unwrap();
    assert_eq!(asked(&place, &["log", "-1", "--oneline", "-Sline 60"]), "");
    let calls = raced(&place, &["log", "-1", "--stat", "-Sline 60"]);
    assert_eq!(ids(&calls), [1], "{calls}");
    // Two commits are written, and Git says then what is missing.
    let calls = asked(&place, &["log", "--format=%h", "-Sline 5"]);
    assert!(
        calls.contains(" --skip=11 --format=%h ") && ids(&calls) == [1],
        "{calls}"
    );
    // A new file and one that is gone are certain hits, but not both in one commit: they could be
    // the same one with another name and other lines.
    let mut stream = String::new();
    let new = |name, data| format!("M 100644 inline {name}\ndata {data}\n");
    let first = format!("from refs/heads/main^0\n{}", new("a", "6\nfresh"));
    for change in [
        first,
        format!("D a\n{}", new("b", "7\nfresh!")),
        "D b".to_owned(),
    ] {
        let who = "committer A <a@example.com> 1700000999 +0000";
        stream += &format!("commit refs/heads/fresh\n{who}\ndata 1\nc\n{change}\n");
    }
    feed(&place, &[], &stream);
    for (start, want) in [("fresh", &[][..]), ("fresh~1", &[1]), ("fresh~2", &[])] {
        let calls = asked(&place, &["log", "-1", "--oneline", "-Sfresh", start]);
        assert_eq!(ids(&calls), want, "{calls}");
    }
}

/// When most of the newest commits are uncertain, Git goes on behind the ones that are written. It
/// counts a merge, but no commit without a change in the paths. With a wrong number a hit would be
/// missing or come twice.
#[test]
fn git_goes_on_exactly_behind_the_first_part_of_a_search_in_the_history() {
    let place = Place::empty();
    place.fake();
    // With the merge the twelfth commit is a hit, and so is the next one.
    more(&place, &("W+".repeat(20) + "WW+W+W+W+xwm"));
    let who = "committer A <a@example.com> 1700000950 +0000";
    let from = "from refs/heads/main^0\nmerge refs/heads/main~3\n";
    feed(
        &place,
        &[],
        &format!("commit refs/heads/top\n{who}\ndata 1\nc\n{from}\n"),
    );
    noted(&place);
    for (paths, skip) in [(&[][..], 12), (&["--", "n", "sub", "much"], 10)] {
        let calls = asked(
            &place,
            &[&["log", "--oneline", "-Sword", "top"], paths].concat(),
        );
        assert_eq!(ids(&calls), [8, 1], "{calls}");
        assert!(calls.contains(&format!(" --skip={skip} ")), "{calls}");
    }
}

#[test]
fn an_unusual_search_in_the_history_goes_to_git_as_it_is() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    noted(&place);
    let whole = |args: &[&str]| assert_eq!(asked(&place, args), args.join(" ") + "\n");
    std::thread::scope(|scope| {
        for args in [
            &["log", "--oneline", "-Sword", "--all"][..],
            &["log", "--oneline", "-Sword", "HEAD~3..HEAD"],
            &["log", "--oneline", "-Swor.", "--pickaxe-regex"],
            &["log", "--oneline", "-Sword", "--follow", "--", "src/c.c"],
            &["log", "--oneline", "-Sword", "--first-parent"],
            &["log", "--oneline", "-Sword", "-m"],
            &["log", "--format=%S", "-Sword", "HEAD"],
            &["log", "--oneline", "-G[[:alpha:]]ord"],
            &["log", "--oneline", "-Sword", "--", ":(top)src"],
            &["log", "--oneline", "-Sword", "--", "src/../src"],
            &["log", "--oneline", "-Sword", "--", ""],
            &["log", "--oneline", "-Sword", "--", "s?c"],
            // Git says what is wrong, although it finds nothing.
            &["log", "-Snowhere", "--date=bogus"],
            &["log", "-Snowhere", "--format=x"],
            &["log", "-Snowhere", "--color=x"],
            &["log", "-Snowhere", "--name-only", "--name-status"],
            &["log", "-Snowhere", "-99999999999"],
            // Git is soon through the history of small files.
            &["log", "--oneline", "-Sword", "--", "src/c.c", "bytes"],
            // A file and a word that means nothing.
            &["log", "--oneline", "-Sword", "src"],
            &["log", "--oneline", "-Sword", "nobody"],
            &["-c", "diff.renames=false", "log", "--oneline", "-Sword"],
        ] {
            scope.spawn(move || whole(args));
        }
    });
    // Git has rules of its own for a folder with a star in its name.
    let who = "committer A <a@example.com> 1700000000 +0000";
    let mut stream = format!("commit refs/heads/star\n{who}\ndata 1\nc\n");
    for name in ["a*/b.c", "a*/d/a.c"] {
        stream += &format!("M 100644 inline {name}\ndata 5\nword\n\n");
    }
    feed(&place, &[], &stream);
    for path in ["a*/d", "a*", "*.c"] {
        whole(&["log", "--oneline", "-Sword", "star", "--", path]);
    }
    let search = ["log", "--oneline", "-Snowhere"];
    assert_eq!(asked(&place, &search), "");
    let config = place.repo().join(".git/config");
    let usual = fs::read_to_string(&config).unwrap();
    for lines in ["[diff]\nrenames = copies", "[core]\ncommitGraph = false"] {
        fs::write(&config, format!("{usual}{lines}\n")).unwrap();
        whole(&search);
    }
    fs::write(&config, usual).unwrap();
    // Git follows no link there and warns.
    let marks = place.repo().join(".gitattributes");
    std::os::unix::fs::symlink("src/n.c", &marks).unwrap();
    whole(&search);
    fs::remove_file(marks).unwrap();
    // A list of commits that ends too early.
    let list = place.repo().join(".git/objects/info/commit-graph");
    fs::create_dir_all(list.parent().unwrap()).unwrap();
    fs::write(&list, "CGPH\x01\x01").unwrap();
    whole(&search);
    fs::remove_file(&list).unwrap();
    // One with another date for a commit.
    place.git(&["commit-graph", "write", "--reachable"]);
    let mut data = fs::read(&list).unwrap();
    let rows = data.windows(4).position(|name| name == b"CDAT").unwrap();
    let rows = u64::from_be_bytes(data[rows + 4..rows + 12].try_into().unwrap()) as usize;
    data[rows + 35] ^= 64;
    fs::remove_file(&list).unwrap();
    fs::write(&list, data).unwrap();
    whole(&search);
    fs::remove_file(list).unwrap();
}

/// Git takes the last commit of a shallow clone for a first one, which brings all of its files.
#[test]
fn a_search_in_a_shallow_clone_ends_with_its_history() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    noted(&place);
    // It still has the parents.
    place.git(&["commit-graph", "write", "--reachable"]);
    let id = place.git(&["rev-parse", "HEAD~8"]);
    fs::write(place.repo().join(".git/shallow"), id + "\n").unwrap();
    for (search, hits) in [("-Sword", &[1][..]), ("-Sline 5", &[2]), ("-Snowhere", &[])] {
        let calls = raced(&place, &["log", search]);
        assert_eq!(ids(&calls), hits, "{calls}");
    }
    // The last commit has the word as its parent has it. A second Git gets it, which is made while
    // the first one runs. Then Git goes on to it, behind a hit that is written.
    let dense = format!("w+{}{}w", "x".repeat(20), "W".repeat(24));
    for (marks, hits) in [("w+xxxxxxxxWxxxxxm", &[1, 1][..]), (&dense, &[1])] {
        let place = Place::empty();
        place.fake();
        more(&place, marks);
        noted(&place);
        let id = place.git(&["rev-parse", &format!("HEAD~{}", marks.len() - 2)]);
        fs::write(place.repo().join(".git/shallow"), id + "\n").unwrap();
        let calls = asked(&place, &["log", "--oneline", "-Sword"]);
        assert_eq!(ids(&calls), hits, "{calls}");
    }
}

/// Git stops at an object that is missing. The search must not answer without it: it asks Git about
/// the commit with a missing text, and hands over the whole call when it does not find its way.
#[test]
fn a_search_in_the_history_does_not_hide_a_missing_object() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    noted(&place);
    let args = ["log", "--oneline", "-Snowhere"];
    // For a star Git also reads the folders beside the files that can be meant.
    for (name, paths, want) in [
        ("HEAD:src/n.c", &[][..], &[1, 0][..]),
        ("HEAD~1:src", &[], &[0]),
        ("HEAD~1:src", &["--", "n*"], &[0]),
        ("HEAD~2", &[], &[0]),
    ] {
        let id = place.git(&["rev-parse", name]);
        let path = place
            .repo()
            .join(".git/objects")
            .join(&id[..2])
            .join(&id[2..]);
        let whole = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let args = [&args, paths].concat();
        assert_eq!(ids(&asked(&place, &args)), want, "{name} {paths:?}");
        fs::write(path, whole).unwrap();
    }
    assert_eq!(asked(&place, &args), "");
}

/// Git reads its index only when it meets a submodule. Rules for attributes that are nowhere else
/// count from then on, so its answer about a commit depends on the ones before.
#[test]
fn a_search_with_attributes_in_the_index_alone_is_left_to_git() {
    let place = Place::empty();
    place.fake();
    noted(&place);
    let file =
        |name: &str, text: &str| format!("M 100644 inline {name}\ndata {}\n{text}\n", text.len());
    // Only the rules make texts of the files with a zero byte. From both ends Git meets another
    // file first, then the submodule. That file is no hit, so here it would not get it.
    let rules = file(".gitattributes", "zero diff\n") + &file("src/.gitattributes", "one diff\n");
    let changes = [
        rules + &file("line", "first"),
        format!("M 160000 {} sub\n", "1".repeat(40)),
        file("zero", "word\0"),
        file("src/one", "word\0"),
        "D zero\n".to_owned(),
        "D src/one\n".to_owned(),
        "D sub\n".to_owned(),
        file("line", "last"),
    ];
    let who = "committer A <a@example.com> 1700000000 +0000";
    let commit = |change: &String| format!("commit refs/heads/main\n{who}\ndata 1\nc\n{change}\n");
    feed(&place, &[], &changes.iter().map(commit).collect::<String>());
    place.git(&["reset", "-q", "--hard"]);
    let back = ["log", "--reverse", "--oneline", "-Gword"];
    let searches = [&["log", "--oneline", "-Gword"][..], &back];
    assert_eq!(searches.map(|args| ids(&asked(&place, args))), [[6], [6]]);
    let whole = |args: &[&str]| assert_eq!(asked(&place, args), args.join(" ") + "\n");
    let rules = place.repo().join(".gitattributes");
    fs::remove_file(&rules).unwrap();
    searches.into_iter().for_each(whole);
    fs::write(&rules, "zero diff\n\n").unwrap();
    whole(searches[0]);
    fs::remove_file(&rules).unwrap();
    // Git does not follow a link here.
    std::os::unix::fs::symlink("line", rules).unwrap();
    whole(searches[0]);
    place.git(&["reset", "-q", "--hard"]);
    fs::remove_file(place.repo().join("src/.gitattributes")).unwrap();
    whole(searches[0]);
    // Rules in an index of a form that the search does not know.
    place.git(&["update-index", "--index-version", "4"]);
    whole(searches[0]);
}

/// With `-1` the search ends at the first certain hit. A new file is none when it can be another
/// one that is gone, under a new name. That one has more than 8 MiB here, so nobody has read it.
#[test]
fn a_file_too_large_for_a_search_in_the_history_makes_a_hit_uncertain() {
    let place = Place::empty();
    place.fake();
    noted(&place);
    let large = "\0".repeat(8 << 20) + "word";
    let who = "committer A <a@example.com> 1700000000 +0000";
    let mut stream = String::new();
    // The second one has just 8 MiB.
    for (gone, name, text) in [("", "old", &large[..]), ("D old\n", "new", &large[4..])] {
        stream += &format!("commit refs/heads/main\n{who}\ndata 1\nc\n{gone}");
        stream += &format!("M 100644 inline {name}\ndata {}\n{text}\n", text.len());
    }
    // Neither of them is stored as a change of the other one.
    feed(
        &place,
        &["-c", "pack.depth=0", "-c", "fastimport.unpackLimit=1"],
        &stream,
    );
    let calls = asked(&place, &["log", "-1", "--oneline", "-Sword"]);
    assert_eq!(ids(&calls), [1, 1], "{calls}");
}

/// Git only gets a commit that can be no hit. A file that only got another name is none, unless it
/// is a link now, and one with other lines can be the one that is gone. For `-G` a file must be a
/// text, too.
#[test]
fn git_only_looks_at_uncertain_commits_of_a_search_in_the_history() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    let who = "committer A <a@example.com> 1700000000 +0000";
    let file =
        |name: &str, text: &str| format!("M 100644 inline {name}\ndata {}\n{text}\n", text.len());
    let commit = |branch: &str, files: String| {
        format!("commit refs/heads/{branch}\n{who}\ndata 1\nc\n{files}\n")
    };
    let many = (0..60).map(|i| commit("many", file("a", &"word\n".repeat(i % 2 + 1))));
    let mut stream = many.collect::<String>();
    for (branch, new) in [
        ("same", file("b", "word\nend")),
        ("alike", file("b", "word\nend 2")),
        ("link", "M 120000 inline b\ndata 8\nword\nend\n".to_owned()),
        ("two", file("b", "word\nend 2") + &file("c", "word\nend 3")),
    ] {
        stream += &commit(branch, file("a", "word\nend"));
        stream += &commit(branch, "D a\n".to_owned() + &new);
    }
    stream += &commit("zero", file("a", "word\0"));
    // Git takes the second file for the first one, and shows no lines of it.
    let same = "same\n".repeat(20);
    let [text, none] = [format!("word\n{same}"), format!("word\nword\n{same}\0")];
    stream += &commit("hidden", file("a", &text));
    stream += &commit("hidden", "D a\n".to_owned() + &file("b", &none));
    stream += &commit("half", file("a", &text) + &file("c", "word"));
    stream += &commit("half", "D a\nD c\n".to_owned() + &file("b", &none));
    // One of two files with the same bytes is gone.
    let [one, two] = [file("x/1", "word\nend"), file("y/2", "word\nend")];
    stream += &commit("twice", one + &two);
    stream += &commit(
        "twice",
        "D x/1\nD y/2\n".to_owned() + &file("x/2", "word\nend"),
    );
    // A file that is no text only moved, and a new one hides no other new one.
    stream += &commit("still", file("a", "word\0"));
    let new = file("b", "word\0") + &file("c", "word") + &file("d", "end\0");
    stream += &commit("still", "D a\n".to_owned() + &new);
    // Git would warn about so many new files for those that are gone, unless they only moved.
    let files = |folder: &str, text: usize| {
        (0..1001)
            .map(|i| format!("M 100644 :{text} {folder}/{i}\n"))
            .collect::<String>()
    };
    stream += "blob\nmark :1\ndata 4\nword\nblob\nmark :2\ndata 4\nthis\n";
    let moves = [
        ("moves", "R a b\n".to_owned()),
        ("others", "D a\n".to_owned() + &files("b", 2)),
    ];
    for (branch, new) in moves {
        stream += &commit(branch, files("a", 1));
        stream += &commit(branch, new);
    }
    stream += &commit("lost", file("a", "word") + &file("b", "gone"));
    feed(&place, &["-c", "fastimport.unpackLimit=9999"], &stream);
    let id = place.git(&["rev-parse", "lost:b"]);
    fs::remove_file(
        place
            .repo()
            .join(".git/objects")
            .join(&id[..2])
            .join(&id[2..]),
    )
    .unwrap();
    // Names in a history can lead out of the repository. Rules there do not count.
    let tree = |mode: &str, name: &str, id: &str| {
        let id = (0..40)
            .step_by(2)
            .map(|at| u8::from_str_radix(&id[at..at + 2], 16).unwrap());
        let mut data = format!("{mode} {name}\0").into_bytes();
        data.extend(id);
        let path = place.home().join("tree");
        fs::write(&path, data).unwrap();
        let path = path.to_str().unwrap();
        place.git(&["hash-object", "-t", "tree", "-w", "--literally", path])
    };
    let up = tree(
        "40000",
        "..",
        &tree("100644", "a", &place.git(&["rev-parse", "same:b"])),
    );
    place.git(&["branch", "up", &place.git(&["commit-tree", "-m", "c", &up])]);
    noted(&place);
    let place = &place;
    let check = |args: &[&str], count: usize| {
        let calls = asked(place, args);
        let want: &[usize] = if count > 0 { &[count] } else { &[] };
        assert_eq!(ids(&calls), want, "{args:?} {calls}");
    };
    std::thread::scope(|scope| {
        for (args, count) in [
            (
                &[
                    "log",
                    "-1",
                    "--format=%h",
                    "--date=short",
                    "-Sline 5",
                    "--",
                    "src",
                ][..],
                0,
            ),
            (&["log", "--reverse", "--oneline", "-Sline 5"], 0),
            (&["log", "--oneline", "-Gline 59"], 0),
            (&["log", "-1", "--format=%h", "-Gline 5"], 0),
            (&["log", "--oneline", "-Gword", "same"], 0),
            (&["log", "--oneline", "-Gword", "alike"], 1),
            (&["log", "--oneline", "-Gword", "link"], 1),
            (&["log", "--oneline", "-Gword", "two"], 0),
            (&["log", "--oneline", "-Gword", "zero"], 1),
            (&["log", "--oneline", "-Gword", "hidden"], 1),
            (&["log", "-1", "--oneline", "-Gword", "half"], 0),
            (&["log", "--oneline", "-Gword", "up"], 1),
            (&["log", "-1", "--oneline", "-Gword", "twice"], 0),
            (&["log", "-1", "--oneline", "-Gword", "still"], 0),
            (&["log", "--oneline", "-Sword", "many"], 0),
            (&["log", "--oneline", "-Sword", "same"], 0),
            (&["log", "--oneline", "-Sword", "alike"], 1),
            (&["log", "--oneline", "-Sword", "link"], 1),
            (&["log", "--oneline", "-Sword", "two"], 0),
            (&["log", "--oneline", "-Sword", "moves"], 0),
        ] {
            scope.spawn(move || check(args, count));
        }
    });
    // Git says that a text is missing.
    let calls = asked(place, &["log", "--oneline", "-Sword", "lost"]);
    assert_eq!(ids(&calls), [1, 0], "{calls}");
    let args = ["log", "--oneline", "-Snowhere", "others"];
    assert_eq!(asked(place, &args), args.join(" ") + "\n");
    // Rules that make another kind of file of a text. Git finds nothing then.
    let args = ["log", "-1", "--oneline", "-Gline 59"];
    let [repo, home] = [place.repo(), place.home()];
    for file in [
        repo.join("src/.gitattributes"),
        repo.join(".git/info/attributes"),
        home.join(".config/git/attributes"),
    ] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "n.c -diff\n").unwrap();
        check(&args, 2);
        fs::remove_file(file).unwrap();
    }
    // Git takes the new file for the one with the same name, and the other one is no text.
    fs::write(repo.join(".git/info/attributes"), "x/* -diff\n").unwrap();
    check(&["log", "-1", "--oneline", "-Gword", "twice"], 1);
    // With a rule that nobody knows here a count goes to Git.
    fs::write(repo.join(".gitattributes"), "* eol=crlf\n").unwrap();
    assert_eq!(asked(place, &args), args.join(" ") + "\n");
    check(&["log", "--oneline", "-Gline 59"], 2);
}

/// While Git looks at the first commits somebody makes a clone shallow, gets its older commits back
/// or replaces a commit. It still has to see the history that the search saw, also when it goes on
/// behind them.
#[test]
fn a_history_that_is_replaced_during_a_search_counts_as_before() {
    let place = Place::empty();
    place.fake();
    more(&place, &("W+".repeat(20) + "W+W+W+wm"));
    let args = ["log", "--oneline", "-Sword"];
    // Each of them begins with what the one before has left. The commit has the word, but does not
    // bring it.
    for change in [
        "/usr/bin/git rev-parse main~2 >.git/shallow",
        "rm -f .git/shallow",
        "/usr/bin/git replace --graft main~2 main~32 2>/dev/null",
    ] {
        acts(&place, &format!("{change}\nexec /usr/bin/git \"$@\""));
        let real = place.real(&place.repo(), &args, "");
        assert_eq!(place.own(&place.repo(), &args, None), real, "{change}");
        assert_ne!(place.real(&place.repo(), &args, ""), real, "{change}");
    }
}

/// A branch moves during a search, and its name is no longer at a commit that was found.
#[test]
fn a_search_in_the_history_that_names_branches_is_left_to_git() {
    let place = Place::empty();
    place.fake();
    changes(&place);
    let text = "#!/bin/sh\n/usr/bin/git update-ref refs/heads/main main~1\n\
        exec /usr/bin/git \"$@\"\n";
    fs::write(place.home().join("Cellar/git/2.99/bin/git"), text).unwrap();
    let head = place.git(&["rev-parse", "HEAD"]);
    for names in ["--decorate", "--format=%h%d"] {
        place.git(&["update-ref", "refs/heads/main", &head]);
        let args = ["log", "--oneline", names, "-Sline 5"];
        let own = place.own(&place.repo(), &args, None);
        assert_eq!(own, place.real(&place.repo(), &args, ""), "{names}");
    }
}

/// No new program can start on a full Mac. Git can still take the place of this one, when the
/// search needs it at all.
#[test]
fn a_search_in_the_history_needs_no_room_for_a_program() {
    use std::os::unix::process::CommandExt;
    let place = Place::empty();
    place.fake();
    more(&place, "W.w");
    // The one of macOS would need another program to find itself.
    acts(&place, "echo \"$*\"");
    let full = || {
        let one = libc::rlimit {
            rlim_cur: 1,
            rlim_max: 1,
        };
        // SAFETY: the call reads one valid value.
        match unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &one) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    };
    for (args, start, end) in [
        (
            &["log", "-1", "--format=%s", "-Sword"][..],
            "002\n",
            "002\n",
        ),
        (&["log", "--format=%s", "-Sword"], "002\n", " --\n"),
        (&["log", "--stat", "-Sword"], "log --stat -Sword\n", "\n"),
    ] {
        let mut own = place.command(&place.repo(), &[&["git"], args].concat(), None);
        // SAFETY: setrlimit may be called there.
        unsafe { own.pre_exec(full) };
        let own = String::from_utf8(own.output().unwrap().stdout).unwrap();
        assert!(own.starts_with(start) && own.ends_with(end), "{own}");
    }
}

/// Nobody searches on for a reader who has enough.
#[test]
fn a_search_in_the_history_ends_with_its_reader() {
    use std::io::{BufRead, BufReader};
    let place = Place::empty();
    place.fake();
    more(&place, "W.......w");
    // The last hit is one that only Git knows, and it says so when the reader is gone. The Git
    // that writes everything has nothing more to say.
    let late = "while [ ! -e \"$HOME/gone\" ]; do sleep 0.01; done";
    let wait = "/usr/bin/git \"$@\" | head -1; exec perl -e 'sleep 20; exit 9'";
    let text = format!("case \"$*\" in\n*--no-walk*) {late} ;;\n*) {wait} ;;\nesac");
    acts(&place, &(text + "\nexec /usr/bin/git \"$@\""));
    for form in ["--oneline", "--stat"] {
        let args = ["git", "log", form, "-Sword"];
        let mut child = place.command(&place.repo(), &args, None);
        let mut child = child.stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        fs::write(place.home().join("gone"), "").unwrap();
        assert!(child.wait().unwrap().success(), "{form}");
        assert!(place.git(&args[1..]).starts_with(line.trim_end()), "{line}");
        fs::remove_file(place.home().join("gone")).unwrap();
    }
}

/// What only Git can write comes from the Git with the whole call until the one with the found
/// commits is further. When they do not say the same, or one of them has a message or an error, the
/// first one writes all of it.
#[test]
fn a_search_that_only_git_can_write_has_the_answer_of_one_git() {
    let place = Place::empty();
    place.fake();
    more(&place, "w.w");
    acts(
        &place,
        "case \"$*\" in *--no-walk*) eval \"$SECOND\" ;; *) eval \"$FIRST\" ;; esac",
    );
    let args = ["log", "--stat", "-Sword"];
    let real = String::from_utf8(place.real(&place.repo(), &args, "").stdout).unwrap();
    let git = "/usr/bin/git \"$@\"";
    // A pipe without a reader ends when the second Git does.
    let gate = |i: usize| place.home().join(format!("gate{i}"));
    let gates = Command::new("/usr/bin/mkfifo")
        .args((0..9).map(gate))
        .status()
        .unwrap();
    assert!(gates.success());
    let ended = ": >\"$GATE.now\"; perl -e 'alarm 20; open F, shift; <F>' \"$GATE\"";
    let opened = |text: &str| {
        format!("while [ ! -e \"$GATE.now\" ]; do sleep 0.01; done; exec 9>\"$GATE\"; {text}")
    };
    let never = "exec perl -e 'sleep 20; exit 9'";
    let more = real.clone() + "more\n";
    std::thread::scope(|scope| {
        for (i, (first, second, out, messages, code)) in [
            // The second one takes over, also in the middle, and with its own end.
            (never.to_owned(), git.to_owned(), &real[..], "", 0),
            (
                format!("{git} | head -c 30; {never}"),
                git.to_owned(),
                &real,
                "",
                0,
            ),
            (
                never.to_owned(),
                format!("{git}; echo note >&2; exit 5"),
                &real,
                "note\n",
                5,
            ),
            // The first one goes on.
            (
                format!("echo a; {ended}; echo b; exit 7"),
                opened(git),
                "a\nb\n",
                "",
                7,
            ),
            (
                format!("{git}; echo more; {ended}; exit 4"),
                opened(git),
                &more,
                "",
                4,
            ),
            (
                format!("{git}; {ended}; echo more"),
                opened(&format!("{git}; exit 3")),
                &more,
                "",
                0,
            ),
            (
                format!("echo note >&2; {ended}; {git}"),
                opened(&format!("{git}; exit 3")),
                &real,
                "note\n",
                0,
            ),
            (
                format!("{ended}; {git}"),
                opened(&format!("echo bad >&2; {never}")),
                &real,
                "",
                0,
            ),
            (
                format!("{git}; kill -9 $$"),
                never.to_owned(),
                &real,
                "",
                137,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut own = place.command(&place.repo(), &[&["git"], &args[..]].concat(), None);
            own.env("FIRST", &first)
                .env("SECOND", second)
                .env("GATE", gate(i));
            scope.spawn(move || {
                let own = own.output().unwrap();
                let said = [own.stdout, own.stderr].map(|text| String::from_utf8(text).unwrap());
                let [out, messages] = [out, messages].map(str::to_owned);
                assert_eq!(
                    (said, own.status.code()),
                    ([out, messages], Some(code)),
                    "{first}"
                );
            });
        }
    });
    // Without a hit the first one ends at once, but not after a message or behind an answer.
    let slow = "perl -e 'select undef, undef, undef, 0.5'; exit 4";
    for (first, want) in [("echo note >&2", ["", "note\n"]), ("echo a", ["a\n", ""])] {
        let mut own = place.command(&place.repo(), &["git", "log", "--stat", "-Snowhere"], None);
        own.env("FIRST", format!("{first}; {slow}"));
        // It may end before the first one has said anything. Then this is no answer yet.
        let early = |own: &Output| own.stdout.is_empty() && own.stderr.is_empty();
        let mut tries = (0..100).map(|_| own.output().unwrap());
        let own = tries.find(|own| !early(own)).unwrap();
        let said = [own.stdout, own.stderr].map(|text| String::from_utf8(text).unwrap());
        assert_eq!(
            (said, own.status.code()),
            (want.map(str::to_owned), Some(4)),
            "{first}"
        );
    }
    // Nobody waits for the second one when the reader is gone.
    let mut own = place.command(&place.repo(), &[&["git"], &args[..]].concat(), None);
    own.env("FIRST", never)
        .env("SECOND", format!("{git} | head -1; {never}"));
    let mut child = own.stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    let out = std::io::BufReader::new(child.stdout.take().unwrap());
    std::io::BufRead::read_line(&mut { out }, &mut line).unwrap();
    assert!(real.starts_with(&line) && !line.is_empty(), "{line}");
    assert!(child.wait().unwrap().success());
    // Messages and lines that go to the same place keep their order.
    let (mut from, to) = std::io::pipe().unwrap();
    let mut own = place.command(&place.repo(), &[&["git"], &args[..]].concat(), None);
    own.env(
        "FIRST",
        "for i in 1 2 3 4 5 6 7 8 9; do echo $i; echo $i >&2; done",
    )
    .env("SECOND", never);
    let mut child = own
        .stdout(to.try_clone().unwrap())
        .stderr(to)
        .spawn()
        .unwrap();
    // It has the other ends of the pipe.
    drop(own);
    let mut said = String::new();
    std::io::Read::read_to_string(&mut from, &mut said).unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(
        said,
        (1..10).map(|i| format!("{i}\n{i}\n")).collect::<String>()
    );
}

/// Git reads the date only behind an author, and a commit without one is the oldest one for it.
#[test]
fn a_commit_without_an_author_is_left_to_git() {
    let place = Place::new();
    let text = place.git(&["cat-file", "commit", "HEAD"]);
    let lines = text
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("author "));
    let file = place.home().join("commit");
    fs::write(&file, lines.collect::<String>()).unwrap();
    let file = file.to_str().unwrap();
    let id = place.git(&["hash-object", "-t", "commit", "-w", "--literally", file]);
    place.left_to_git(&["log", "--oneline", "-3", &id], None);
}
