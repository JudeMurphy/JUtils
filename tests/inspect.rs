//! Exercise native fallbacks and the explicit read-only path separately.
use std::{
    env, fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output},
};
#[path = "../tools/seed.rs"]
mod seed;

fn call(dir: &Path, tool: &str, args: &[&str], mode: &str) -> Output {
    let bin = env::var_os("JUTILS")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into())
        .canonicalize()
        .unwrap();
    let mut cmd = if mode == "native" {
        Command::new(if tool == "diff" {
            "/usr/bin/diff"
        } else {
            "/bin/ps"
        })
    } else {
        let mut cmd = Command::new(bin);
        if mode == "batch" {
            cmd.arg("batch");
        }
        cmd.arg(tool);
        cmd
    };
    cmd.current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .unwrap()
}

fn check(dir: &Path, tool: &str, args: &[&str], fast: bool) {
    let native = call(dir, tool, args, "native");
    for mode in if fast {
        &["batch", "direct"][..]
    } else {
        &["direct"][..]
    } {
        let got = call(dir, tool, args, mode);
        if got != native {
            panic!(
                "{tool} {args:?} {mode}: {:?} {:?} != {:?} {:?}, stderr {:?} vs {:?}",
                got.status,
                String::from_utf8_lossy(&got.stdout[..got.stdout.len().min(240)]),
                native.status,
                String::from_utf8_lossy(&native.stdout[..native.stdout.len().min(240)]),
                got.stderr,
                native.stderr
            )
        }
    }
}

#[test]
fn ps_numeric_fields_and_delegation() {
    let dir = tempfile::tempdir().unwrap();
    let pid = std::process::id().to_string();
    for fields in [
        "pid",
        "pid=",
        "pgid=",
        "uid,gid",
        "ppid=",
        "pid=,ppid=,pgid=",
        "pid,ppid,pgid,uid,gid",
        "pid,pid",
    ] {
        check(dir.path(), "ps", &["-p", &pid, "-o", fields], true);
        check(dir.path(), "ps", &["-o", fields, "-p", &pid], true);
    }
    for args in [
        ["-p", "100000", "-o", "pid="],
        ["-p", &pid, "-o", "command="],
        ["-p", &pid, "-o", "pid=,ppid"],
        ["-p", &pid, "-o", "unknown"],
        ["-p", "1", "-o", "pid="],
    ] {
        check(dir.path(), "ps", &args, false);
    }
}

#[test]
fn diff_byte_and_hunk_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    symlink("left", root.join("link")).unwrap();
    let right = root.join("right file");
    for (x, y) in [
        ("", ""),
        ("", "\n"),
        ("a\n", ""),
        ("a\nb\nc\n", "a\nb\n"),
        ("a\n", "a\nb\nc\n"),
        ("a\nb\n", "a\nx\nb\n"),
        ("a\n\n", "a\nZ\n"),
        ("а\n🍎\n", "a\n🍎\n"),
        ("first\n222\nthird\n", "first\n333\n444\nthird\n"),
        ("x\r\n", "x\n"),
    ] {
        fs::write(root.join("left"), x).unwrap();
        fs::write(&right, y).unwrap();
        for opts in [
            &[][..],
            &["-u"],
            &["-q"],
            &["-s"],
            &["-qs"],
            &["-u", "-L", "old", "-L", "new"],
        ] {
            check(
                root,
                "diff",
                &[opts, &["link", "right file"]].concat(),
                true,
            );
        }
    }
    for size in [
        15,
        16,
        17,
        255,
        256,
        16383,
        16384,
        131071,
        131072,
        131073,
        2 << 20,
    ] {
        let mut bytes = b"head\n".repeat(size / 5);
        bytes.resize(size - 1, b'x');
        bytes.extend_from_slice(b"\nLEFT\ntail\ntail\ntail\ntail\n");
        fs::write(root.join("left"), &bytes).unwrap();
        bytes[size] = b'R';
        fs::write(&right, bytes).unwrap();
        check(root, "diff", &["-u", "left", "right file"], true);
        check(root, "diff", &["-q", "left", "right file"], true);
    }
    for bytes in [b"end".as_slice(), b"zero\0byte\n", b"\xff\n"] {
        fs::write(&right, bytes).unwrap();
        check(root, "diff", &["-q", "left", "right file"], true);
        check(root, "diff", &["-u", "left", "right file"], false);
    }
    // Keep both sides short enough to exercise the Rust edit path.
    for (a, b) in [
        (b"\xff\n".as_slice(), b"\x80\n".as_slice()),
        (b"\n\n\nold\n\n\n", b"\n\n\nnew\n\n\n"),
        (b"\x01\nold\n", b"\x01\n\n"),
    ] {
        fs::write(root.join("left"), a).unwrap();
        fs::write(&right, b).unwrap();
        check(root, "diff", &["-u", "left", "right file"], true);
        check(root, "diff", &["left", "right file"], true);
    }
    check(root, "diff", &["-u", "left", "missing"], false);
    check(root, "diff", &["-w", "left", "right file"], false);
    check(root, "diff", &["-q", "left", "."], false);
}

