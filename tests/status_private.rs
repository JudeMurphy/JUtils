#![cfg(target_os = "macos")]
use std::{fs, process::Command};

#[test]
fn private_directory_hands_porcelain_to_git_without_changing_the_answer() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("repo");
    let private = root.join("src/KeYs");
    fs::create_dir_all(&private).unwrap();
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
    let git = |args: &[&str]| assert!(run("/usr/bin/git", args).status.success());
    git(&["init", "-q"]);
    fs::write(root.join("src/a"), "tracked").unwrap();
    git(&["add", "src/a"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@local",
        "commit",
        "-qm",
        "base",
    ]);
    fs::write(root.join("src/a"), "longer than before").unwrap();
    let query = || {
        run(
            env!("CARGO_BIN_EXE_jutils"),
            &["git", "status", "--porcelain"],
        )
    };
    fs::write(private.join("marker"), "").unwrap();
    for rule in ["#\n", "*\n"] {
        fs::write(private.join(".gitignore"), rule).unwrap();
        let expected = run("/usr/bin/git", &["status", "--porcelain"]);
        assert!(expected.status.success());
        assert!(expected.stdout.starts_with(b" M src/a\n"));
        assert_eq!(query(), expected);
    }
}
