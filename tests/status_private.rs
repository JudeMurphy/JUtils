#![cfg(target_os = "macos")]
use std::{fs, process::Command};

#[test]
fn private_ignore_rules_cannot_change_read_only_status() {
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
    let control = query();
    assert!(control.status.success());
    assert_eq!(control.stdout, b" M src/a\n");
    fs::write(private.join("marker"), "").unwrap();
    let status = |rule| {
        fs::write(private.join(".gitignore"), rule).unwrap();
        query()
    };
    let visible = status("#\n");
    assert_eq!(visible, status("*\n"));
    assert_eq!(visible, control);

    // Intent to add forces the native reader to decline the index.
    fs::write(root.join("new"), "pending").unwrap();
    git(&["add", "-N", "new"]);
    let blocked = status("#\n");
    assert_eq!(blocked, status("*\n"));
    assert_eq!(blocked.status.code(), Some(2));
    assert!(blocked.stdout.is_empty());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("private"));

    fs::remove_dir_all(private).unwrap();
    assert_eq!(query(), run("/usr/bin/git", &["status", "--porcelain"]));
}