#[test]
fn repeated_and_random_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut rng = seed::Seed::new(923);
    let count = env::var("DIFF_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(128);
    for i in 0..count {
        let lines = rng.below(32);
        let left: Vec<u8> = (0..lines).map(|_| rng.below(4) as u8).collect();
        let start = rng.below(lines + 1);
        let end = start + rng.below(lines - start + 1);
        let mut right = left.clone();
        right.splice(start..end, (0..rng.below(7)).map(|_| rng.below(5) as u8));
        for (name, list) in [("a", &left), ("b", &right)] {
            fs::write(
                root.join(name),
                list.iter()
                    .flat_map(|x| [x + b'a', b'\n'])
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        }
        check(
            root,
            "diff",
            if i % 2 == 0 {
                &["-u", "a", "b"]
            } else {
                &["a", "b"]
            },
            false,
        );
    }
}

#[test]
fn parallel_diff_and_ps_reread_their_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pid = std::process::id().to_string();
    fs::write(root.join("a"), "one\n").unwrap();
    for data in ["two\n", "one\n"] {
        fs::write(root.join("b"), data).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..30 {
                scope.spawn(|| {
                    check(root, "diff", &["-u", "a", "b"], true);
                    check(root, "ps", &["-p", &pid, "-o", "pid="], true);
                });
            }
        });
    }
}

#[test]
fn large_insertions_and_partial_last_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut a = Vec::new();
    use std::io::Write;
    for i in 0..85_000 {
        writeln!(a, "mod path_{i:08};").unwrap();
    }
    fs::write(root.join("a"), &a).unwrap();
    for start in [0, 131_070, 131_073, 500_000, a.len()] {
        let mut b = a.clone();
        b.splice(start..start, b"inserted line\n".iter().copied());
        fs::write(root.join("b"), &b).unwrap();
        for (lhs, rhs) in [("a", "b"), ("b", "a")] {
            check(root, "diff", &["-u", lhs, rhs], true);
            check(root, "diff", &[lhs, rhs], true);
        }
    }
    let mut b = a.clone();
    b[10] = b'X';
    b.pop();
    fs::write(root.join("b"), &b).unwrap();
    check(root, "diff", &["-u", "a", "b"], false);
    b.push(b'\n');
    b[500_000] = 0;
    fs::write(root.join("b"), &b).unwrap();
    check(root, "diff", &["-u", "a", "b"], false);
    for (x, y) in [
        (b"\xff\n".as_slice(), b"\xfe\n".as_slice()),
        (b"\n\n\n", b"\n\n"),
        (b"1\n2\n3\n", b"1\n3\n3\n"),
    ] {
        fs::write(root.join("a"), x).unwrap();
        fs::write(root.join("b"), y).unwrap();
        check(root, "diff", &["-u", "a", "b"], false);
    }
}

#[test]
fn late_difference_falls_back_without_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut data = b"input\n".repeat(80_000);
    fs::write(root.join("a"), &data).unwrap();
    data[1] = b'X';
    data[420_000] = b'Y';
    fs::write(root.join("b"), &data).unwrap();
    let refused = call(root, "diff", &["-u", "a", "b"], "batch");
    assert_eq!(refused.status.code(), Some(2));
    assert!(refused.stdout.is_empty());
    check(root, "diff", &["-u", "a", "b"], false);
    check(root, "diff", &["-q", "a", "b"], true);
}
