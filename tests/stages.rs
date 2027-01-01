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
    batch_in(root, args, "C")
}
fn batch_in(root: &Path, args: &[&str], locale: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_jutils"))
        .current_dir(root)
        .env("LC_ALL", locale)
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
    "git grep -n FAIL1",
    "git grep -cE line|staged HEAD -- src",
    "git -C src grep --untracked -n line",
    "git grep -p -n changed",
    "awk {print(NF)} f2.txt src/a.rs",
    "diff f2.txt f3.txt",
    "ls -R src",
    "rg --sort=path -n FAIL[12]",
    "rg -n ^line.*FAIL1 src/a.rs",
    "rg --sort=path -l staged .",
    "rg -c -e FAIL1 -e FAIL2 f3.txt",
    "rg --sort=path -vc FAIL1 f2.txt f3.txt",
    "rg -c ^$ f2.txt",
    "rg -vcF line f2.txt",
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
    "head -n5",
    "tail -n +2",
    "tail -n2",
    "cut -c 3-9",
    "cut -c8-",
    "cut -c1-2000",
    "cut -b 2-4",
    "grep -nE FAIL[12]|staged",
    "grep -iv fail",
    "grep -v FAIL1",
    "grep -A1 FAIL2",
    "grep -c .",
    "rg -v FAIL1",
    "rg -c FAIL",
    "rg -i fail1 -A1",
    "sed -n 3,$p",
    "sed -n 1p;3p",
    "cat",
    "sort -r",
    "sort -n",
    "uniq",
    "tail -c 40",
    "tail -c +9",
    "grep -l FAIL",
    "grep -q FAIL1",
    "grep -Hn FAIL1",
    "tr -d :",
];

/// Same bytes as the shell pipeline. The status is the last non-zero one, without SIGPIPE.
fn compare(root: &Path, stage: &[&str], locale: &str) {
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
        .env("LC_ALL", locale)
        .stdin(std::process::Stdio::null())
        .args(["-c", &script])
        .output()
        .unwrap();
    let args = stage.join(" :: ");
    let got = batch_in(root, &args.split(' ').collect::<Vec<_>>(), locale);
    assert_eq!(
        (got.status.code(), String::from_utf8_lossy(&got.stdout)),
        (want.status.code(), String::from_utf8_lossy(&want.stdout)),
        "{locale} {stage:?} stderr {}",
        String::from_utf8_lossy(&got.stderr)
    );
}

#[test]
fn stages_match_the_shell_pipeline() {
    // JUTILS_CASES=3000 for the long comparison.
    let total: usize = std::env::var("JUTILS_CASES").map_or(96, |v| v.parse().unwrap());
    std::thread::scope(|s| {
        for worker in 0..4 {
            s.spawn(move || {
                let dir = repository();
                let root = dir.path();
                // Git status can remove index.lock while another worker's grep walks .git.
                fs::File::create_new(root.join(".git/test-worker"))
                    .expect("each pipeline worker needs its own repository");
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
                    compare(root, &stage, ["C", "en_US.UTF-8"][pick(2)]);
                }
            });
        }
    });
}

#[test]
fn explicit_files_and_pipes_need_no_folder_ignore_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join(".gitconfig"), "[core]\nexcludesFile = ignored\n").unwrap();
    fs::write(root.join("ignored"), "sample\n").unwrap();
    fs::write(root.join("sample"), "one\ntwo\n").unwrap();
    for locale in ["C", "en_US.UTF-8"] {
        let out = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("PATH", root)
            .env("LC_ALL", locale)
            .args("batch rg -n two sample :: head -1 ::: cat sample :: rg one".split_whitespace())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"2:two\none\n");
        assert!(out.stderr.is_empty());
    }
}

