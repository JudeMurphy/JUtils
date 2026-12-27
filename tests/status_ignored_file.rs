#![cfg(target_os = "macos")]
use std::{fs, process::Command};

#[test]
fn ignored_regular_file_does_not_hide_public_status() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("repo");
    fs::create_dir_all(root.join("build")).unwrap();
    let run = |bin: &str, args: &[&str]| {
        Command::new(bin)
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .unwrap()
    };
    assert!(run("/usr/bin/git", &["init", "-q"]).status.success());
    fs::write(root.join(".git/info/exclude"), "build/\n").unwrap();
    fs::write(root.join("public.txt"), "changed").unwrap();
    let query = || {
        run(
            env!("CARGO_BIN_EXE_jutils"),
            &["git", "status", "--porcelain"],
        )
    };
    let expected = run("/usr/bin/git", &["status", "--porcelain"]);
    assert!(expected.status.success());
    assert_eq!(expected.stdout, b"?? public.txt\n");
    assert_eq!(query(), expected);
    fs::write(root.join("build/example.PEM"), "").unwrap();
    assert_eq!(run("/usr/bin/git", &["status", "--porcelain"]), expected);
    assert_eq!(query(), expected);
}
