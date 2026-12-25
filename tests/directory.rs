use std::{env, fs, os::unix::fs::symlink, process::Command};

#[cfg(target_os = "macos")]
fn check_find(root: &std::path::Path, args: &[&str], fast: bool) {
    let bin = env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into());
    let bin = fs::canonicalize(bin).unwrap();
    let run = |cmd: &mut Command| {
        cmd.current_dir(root)
            .env_clear()
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .unwrap()
    };
    let batch = run(Command::new(&bin).args(["batch", "find"]));
    let want = run(&mut Command::new("/usr/bin/find"));
    if fast {
        assert!(want.status.success());
        assert_eq!(batch, want, "{args:?}");
    } else {
        assert_eq!(batch.status.code(), Some(2), "{args:?}");
        assert!(batch.stdout.is_empty(), "{args:?}");
        assert_eq!(run(Command::new(bin).arg("find")), want, "{args:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn physical_find_matches_including_sibling_order_and_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let tree = root.join("tree.rs");
    for folder in [
        "alpha",
        "beta",
        ".hidden",
        "beta/src.rs",
        "beta/one",
        "alpha/sub",
    ] {
        let dir = tree.join(folder);
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "a.rs",
            "a\nb.rs",
            "é.rs",
            ".rs",
            ".dot.rs",
            "Cargo.toml",
            "src.txt",
        ] {
            fs::File::create(dir.join(name)).unwrap();
        }
    }
    symlink("alpha", tree.join("linked.rs")).unwrap();
    symlink("..", tree.join("alpha/cycle.rs")).unwrap();
    symlink("missing", tree.join("broken.rs")).unwrap();
    symlink("alpha/a.rs", tree.join("file.rs")).unwrap();
    let compare = || {
        for args in [
            &["tree.rs", "-name", "*.rs", "-type", "f"][..],
            &["./tree.rs", "-type", "f", "-name", "Cargo.toml", "-print"],
            &["tree.rs", "-name", "*.rs", "-print"],
            &[".", "-name", "*"],
            &["tree.rs", "-name", "tree.rs"],
            &["tree.rs", "-name", "missing.rs", "-type", "f"],
            &["tree.rs", "-name", "*.rs", "-type", "l"],
            &["tree.rs", "-type", "f", "-print0"],
            &["tree.rs", "-type", "d"],
            &["tree.rs", "-maxdepth", "2", "-name", "*.rs", "-print0"],
            &["tree.rs", "-maxdepth", "1", "-type", "d"],
            &["tree.rs"],
        ] {
            check_find(root, args, true);
        }
    };
    compare();
    fs::rename(tree.join("alpha/sub"), tree.join("beta/moved")).unwrap();
    fs::File::create(tree.join("alpha/new.rs")).unwrap();
    compare();
    for args in [
        &["tree.rs", "-name", "a?.rs"][..],
        &["tree.rs", "-name", "[a-z]*.rs"],
        &["tree.rs/linked.rs", "-name", "*.rs"],
        &["missing", "-name", "*.rs"],
        &["tree.rs", "-name", "*.rs", "-type", "p"],
    ] {
        check_find(root, args, false);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn physical_find_delegates_without_leaking_early_matches() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("tree/child");
    fs::create_dir_all(&path).unwrap();
    fs::File::create(path.join("inside.rs")).unwrap();
    let args = ["tree", "-name", "*"];
    if unsafe { libc::geteuid() } != 0 {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        check_find(root, &args, false);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::create_dir_all(path.join("sub/".repeat(66))).unwrap();
    check_find(root, &args, false);
}

#[test]
fn directory_order_across_readdir_buffers() {
    let root = tempfile::tempdir().unwrap();
    let tree = root.path().join("tree");
    fs::create_dir(&tree).unwrap();
    for i in 0..1024 {
        fs::File::create(tree.join(format!("source-module-{i:04}.rs"))).unwrap();
    }
    for name in ["a", "a\t", "a\n", ".hidden", "é", "a b", "z"] {
        fs::File::create(tree.join(name)).unwrap();
    }
    fs::create_dir(tree.join("sub")).unwrap();
    symlink("a", tree.join("link")).unwrap();
    symlink("absent", tree.join("broken")).unwrap();
    let bin = env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into());
    let bin = fs::canonicalize(bin).unwrap();
    for (tool, args) in [
        ("ls", &["-1", "tree"][..]),
        ("ls", &["-1A", "tree"]),
        ("ls", &["-a", "tree"]),
        ("ls", &["-A", "tree"]),
        ("ls", &["tree"]),
        ("ls", &["-a"]),
        ("ls", &[]),
        ("find", &["tree", "-maxdepth", "1", "-type", "f", "-print"]),
    ] {
        let run = |cmd: &mut Command| {
            cmd.current_dir(root.path())
                .env_clear()
                .env("LC_ALL", "C")
                .args(args)
                .output()
                .unwrap()
        };
        let native = if tool == "ls" {
            "/bin/ls"
        } else {
            "/usr/bin/find"
        };
        let want = run(&mut Command::new(native));
        let got = run(Command::new(&bin).args(["batch", tool]));
        assert!(want.status.success());
        assert_eq!(got, want);
    }
}