/// Counted, not timed: with a limit of one process nothing can be started.
#[test]
fn a_chain_of_common_filters_starts_no_program() {
    use std::os::unix::process::CommandExt;
    let dir = repository();
    let alone = |stage: &str, locale: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jutils"));
        command
            .current_dir(dir.path())
            .env("LC_ALL", locale)
            .arg("batch")
            .args(stage.split(' '));
        // SAFETY: setrlimit may be called between fork and exec.
        unsafe {
            command.pre_exec(|| {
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
        command.output().unwrap()
    };
    fs::write(
        dir.path().join("accents"),
        "caf\u{e9} \u{65e5}\u{672c}\nna\u{ef}ve\nx\n",
    )
    .unwrap();
    for locale in ["C", "en_US.UTF-8"] {
        for stage in [
            "cat accents :: cut -c1-4 :: head -2",
            "cut -c3-6 accents",
            "cat src/a.rs :: cut -c1-8 :: head -n 3",
            "cat f2.txt :: cut -c20-30 :: tail -n 2",
            "sed -n 1,5p f3.txt :: grep -n FAIL1",
            "grep -n line f3.txt :: grep -v FAIL1 :: head -2",
            "cat f2.txt :: grep -nE FAIL[01] :: tail -1",
            "cat f2.txt :: rg -n FAIL1 :: wc -l",
            "rg line f2.txt :: head -n 1",
            "rg -c line f2.txt :: head -1",
            "rg -nF line f2.txt :: head -3 :: tail -1",
            "rg -nvF absent f2.txt :: head -2",
            "rg -n -C 1 FAIL1 f2.txt :: head -3",
            // Parallel ripgrep can otherwise emit either file first.
            "rg --sort=path -nF line f2.txt f3.txt :: head -2",
            "rg --sort=path line src :: wc -l :: head -n 1",
            "tail -n 3 f4.txt :: sed -n 2,$p",
            "sort f2.txt :: head -n 2",
            "uniq f2.txt :: tail +2",
            "sed -n /FAIL1/,/FAIL2/p f2.txt :: wc -l",
            "cat f2.txt :: sort -r :: uniq -c :: tail -n 1",
            "cat accents :: sed -n /ve/,+1p :: grep -c x",
            "git show HEAD:f2.txt :: cut -d : -f 1 :: head -n 2",
            "git log -3 --format=%s :: rg 4",
            "cat accents :: sort :: uniq -c",
            "cat accents :: rev :: tail -c 5",
            "cat f2.txt :: sort -r :: grep -Hn FAIL1",
            "cat f2.txt :: cut -c1-3 :: sort -u :: grep -q lin",
            "wc -l f1.txt f2.txt :: sort -n :: tail -1",
        ] {
            let own = alone(stage, locale);
            assert_eq!(own.status.code(), Some(0), "{locale} {stage} {own:?}");
            assert_eq!(own.stderr, b"", "{stage}");
            compare(dir.path(), &stage.split(" :: ").collect::<Vec<_>>(), locale);
        }
        for stage in [
            // The limit works: this one needs a program.
            "cat f2.txt :: sort -k 2",
            // A folder is searched by programs, so that `head` can stop them.
            "rg line src :: head -n 2",
            "rg line :: cut -c1-9 :: head -n 2",
            "grep -rn line src :: head -n 2",
        ] {
            assert_ne!(alone(stage, locale).status.code(), Some(0), "{stage}");
        }
    }
}

/// Without a program that only reads, a stage that this one cannot answer is refused.
#[test]
fn a_chain_refuses_what_it_can_only_answer_itself() {
    let dir = repository();
    let p = dir.path();
    fs::write(p.join("zero"), b"a \0 b\nline c\n").unwrap();
    let before = fs::read(p.join("f2.txt")).unwrap();
    for stage in [
        &["sort", "-o", "out", "f2.txt", "::", "wc", "-l"][..],
        &["sort", "-oout", "f2.txt", "::", "wc", "-l"],
        &["uniq", "f2.txt", "out", "::", "wc", "-l"],
        &["sed", "-n", "/line/w out", "f2.txt", "::", "wc", "-l"],
        &["sed", "-i", "", "s/line/x/", "f2.txt", "::", "wc", "-l"],
        &["cat", "f2.txt", "::", "sed", "-n", "/line/w out"],
        &["cat", "f2.txt", "::", "sort", "-o", "out"],
        &["cat", "f2.txt", "::", "tee", "out"],
        &["touch", "out", "::", "wc", "-l"],
    ] {
        for locale in ["C", "en_US.UTF-8"] {
            let r = Command::new(env!("CARGO_BIN_EXE_jutils"))
                .current_dir(p)
                .env("LC_ALL", locale)
                .arg("batch")
                .args(stage)
                .output()
                .unwrap();
            assert_eq!(
                (r.status.code(), &r.stdout[..]),
                (Some(2), &b""[..]),
                "{stage:?}"
            );
            assert!(!p.join("out").exists(), "{stage:?}");
        }
    }
    assert_eq!(fs::read(p.join("f2.txt")).unwrap(), before);
}

#[test]
fn a_late_binary_marker_cancels_the_entire_literal_count() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = b"needle\nother\n".repeat(175_000);
    data.extend_from_slice(b"\0needle\n");
    fs::write(dir.path().join("log"), data).unwrap();
    for search in ["rg -cF needle log", "rg -vcF needle log"] {
        compare(dir.path(), &[search], "C");
    }
}

/// A text that is too large, binary or not in the locale goes to the program.
#[test]
fn a_chain_hands_unusual_text_to_the_programs() {
    let dir = repository();
    let large: String = (0..700_000)
        .map(|i| format!("line {i} caf\u{e9}\n"))
        .collect();
    fs::write(dir.path().join("large"), &large).unwrap();
    fs::write(dir.path().join("middle"), &large[..100_000]).unwrap();
    assert!(large.len() > 8 << 20);
    fs::write(dir.path().join("wrong"), b"a \xff b\nline c\n").unwrap();
    fs::write(dir.path().join("zero"), b"a \0 b\nline c\n").unwrap();
    fs::write(dir.path().join("open"), "caf\u{e9}\nline").unwrap();
    fs::write(dir.path().join("empty"), "").unwrap();
    for locale in ["C", "en_US.UTF-8"] {
        for file in ["large", "middle", "wrong", "zero", "open", "empty", "gone"] {
            for filter in [
                "head -n 1",
                "cut -c1-3",
                "cut -c2-9",
                "wc -l",
                "tail -n 1",
                "grep -n line",
                "grep -v line",
                "rg -n line",
                "rg -c a",
                "sed -n 2p",
                "cut -d : -f 1",
                "rev",
                "sort -r",
                "sort -n",
                "uniq -c",
                "tail -c 9",
                "grep -q line",
            ] {
                // Such text ends `cut` and `rev` of macOS in the middle with an error.
                // One size is enough for the slow ones.
                if file == "large" && !filter.starts_with(['h', 'c', 'w']) {
                    continue;
                }
                if file == "wrong" && locale != "C" && !filter.starts_with(['h', 't']) {
                    continue;
                }
                compare(
                    dir.path(),
                    &[&format!("cat {file}"), filter, "wc -c"],
                    locale,
                );
            }
        }
    }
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
        "cat f1.txt :: awk {getline;print}",
        "cat f1.txt :: awk {print} f2.txt",
        "awk BEGIN{print(ENVIRON[1])} f1.txt",
        "awk -f f1.txt f2.txt",
        "awk {print} f1.txt x=1",
        "awk {print} /dev/stdin",
        "git grep -O x",
        "git grep -Oless x",
        "git grep --open-files-in-pager=less x",
        "git grep --textconv x",
        "git grep --ext-grep x",
        "git grep -nf f1.txt",
        "git grep --no-index x",
        "rg --hostname-bin=touch x src",
        "rg --hostname-bin touch x src",
        "rg --search-zip x src",
        "diff src src",
        "diff f1.txt src",
        "diff -l f1.txt f2.txt",
        "diff --paginate f1.txt f2.txt",
        "diff -r src src",
        "diff f1.txt -",
        "diff f1.txt /dev/stdin",
        "cat f1.txt :: diff f1.txt f2.txt",
        "sed -n /a/wout f1.txt",
        "sed -n /a/p;wout f1.txt",
        "sed -n /a/{p;wout f1.txt",
        "sed -n /[[.].]/p;/x]/wout f1.txt",
        "sed -n /[a/]/p;wout f1.txt",
        "sed -n /a\\/p;wout/p;wout f1.txt",
        "sed -n -e p -e wout f1.txt",
        "sed s/a/b/wout f1.txt",
        "sed /a/rf2.txt f1.txt",
        "sed :a;ba f1.txt",
        "sed -i.out p f1.txt",
        "sed -n p -i.out f1.txt",
        "sort f1.txt -o out",
        "nl f1.txt f2.txt",
        "uniq -c f1.txt out",
        "cut -c1 /dev/stdin",
        "sort -k1",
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

/// Agents start with the `PATH` of macOS alone, where Homebrew's ripgrep is not found.
const PATH: &str = "/usr/bin:/bin";
const LOCALES: [&str; 2] = ["C", "en_US.UTF-8"];

/// Folders, names with spaces, empty, binary, damaged and long files.
fn project() -> tempfile::TempDir {
    let dir = repository();
    let p = dir.path();
    fs::create_dir_all(p.join("a b/deep er")).unwrap();
    fs::write(p.join("a b/c d.py"), PYTHON).unwrap();
    fs::write(p.join("a b/deep er/x.vue"), "a.scroll\nscroll caf\u{e9}\n").unwrap();
    fs::write(p.join("tabs"), "1\tupload\t3\n2\tbuild\t4\n3\tno\t5").unwrap();
    fs::write(p.join("empty"), "").unwrap();
    fs::write(p.join("zero"), b"def a\0b\nx\n").unwrap();
    fs::write(p.join("wrong"), b"def a \xff b\nx)\n").unwrap();
    // Over the 8 MiB that JUtils keeps in memory, in few lines.
    let row = format!("def row (x) caf\u{e9} {}\n) end\n", "-".repeat(200));
    fs::write(p.join("large"), row.repeat(40_000)).unwrap();
    git(p, &["add", "a b", "tabs"]);
    dir
}
const PYTHON: &str = "import os\n\n\ndef first(a):\n    return a\n\n\nclass Slot:\n    x = 1\n\n\n\
SIGNED_READS = (\n    \"caf\u{e9}\",\n)\n\n\ndef second(b):\n    return first(b)\n";

fn agent(root: &Path, locale: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_jutils"))
        .current_dir(root)
        .env("LC_ALL", locale)
        .env("PATH", PATH)
        .args(args)
        .output()
        .unwrap()
}
fn ripgrep() -> Option<String> {
    let path = std::env::var("PATH").unwrap();
    let dirs = path
        .split(':')
        .chain(["/opt/homebrew/bin", "/usr/local/bin"]);
    dirs.map(|dir| format!("{dir}/rg"))
        .find(|rg| Path::new(rg).is_file())
}
fn text(r: &Output) -> (Option<i32>, String, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (r.status.code(), text(&r.stdout), text(&r.stderr))
}

/// What agents wrote on 2027-01-01 and a batch refused, with the edges of each form.
#[test]
fn a_read_that_a_batch_refused_is_the_same_as_alone() {
    let dir = project();
    let p = dir.path();
    let files = [
        "a b/c d.py",
        "f2.txt",
        "tabs",
        "empty",
        "zero",
        "wrong",
        "large",
        "gone",
        "a b",
    ];
    let scripts = [
        "/SIGNED_READS = /,/^)/p",
        "/^class Slot\\b/,/^class /p;/^def second\\b/,/^class /p",
        "/^def/{=;p;}",
        "/[[:space:]]x/,+1p",
        "/caf\\w/I!d",
        "2q",
    ];
    let mut cases: Vec<Vec<&str>> = Vec::new();
    for file in files {
        // One long file is enough for the slow ones.
        let some = if file == "large" { 1 } else { scripts.len() };
        cases.extend(scripts[..some].iter().map(|s| vec!["sed", "-n", *s, file]));
        cases.push(vec!["sed", "/x/d", file]);
        cases.push(vec!["sed", "-nE", "/(def|class) /p", file]);
        cases.push(vec![
            "sed",
            "-ne",
            "/def\\b/p",
            "-e",
            "/x/,$p",
            file,
            "f1.txt",
        ]);
        cases.push(vec!["wc", "-l", "f1.txt", file, "src"]);
        cases.push(vec!["cat", file, "src", "f1.txt"]);
        cases.push(vec!["head", "-n", "1", file, "src", "f1.txt"]);
        cases.push(vec!["tail", "-n", "1", "src", file]);
        cases.push(vec!["grep", "-n", "def", "src", file, "f1.txt"]);
        cases.push(vec!["awk", "-F\\t", "{print NF}", file]);
        cases.push(vec![
            "awk",
            "-F",
            "\t",
            "-v",
            "n=2",
            "$1 > 1 {print $n, $1/2}",
            file,
        ]);
        // The limits of a long file are in the tools above.
        if file == "large" {
            continue;
        }
        cases.push(vec!["sort", "-t", " ", "-k2", file]);
        cases.push(vec!["cut", "-d", " ", "-f2", file, "f1.txt"]);
        if file != "a b" {
            cases.push(vec!["diff", "-u", "-L", "a", "-L", "b", file, "f2.txt"]);
            cases.push(vec!["diff", file, "f2.txt"]);
        }
    }
    for args in [
        &["ls", "-R"][..],
        &["ls", "-R", "a b", "src"],
        &["ls", "-R", "a b", "gone", "f1.txt"],
        &["ls", "-laR", "a b"],
        &["ls", "-R", "gone"],
        &["git", "grep", "-nE", "def|FAIL1", "--", "*.py"],
        &["git", "grep", "-nEi", "FIRST|slot|x", "--", "*.py"],
        &["git", "grep", "-n", "zzz"],
        &["git", "grep", "-c", "line", "--", "src", "a b"],
        &["git", "grep", "-l", "-e", "upload", "--or", "-e", "first"],
        &["git", "-C", "src", "grep", "-n", "-A1", "FAIL1"],
        &["git", "grep", "-n", "("],
        &["git", "grep", "-n", "x", "nobranch", "--"],
        &["git", "grep", "-n", "line", "HEAD~1", "--", "f1.txt"],
    ] {
        cases.push(args.to_vec());
    }
    if ripgrep().is_some() {
        for args in [
            &["rg", "--sort=path", "-rn", "-i", "def", "a b", "f2.txt"][..],
            &[
                "rg",
                "--sort=path",
                "-rn",
                "",
                "--files-with-matches",
                "first",
                "a b",
                "src",
            ],
            &[
                "rg",
                "-n",
                "a\\.scroll",
                "a b",
                "--type-add",
                "vue:*.vue",
                "-t",
                "vue",
                "-g",
                "!**/t/**",
            ],
            &[
                "rg",
                "--sort=path",
                "-n",
                "-w",
                "-C1",
                "first|(line) 3",
                "a b",
                "src",
            ],
            &["rg", "--sort=path", "-n", "x", "gone", "a b"],
            &["rg", "-n", "(", "src"],
        ] {
            cases.push(args.to_vec());
        }
    }
    std::thread::scope(|scope| {
        for (n, locale) in [0, 1, 2, 3].map(|n| (n, LOCALES[n % 2])) {
            let cases = cases.iter().skip(n / 2).step_by(2);
            scope.spawn(move || {
                for case in cases {
                    let program = match case[0] {
                        "rg" => ripgrep().unwrap(),
                        "cat" | "ls" => format!("/bin/{}", case[0]),
                        tool => format!("/usr/bin/{tool}"),
                    };
                    let want = Command::new(program)
                        .current_dir(p)
                        .env("LC_ALL", locale)
                        .stdin(std::process::Stdio::null())
                        .args(&case[1..])
                        .output()
                        .unwrap();
                    let got = agent(p, locale, &[&["batch"], &case[..]].concat());
                    assert!(
                        got.status.code() == want.status.code()
                            && got.stdout == want.stdout
                            && got.stderr == want.stderr,
                        "{locale} {case:?}\n{:?}\n{:?}",
                        text(&got),
                        text(&want)
                    );
                }
            });
        }
    });
}

#[test]
fn a_batch_shows_the_function_around_a_hit() {
    let dir = project();
    let p = dir.path();
    let block = ["grep", "--block", "-nF"];
    for locale in LOCALES {
        for rest in [
            &["def second", "a b/c d.py"][..],
            &["first(", "a b/c d.py", "f1.txt"],
            &["zzz", "a b/c d.py"],
            &["def", "gone", "a b/c d.py"],
            &["def", "zero"],
            &["def", "a b"],
            &["def", "empty"],
            &["def"],
        ] {
            let alone = agent(p, locale, &[&block, rest].concat());
            let got = agent(p, locale, &[&["batch"], &block[..], rest].concat());
            assert_eq!(text(&got), text(&alone), "{locale} {rest:?}");
        }
        let line = "batch wc -l f1.txt ::: grep --block -n FAIL1 f2.txt :: head -n 2 :: cut -c1-9";
        let all = format!("{line} ::: grep --block zzz f1.txt ::: tail -n 1 f1.txt");
        let (code, out, err) = text(&agent(p, locale, &all.split(' ').collect::<Vec<_>>()));
        assert_eq!(out, "       1 f1.txt\nf2.txt-1-\nf2.txt:2:\nstaged\n");
        assert_eq!(code, Some(1));
        assert_eq!(err, "jutils: batch stage 3 (grep) returned non-zero\n");
    }
}

/// The same answers after `::`, where the text comes from memory or from a program.
#[test]
fn refused_filters_match_the_shell_pipeline() {
    let dir = project();
    let mut sources = vec![
        "cat f2.txt",
        "cat zero",
        "cat wrong",
        "ls -laR src",
        "ls gone",
        "git grep -n line src",
        "git grep zzz",
        "awk {print($2)} f2.txt",
        "diff f1.txt f2.txt",
        "cat src",
    ];
    if Command::new("rg").arg("--version").output().is_ok() {
        sources.push("rg -n --sort=path (line|x).*FAIL1 src f2.txt");
    }
    std::thread::scope(|scope| {
        for (n, source) in sources.iter().enumerate() {
            let root = dir.path();
            scope.spawn(move || {
                for filter in [
                    "awk {print($1)}",
                    "awk -F: {print($2),NR}",
                    "awk END{print(NR)}",
                    "sed -n /FAIL1\\b/p",
                    "sed /FAIL/d",
                    "wc -l",
                ] {
                    compare(root, &[source, filter], LOCALES[n % 2]);
                    compare(root, &[source, filter, "tail -n 2"], LOCALES[(n + 1) % 2]);
                }
            });
        }
    });
}

/// A search for which only ripgrep has the answer, from a shell without Homebrew in its `PATH`.
#[test]
fn ripgrep_is_found_without_homebrew_in_the_path() {
    let dir = project();
    let p = dir.path();
    let line = [
        "batch",
        "rg",
        "-n",
        "-g",
        "*.py",
        "def|class.*t",
        "a b",
        "::",
        "head",
        "-n",
        "1",
    ];
    // Without ripgrep this program reads the folder itself.
    let (code, out, err) = text(&agent(p, "C", &line));
    assert_eq!(
        (code, &out[..], &err[..]),
        (Some(0), "a b/c d.py:4:def first(a):\n", "")
    );
    if ripgrep().is_none() {
        return;
    }
    let alone = agent(p, "C", &["rg", "-rn", "first", "a b/c d.py"]);
    assert_eq!(alone.stdout, b"def n(a):\n    return n(b)\n");
    // The one in `PATH` comes first.
    let bin = p.join("rg");
    fs::write(&bin, "#!/bin/sh\necho own\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let r = Command::new(env!("CARGO_BIN_EXE_jutils"))
        .current_dir(p)
        .env("PATH", p)
        .args(["batch", "rg", "-rn", "first", "a b"])
        .output()
        .unwrap();
    assert_eq!(r.stdout, b"own\n");
}

/// awk refuses these itself, after the files are known and before it runs.
#[test]
fn awk_in_a_batch_writes_nothing_and_starts_nothing() {
    let dir = project();
    let p = dir.path();
    for program in [
        "{print > \"out\"}",
        "{print >> \"out\"}",
        "{printf \"x\" > \"out\"}",
        "{print $1, $2 > (\"o\" \"ut\")}",
        "{print | \"touch out\"}",
        "{printf(\"x\") | \"cat > out\"}",
        "BEGIN {system(\"touch out\")}",
        "function f(x) {return system(x)} BEGIN {f(\"touch out\")}",
        "/a/ {print > \"/dev/stderr\"}",
    ] {
        for line in [
            &["awk", program, "f1.txt"][..],
            &["cat", "f1.txt", "::", "awk", program],
            &["awk", "-F:", "-v", "a=b", program, "f1.txt", "::", "cat"],
        ] {
            let all = [&["batch"], line, &[":::", "cat", "f1.txt"]].concat();
            let (code, out, err) = text(&agent(p, "C", &all));
            assert_eq!((code, &out[..]), (Some(2), "staged\n"), "{line:?}");
            assert!(err.contains("is unsafe"), "{line:?} {err}");
            assert!(!p.join("out").exists(), "{line:?}");
        }
    }
}

#[test]
fn a_refusal_names_the_reason_and_what_works() {
    let dir = project();
    let p = dir.path();
    let fifo = std::ffi::CString::new(p.join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: the name ends with a zero byte.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    for (line, reason) in [
        (
            "find . -delete",
            "-delete, a batch only reads: list the names with -print, then run this command separately",
        ),
        (
            "find . -name x -exec rm {} ;",
            "-exec, a batch only reads: list the names with -print, then run this command separately",
        ),
        (
            "tee x",
            "tee, this form is not one of its reads, run this command separately",
        ),
        (
            "cat f1.txt :: tee out",
            "tee after ::, here work head, tail, cut, wc, sort, uniq, tr, nl, cat, rev, awk, sed, grep and rg",
        ),
        (
            "/opt/homebrew/bin/git diff f1.txt",
            "/opt/homebrew/bin/git, write git without its folder",
        ),
        (
            "sed -i.bak p f1.txt",
            "-i.bak, a batch writes no file, use jutils edit",
        ),
        (
            "sed -n 1wout f1.txt",
            "1wout, only addresses with p, d, q or = work here, such as /A/,/B/p",
        ),
        (
            "cat f1.txt :: sed s/a/b/",
            "s/a/b/ after ::, only addresses with p, d, q or = work here, such as /A/,/B/p",
        ),
        (
            "sort -o out f1.txt",
            "-o, a batch writes no file, redirect the output of a separate command",
        ),
        (
            "uniq f1.txt out",
            "out, a second name is an output file, redirect the output of a separate command",
        ),
        (
            "rg -nE a|b src",
            "-nE, -E of rg names an encoding, leave it out: rg knows such patterns anyway",
        ),
        ("rg -f f1.txt src", "-f, write each pattern with -e"),
        ("grep -nf f1.txt f2.txt", "-nf, write each pattern with -e"),
        (
            "grep x -",
            "-, a batch reads no standard input, name the file",
        ),
        (
            "cat f1.txt :: grep x f2.txt",
            "f2.txt after ::, a filter reads the text before ::, name no file",
        ),
        ("cat pipe", "pipe, it is neither a file nor a folder"),
        ("sed -n 1p pipe", "pipe, it is neither a file nor a folder"),
        (
            "wc -l f1.txt /dev/stdin",
            "/dev/stdin, it is neither a file nor a folder",
        ),
        (
            "git push",
            "push, only status, diff, log, show, rev-parse and grep work here",
        ),
        ("git grep -O x", "-O, run this command separately"),
        ("git log --format=%G?", "%G?, run this command separately"),
        (
            "awk -f f1.txt f2.txt",
            "-f, write the program as an argument",
        ),
        (
            "awk {print(ENVIRON[1])} f2.txt",
            "ENVIRON, pass the value with -v NAME=VALUE",
        ),
        (
            "diff src src",
            "src, only two files work here, run this command separately",
        ),
        (
            "cat",
            "a pattern or a file name is missing, a batch reads no standard input",
        ),
    ] {
        // The stages beside it run as before.
        let all = format!("batch head -n 1 f1.txt ::: {line} ::: cat f1.txt");
        let (code, out, err) = text(&agent(p, "C", &all.split(' ').collect::<Vec<_>>()));
        assert_eq!((code, &out[..]), (Some(2), "staged\nstaged\n"), "{line}");
        let tool = line.split(' ').next().unwrap();
        let want = format!("jutils: batch stage 2 ({tool}) unavailable: {reason}\n");
        assert_eq!(err, want, "{line}");
    }
    assert!(!p.join("out").exists() && p.join("f1.txt").exists());
}

/// A reader that leaves ends the programs of a batch too.
#[test]
fn a_closed_pipe_ends_a_batch() {
    use std::io::Read;
    let dir = project();
    for line in [
        "awk {print} large ::: cat large",
        "sed /zzz/d large ::: cat large",
        "ls -R src ::: cat large :: awk {print}",
        "git grep -n line ::: cat large :: sed /zzz/d",
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(dir.path())
            .arg("batch")
            .args(line.split(' '))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut out = child.stdout.take().unwrap();
        out.read_exact(&mut [0; 4]).unwrap();
        drop(out);
        let done =
            wait_timeout::ChildExt::wait_timeout(&mut child, std::time::Duration::from_secs(20));
        if done.unwrap().is_none() {
            child.kill().unwrap();
            panic!("{line} goes on without a reader");
        }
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
fn last_matches_preview_avoids_delegating_when_numbered_hits_exceed_eight_mib() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("log"), b"hit\n".repeat(1 << 20)).unwrap();
    for suffix in ["tail -2 :: cut -c1-9", "cut -c1-9 :: tail -n 2"] {
        let result = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(root)
            .env_clear()
            .env("PATH", root)
            .env("LC_ALL", "C")
            .args(["batch", "rg", "-n", "^hit$", "log", "::"])
            .args(suffix.split(' '))
            .output()
            .unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{result:?}"
        );
        assert_eq!(result.stdout, b"1048575:h\n1048576:h\n");
    }
}

#[test]
fn five_clipped_hits_in_an_eight_mib_log_do_not_report_a_miss() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let row = "log entry with enough text for a preview.......................\n";
    assert_eq!(row.len(), 64);
    fs::write(root.join("log"), row.repeat(1 << 17)).unwrap();
    let wanted: String = (1..=5).map(|i| format!("{i}:{}\n", &row[..18])).collect();
    // The numbered matches cross 8 MiB. Model rg returning 1 on an early pipe close.
    let bin = root.join("rg");
    fs::write(&bin, format!("#!/bin/sh\nprintf '%s' '{wanted}'\nexit 1\n")).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let args = "rg -n entry|warning log :: cut -c1-20 :: head -5";
    for locale in ["C", "en_US.UTF-8"] {
        let result = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(root)
            .env_clear()
            .env("LC_ALL", locale)
            .env("PATH", root)
            .arg("batch")
            .args(args.split(' '))
            .output()
            .unwrap();
        assert_eq!(result.stdout, wanted.as_bytes());
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{locale} {result:?}"
        );
    }
}

#[test]
fn rg_large_tail_reads_through_eof_while_head_and_unusual_paths_keep_pipe_status() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bin = root.join("rg");
    // Reproduce an early pipe close deterministically, independent of pipe capacity.
    fs::write(
        &bin,
        "#!/bin/sh\nprintf '1:foo\\n2:foo\\n3:foo\\n'\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let mut log = fs::File::create(root.join("log")).unwrap();
    let mut block = b"foo\n".repeat(1 << 18);
    // All sparse hits start on a 128 KiB read boundary.
    for part in block.as_chunks_mut::<{ 256 << 10 }>().0 {
        part[..3].copy_from_slice(b"bar");
    }
    for _ in 0..65 {
        log.write_all(&block).unwrap();
    }
    let run = |path: &str, filter: &str, query: &str| {
        Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(root)
            .env_clear()
            .env("PATH", root)
            .env("LC_ALL", "C")
            .args(["batch", "rg", "-n", query, path, "::", filter, "-3"])
            .output()
            .unwrap()
    };
    let delegated = |path, filter| {
        let r = run(path, filter, "foo|bar");
        assert_eq!(r.stdout, b"1:foo\n2:foo\n3:foo\n");
        assert_eq!(r.status.code(), Some(1), "{path}: {r:?}");
        assert!(String::from_utf8_lossy(&r.stderr).contains("rg before :: returned 1"));
    };
    delegated("log", "head");
    for (query, expected) in [
        ("foo|bar", "17039358:foo\n17039359:foo\n17039360:foo\n"),
        ("bar|baz", "16842753:bar\n16908289:bar\n16973825:bar\n"),
    ] {
        let r = run("log", "tail", query);
        assert_eq!(r.stdout, expected.as_bytes(), "{query}");
        assert!(r.status.success() && r.stderr.is_empty(), "{r:?}");
    }
    // Even after 64 MiB, a NUL must hand the entire result back to ripgrep.
    log.write_all(b"\0").unwrap();
    delegated("log", "tail");
    log.set_len(4096).unwrap();
    for path in ["././log", ".//log"] {
        delegated(path, "head");
        delegated(path, "tail");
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
