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
            ("  \u{e9}t\u{e9}  ", "1700000100 -0800"),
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
        let path = self.home().join("Cellar/git/2.99/bin");
        Command::new(env!("CARGO_BIN_EXE_jutils"))
            .args(args)
            .current_dir(at)
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", format!("{}:/usr/bin:/bin", path.display()))
            .envs(extra)
            .stdin(Stdio::null())
            .output()
            .unwrap()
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
    let stream = place.home().join("stream");
    fs::write(&stream, commits).unwrap();
    let done = Command::new("/usr/bin/git")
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
    let place = Place {
        dir: tempfile::tempdir().unwrap(),
    };
    fs::create_dir(place.repo()).unwrap();
    place.git(&["init", "-q", "-b", "main"]);
    place.commit("one", "1700000000 +0000");
    for how in ["default", "ignored", "blocked"] {
        let run = |program: &str, first: &[&str]| {
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            let mut cmd = Command::new(program);
            cmd.args(first).args(["rev-parse", "HEAD"]);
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
        let want = run("/usr/bin/git", &[]);
        assert!(want.0.code().is_none(), "{want:?}");
        assert_eq!(run(env!("CARGO_BIN_EXE_jutils"), &["git"]), want, "{how}");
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
    // A space behind the name of a section, a shared folder without a name, more than an object.
    with(&git.join("config"), &|text| text.extend(b"[user ]\n"));
    with(&git.join("commondir"), &|_| {});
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
