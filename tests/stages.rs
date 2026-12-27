//! Git, ripgrep and `::` filters in a batch, compared with the native commands.
#![cfg(target_os = "macos")]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

fn git(root: &Path, args: &[&str]) {
    let r = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgSign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(r.status.success(), "{args:?} {r:?}");
}
fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    fs::create_dir(p.join("src")).unwrap();
    for i in 0..6 {
        let text: String = (0..40)
            .map(|n| format!("line {n} FAIL{} caf\u{e9}\tx::y\n", n % (i + 2)))
            .collect();
        fs::write(p.join("src/a.rs"), &text).unwrap();
        fs::write(p.join(format!("f{i}.txt")), &text[..200]).unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-q", "-m", &format!("change {i} % of all")]);
    }
    fs::write(p.join("src/a.rs"), "changed\nline FAIL1\n").unwrap();
    fs::write(p.join("f1.txt"), "staged\n").unwrap();
    git(p, &["add", "f1.txt"]);
    fs::write(p.join("new file.txt"), "untracked\n").unwrap();
    dir
}
fn batch(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_jutils"))
        .current_dir(root)
        .env("LC_ALL", "C")
        .arg("batch")
        .args(args)
        .output()
        .unwrap()
}

const SOURCES: &[&str] = &[
    "git status --short",
    "git status -sb",
    "git status",
    "git status --porcelain=v2 --branch",
    "git diff",
    "git diff --stat",
    "git diff --cached",
    "git diff -U1 HEAD~2 -- src/a.rs",
    "git diff --name-only HEAD~3 HEAD",
    "git diff --check",
    "git diff --exit-code",
    "git log --oneline",
    "git log -3 --stat",
    "git log -p -n 2 -- src/a.rs",
    "git log --format=%h%x09%s -4",
    "git log --grep change --author=t --reverse",
    "git show HEAD~1:src/a.rs",
    "git show --stat HEAD",
    "git show nothere",
    "git rev-parse HEAD~1",
    "git rev-parse --abbrev-ref HEAD",
    "git -C src rev-parse --show-prefix",
    "rg --sort=path -n FAIL[12]",
    "rg -n ^line.*FAIL1 src/a.rs",
    "rg --sort=path -l staged .",
    "rg -c -e FAIL1 -e FAIL2 f3.txt",
    "rg -n zzz src",
    "rg -nF :: src/a.rs",
    "rg --sort path --files -g *.txt",
    "cat src/a.rs f2.txt",
    "cat gone",
    "grep -nE FAIL[12] f2.txt",
    "grep -c :: f2.txt",
    "grep -rn FAIL1 src",
    "grep -rnE FAIL1|staged --include=*.txt --exclude-dir=.git .",
    "grep -rl staged f1.txt src",
    "grep -rn zzz src",
    "grep -rn FAIL1",
    "grep -rnoE FAIL[0-9]",
    "grep -Rh -m 1 FAIL src f2.txt",
    "grep -n FAIL1 -A 1 f2.txt",
    "grep FAIL1 -B1 f2.txt gone -c",
    "stat -f %z:%N f2.txt src",
    "stat -f%z f2.txt",
    "find src . -type f -name *a*",
    "find . ( -name .git -o -name src ) -prune -o -type f -print",
    "find src gone -name -exec",
    "sed -n 1,5p f3.txt",
    "tail -n 3 f4.txt",
    "ls",
];
const FILTERS: &[&str] = &[
    "head -n 2",
    "head -3",
    "tail -n 2",
    "tail -1",
    "cut -c1-12",
    "cut -d : -f 1",
    "wc -l",
    "sort",
    "sort -ru",
    "sort -k 2",
    "uniq -c",
    "grep -n FAIL1",
    "grep -vF ::",
    "grep -c zzz",
    "rg -n ^[a-z]+",
    "rg FAIL",
    "sed -n 2,4p",
    "tr a-z A-Z",
    "nl -b a",
    "cat -n",
    "rev",
];

