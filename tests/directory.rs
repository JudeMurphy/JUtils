use std::{env, fs, os::unix::fs::symlink, process::Command};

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