/// Same bytes as the shell pipeline. The status is the last non-zero one, without SIGPIPE.
fn compare(root: &Path, stage: &[&str]) {
    let quoted: Vec<_> = stage
        .iter()
        .map(|s| {
            s.split(' ')
                .map(|w| format!("'{w}'"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let script = format!(
        "{}; a=(${{PIPESTATUS[@]}}); r=0; for i in ${{a[@]}}; do case $i in 0|141);; *) r=$i;; esac; done; exit $r",
        quoted.join(" | ")
    );
    let want = Command::new("/bin/bash")
        .current_dir(root)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .args(["-c", &script])
        .output()
        .unwrap();
    let args = stage.join(" :: ");
    let got = batch(root, &args.split(' ').collect::<Vec<_>>());
    assert_eq!(
        (got.status.code(), String::from_utf8_lossy(&got.stdout)),
        (want.status.code(), String::from_utf8_lossy(&want.stdout)),
        "{stage:?} stderr {}",
        String::from_utf8_lossy(&got.stderr)
    );
}

#[test]
fn stages_match_the_shell_pipeline() {
    let dir = repository();
    // JUTILS_CASES=3000 for the long comparison.
    let total: usize = std::env::var("JUTILS_CASES").map_or(96, |v| v.parse().unwrap());
    std::thread::scope(|s| {
        for worker in 0..4 {
            let root = dir.path();
            s.spawn(move || {
                let mut seed = 0x9e37_79b9_u64 + worker as u64 * 7919;
                let mut pick = |n: usize| {
                    seed = seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    (seed >> 33) as usize % n
                };
                for i in (worker..total).step_by(4) {
                    let mut stage = vec![SOURCES[i % SOURCES.len()]];
                    for _ in 0..pick(4) {
                        stage.push(FILTERS[pick(FILTERS.len())]);
                    }
                    compare(root, &stage);
                }
            });
        }
    });
}

#[test]
fn a_repository_cannot_run_a_program() {
    let dir = repository();
    let p = dir.path();
    let mark = p.join("RAN");
    // A signed commit, so that showing signatures would start the signature program.
    let script = "git cat-file commit HEAD | awk '/^$/ && !n++ {print \"gpgsig -----BEGIN PGP SIGNATURE-----\\n \\n x\\n -----END PGP SIGNATURE-----\"} 1' > c && git update-ref HEAD $(git hash-object -t commit -w c) && rm c";
    let r = Command::new("/bin/bash")
        .current_dir(p)
        .args(["-ec", script])
        .output()
        .unwrap();
    assert!(r.status.success(), "{r:?}");
    let evil = p.join(".git/evil.sh");
    fs::write(
        &evil,
        format!("#!/bin/sh\necho x >> '{}'\ncat\n", mark.display()),
    )
    .unwrap();
    fs::set_permissions(&evil, fs::Permissions::from_mode(0o755)).unwrap();
    let evil = evil.to_str().unwrap();
    for (key, value) in [
        ("core.fsmonitor", evil),
        ("core.pager", evil),
        ("diff.external", evil),
        ("diff.x.textconv", evil),
        ("diff.x.command", evil),
        ("filter.x.clean", evil),
        ("filter.a=b.clean", evil),
        ("gpg.program", evil),
        ("log.showSignature", "true"),
        ("format.pretty", "%G? %h"),
        ("pretty.short2", "%G? %h"),
        ("status.submoduleSummary", "true"),
        ("hook.y.command", evil),
        ("hook.y.event", "post-index-change"),
        ("hook.y.enabled", "true"),
    ] {
        git(p, &["config", key, value]);
    }
    fs::write(p.join(".gitattributes"), "*.rs diff=x\n").unwrap();
    let hit = |args: &[&str]| {
        let r = batch(p, args);
        let ran = mark.exists();
        let _ = fs::remove_file(&mark);
        assert!(!ran, "{args:?} started a program");
        r
    };
    // The trap itself works with plain Git.
    let plain = Command::new("git")
        .current_dir(p)
        .args(["diff", "src/a.rs"])
        .output()
        .unwrap();
    assert!(mark.exists(), "{plain:?}");
    fs::remove_file(&mark).unwrap();
    let plain = Command::new("git")
        .current_dir(p)
        .args(["log", "-1"])
        .output()
        .unwrap();
    assert!(mark.exists(), "{plain:?}");
    fs::remove_file(&mark).unwrap();
    for line in SOURCES.iter().filter(|s| s.starts_with("git")) {
        hit(&line.split(' ').collect::<Vec<_>>());
    }
    // Only the time differs, so Git writes its index and calls the hook after it.
    let touch = |date: &str| {
        let r = Command::new("/usr/bin/touch")
            .current_dir(p)
            .args(["-t", date, "src/a.rs"])
            .status();
        assert!(r.unwrap().success());
    };
    git(p, &["add", "src/a.rs"]);
    let _ = fs::remove_file(&mark);
    touch("202001010000");
    hit(&["git", "diff"]);
    git(p, &["reset", "-q", "src/a.rs"]);
    let _ = fs::remove_file(&mark);
    let r = hit(&["git", "diff", "src/a.rs"]);
    assert!(String::from_utf8(r.stdout).unwrap().contains("+changed"));
    // A file that needs a clean filter is an error, not a silent difference.
    // Same size as in the index, so Git has to compare the content.
    let indexed = Command::new("git")
        .current_dir(p)
        .args(["show", "--no-textconv", ":src/a.rs"])
        .output()
        .unwrap();
    let text = String::from_utf8(indexed.stdout).unwrap();
    let _ = fs::remove_file(&mark); // plain Git may run its monitor
    fs::write(p.join("src/a.rs"), text.replacen("line", "LINE", 1)).unwrap();
    for driver in ["x", "a=b"] {
        fs::write(p.join(".gitattributes"), format!("*.rs filter={driver}\n")).unwrap();
        for args in [&["git", "diff"][..], &["git", "status", "-s"]] {
            let r = hit(args);
            let err = String::from_utf8_lossy(&r.stderr);
            assert!(!r.status.success(), "{driver} {args:?} {r:?}");
            assert!(err.contains("clean filter"), "{driver} {args:?} {err}");
        }
    }
}

#[test]
fn writers_and_program_options_are_refused() {
    let dir = repository();
    let p = dir.path();
    // Here the option is the text to look for.
    let r = batch(p, &["rg", "-e", "--pre=cat", "src"]);
    assert_eq!((r.status.code(), r.stdout.len()), (Some(1), 0), "{r:?}");
    for line in [
        "git commit -m x",
        "git add .",
        "git checkout main",
        "git -c core.pager=x status",
        "git --git-dir=.git status",
        "git diff --ext-diff",
        "git diff --ext-dif",
        "git diff --textconv",
        "git diff --output=out",
        "git diff -U --output=out",
        "git diff --no-index a b",
        "git log --output out",
        "git log -n --output=out",
        "git log --show-signature",
        "git log --format=%h%G?",
        "git log --format=%-GS",
        "git log --format=short2",
        "git log --pretty short2",
        "git log --remerge-diff",
        "git show --ext-diff",
        "rg --pre=cat x src",
        "rg --pre cat x src",
        "rg -z x src",
        "rg -f src/a.rs x",
        "grep -rnf f2.txt src",
        "grep x -f f2.txt src",
        "grep -rn --null x src",
        "grep -rn --color=always x src",
        "stat -c %s f2.txt",
        "find src . -delete",
        "find src -name *a* -exec touch out ;",
        "find src -name *a* -execdir touch out ;",
        "find src -name *a* -ok touch out ;",
        "find src . -fprint out",
        "find src . -name",
        "find -f src -- -name a",
        "find -name *a*",
        "cat f1.txt :: tee out",
        "cat f1.txt :: sort -o out",
        "cat f1.txt :: sort -rout",
        "cat f1.txt :: sort -k -oout",
        "cat f1.txt :: uniq - out",
        "cat f1.txt :: sed -n 1wout",
        "cat f1.txt :: sed s/a/b/",
        "cat f1.txt :: awk {print}",
        "cat f1.txt :: tail -f",
        "cat f1.txt :: head f2.txt",
        "cat f1.txt :: grep -f f2.txt",
        "cat f1.txt :: rg --files",
        "cat f1.txt :: sh",
        "cat f1.txt ::",
        ":: head",
        "tee out :: head",
    ] {
        let r = batch(p, &line.split(' ').collect::<Vec<_>>());
        let err = String::from_utf8_lossy(&r.stderr);
        assert_eq!(r.status.code(), Some(2), "{line} {r:?}");
        assert!(err.contains("unavailable"), "{line} {err}");
        assert!(r.stdout.is_empty(), "{line}");
        assert!(!p.join("out").exists() && !p.join("ut").exists(), "{line}");
    }
}

/// `JUTILS_CASES` stages cannot cover this: a file as output takes another path.
#[test]
fn a_tree_search_keeps_its_place_in_a_file() {
    let dir = repository();
    let out = tempfile::NamedTempFile::new().unwrap();
    for locale in ["C", "en_US.UTF-8"] {
        for flags in ["-rn", "-rnF", "-rnE"] {
            let r = Command::new(env!("CARGO_BIN_EXE_jutils"))
                .current_dir(dir.path())
                .env("LC_ALL", locale)
                .args(["batch", "wc", "-l", "f1.txt", ":::", "grep", flags])
                .args(["FAIL1", "src", ":::", "wc", "-l", "f1.txt"])
                .stdout(fs::File::create(out.path()).unwrap())
                .status()
                .unwrap();
            assert!(r.success(), "{locale} {flags} {r:?}");
            let got = fs::read_to_string(out.path()).unwrap();
            assert_eq!(
                got, "       1 f1.txt\nsrc/a.rs:2:line FAIL1\n       1 f1.txt\n",
                "{locale} {flags}"
            );
        }
    }
}

#[test]
fn a_failing_source_is_named_and_later_stages_run() {
    let dir = repository();
    let line = "cat gone :: head -n 1 ::: git log -1 --format=%s :: cut -c1-6 ::: wc -l f1.txt";
    let r = batch(dir.path(), &line.split(' ').collect::<Vec<_>>());
    let err = String::from_utf8_lossy(&r.stderr);
    assert_eq!(r.stdout, b"change\n       1 f1.txt\n", "{err}");
    assert_eq!(r.status.code(), Some(1));
    assert!(err.contains("cat before :: returned 1"), "{err}");
    assert!(err.contains("batch stage 1 (cat)"), "{err}");
}

#[test]
fn a_touched_file_is_no_difference() {
    let dir = repository();
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(5000);
    for (n, args) in [
        &["git", "diff", "--name-only"][..],
        &["git", "diff", "--quiet"],
        &["git", "diff", "HEAD", "--name-only"],
    ]
    .iter()
    .enumerate()
    {
        // Another time each round, because a diff may refresh the index.
        let f = fs::File::options()
            .write(true)
            .open(p.join("f3.txt"))
            .unwrap();
        f.set_modified(old + std::time::Duration::from_secs(9 * n as u64))
            .unwrap();
        let r = batch(p, args);
        assert_eq!(
            (r.status.code(), &r.stdout[..]),
            (Some(0), &b""[..]),
            "{args:?}"
        );
    }
}

#[test]
fn settings_from_the_caller_cannot_start_a_program() {
    let dir = repository();
    let p = dir.path();
    let evil = p.join(".git/evil.sh");
    fs::write(
        &evil,
        format!("#!/bin/sh\necho x > '{}'\n", p.join("RAN").display()),
    )
    .unwrap();
    fs::set_permissions(&evil, fs::Permissions::from_mode(0o755)).unwrap();
    for args in [["git", "status"], ["git", "diff"]] {
        let r = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(p)
            .env(
                "GIT_CONFIG_PARAMETERS",
                format!("'core.fsmonitor'='{}'", evil.display()),
            )
            .arg("batch")
            .args(args)
            .output()
            .unwrap();
        assert!(!p.join("RAN").exists(), "{args:?} started a program");
        assert_eq!(r.status.code(), Some(2), "{r:?}");
    }
}
