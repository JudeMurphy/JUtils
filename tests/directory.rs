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
    assert_eq!(batch, want, "{args:?}");
    if fast {
        assert!(want.status.success());
    } else {
        // macOS find answers these, alone and in a batch.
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
            &["tree.rs/", "-name", "*.rs"],
            &["./tree.rs/", "-name", "tree.rs", "-print0"],
            &["tree.rs", "-name", "*.rs", "-print"],
            &[".", "-name", "*"],
            &["tree.rs", "-name", "tree.rs"],
            &["tree.rs", "-name", "a*", "-type", "f"],
            &["tree.rs", "-name", "tree*", "-print0"],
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
        &["tree.rs", "-name", "*a*"],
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

#[cfg(target_os = "macos")]
#[test]
fn recursive_write_limit_keeps_grep_diagnostics() {
    use std::os::unix::process::CommandExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("e")).unwrap();
    for n in [1, 4096] {
        fs::write(dir.join("e/a"), b"hit\n".repeat(n)).unwrap();
        let run = |cmd: &mut Command| {
            cmd.current_dir(dir)
                .args(["-r", "hit", "e"])
                .env("LC_ALL", "C")
                .stdout(fs::File::create(dir.join("out")).unwrap());
            // SAFETY: only async-signal-safe child setup, no process-wide test changes.
            unsafe {
                cmd.pre_exec(|| {
                    libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                    let limit = libc::rlimit {
                        rlim_cur: 1,
                        rlim_max: 1,
                    };
                    if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let result = cmd.output().unwrap();
            assert_eq!(result.status.code(), Some(2));
            assert_eq!(fs::read(dir.join("out")).unwrap(), b"e");
            result.stderr
        };
        assert_eq!(
            run(Command::new(env!("CARGO_BIN_EXE_jutils")).arg("grep")),
            run(&mut Command::new("/usr/bin/grep"))
        );
    }
}

/// macOS grep reads this file, because the line with the match is too long for a search here. It
/// gets SIGPIPE, which the caller ignores.
#[cfg(target_os = "macos")]
#[test]
fn a_closed_pipe_is_reported_for_a_file_that_macos_grep_reads() {
    use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), "needle\n").unwrap();
    let mut file = fs::File::create(dir.path().join("b")).unwrap();
    // NUL makes a file binary only in its first 32 KiB.
    file.write_all(&[b'x'; 40 << 10]).unwrap();
    file.seek(SeekFrom::Start(65 << 20)).unwrap();
    file.write_all(b"needle\n").unwrap();
    let run = |program: &str, first: &[&str]| {
        let mut cmd = Command::new(program);
        cmd.args(first).args(["-rn", "needle", "a", "b"]);
        cmd.current_dir(&dir).env("LC_ALL", "C");
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        // SAFETY: signal may be called there.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        let mut line = String::new();
        let mut reader = BufReader::with_capacity(16, child.stdout.take().unwrap());
        reader.read_line(&mut line).unwrap();
        drop(reader);
        let mut errors = String::new();
        let stderr = child.stderr.as_mut().unwrap();
        stderr.read_to_string(&mut errors).unwrap();
        (line, child.wait().unwrap().code(), errors)
    };
    // macOS says "Undefined error: 0" here, because something else has failed in between.
    let (line, code, _) = run("/usr/bin/grep", &[]);
    let own = run(env!("CARGO_BIN_EXE_jutils"), &["grep"]);
    assert_eq!(own, (line, code, "grep: stdout: Broken pipe\n".to_owned()));
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_sparse_miss_keeps_resident_memory_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    fs::File::create(tmp.path().join("large"))
        .unwrap()
        .set_len(40 << 20)
        .unwrap();
    let result = Command::new("/usr/bin/time")
        .args([
            "-l",
            env!("CARGO_BIN_EXE_jutils"),
            "grep",
            "-rnF",
            "hit",
            ".",
        ])
        .current_dir(tmp.path())
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let rss = resident_bytes(result.stderr);
    assert!(rss <= 32 << 20, "resident bytes {rss}");
}

#[cfg(target_os = "macos")]
fn resident_bytes(stderr: Vec<u8>) -> u64 {
    String::from_utf8(stderr)
        .unwrap()
        .lines()
        .find(|l| l.contains("maximum resident set size"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse::<u64>()
        .unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn dense_rg_counts_and_previews_keep_resident_memory_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("log"), b"x\n".repeat(1_600_000)).unwrap();
    for (flag, pattern, expected) in [
        ("-nF", "x", "1:x\n2:x\n"),
        ("-nvF", "absent", "1:x\n2:x\n"),
        ("-cF", "x", "1600000\n"),
        ("-vcF", "absent", "1600000\n"),
    ] {
        let result = Command::new("/usr/bin/time")
            .args([
                "-l",
                env!("CARGO_BIN_EXE_jutils"),
                "batch",
                "rg",
                flag,
                pattern,
                "log",
                "::",
                "head",
                "-2",
            ])
            .current_dir(tmp.path())
            .env_clear()
            .env("LC_ALL", "C")
            .env("PATH", tmp.path())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, expected.as_bytes());
        let rss = resident_bytes(result.stderr);
        assert!(rss <= 24 << 20, "{flag} resident bytes {rss}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn large_literal_count_handles_split_matches_without_buffering_the_file() {
    check_small_reply(
        &["rg", "-cF", "needle"],
        &[],
        b"2097153\n",
        b"\xef\xbb\xbf",
        &b"needle\n".repeat(16384),
    );
}

#[cfg(target_os = "macos")]
#[test]
fn multi_range_sed_keeps_only_the_requested_lines() {
    check_small_reply(
        &["sed", "-n", "1p;1p;3p"],
        &[],
        b"first\nfirst\nneedle",
        b"first\n",
        &[b'x'; 128 << 10],
    );
}

#[cfg(target_os = "macos")]
#[test]
fn oversized_upper_bound_does_not_match_a_longer_line() {
    for padding in [524288, 1] {
        let mut data = vec![b'x'; 257];
        data.extend_from_slice(b"\nx\n");
        data.extend(b"z\n".repeat(padding));
        check_first_hit(&data, &["^x{1,256}$"], "-c1-4", b"x\n");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn class_subtraction_is_not_a_range() {
    check_first_hit(b"a\nz\n", &["-N", "^[!--a]$|^z$"], "-c1-1", b"z\n");
}

#[cfg(target_os = "macos")]
fn check_first_hit(data: &[u8], query: &[&str], cut: &str, expected: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("case.txt"), data).unwrap();
    let bin = env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into());
    let got = Command::new(bin)
        .current_dir(dir.path())
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", dir.path())
        .args(["batch", "rg"])
        .args(query)
        .args(["case.txt", "::", "head", "-1", "::", "cut", cut])
        .output()
        .unwrap();
    assert!(got.status.success() && got.stderr.is_empty(), "{got:?}");
    assert_eq!(got.stdout, expected, "{query:?}, {} bytes", data.len());
}

#[cfg(target_os = "macos")]
#[test]
fn unnumbered_rg_head_keeps_only_the_requested_lines() {
    check_small_reply(
        &["batch", "rg", "needle|other"],
        &["::", "head", "-2"],
        b"needle\nother\n",
        b"skip\nneedle\nother\n",
        &b"needle\n".repeat(16384),
    );
}

#[cfg(target_os = "macos")]
#[test]
fn large_rg_preview_keeps_only_the_requested_lines() {
    for block in [b"needle\n".repeat(16384), vec![b'x'; 128 << 10]] {
        check_small_reply(
            &["batch", "rg", "-n", "needle|other"],
            &["::", "head", "-2"],
            b"2:needle\n3:other\n",
            b"skip\nneedle\nother\n",
            &block,
        );
    }
}

#[cfg(target_os = "macos")]
fn check_small_reply(args: &[&str], suffix: &[&str], expected: &[u8], prefix: &[u8], block: &[u8]) {
    use std::io::Write;

    let tmp = tempfile::tempdir().unwrap();
    let mut log = fs::File::create(tmp.path().join("log")).unwrap();
    log.write_all(prefix).unwrap();
    for _ in 0..128 {
        log.write_all(block).unwrap();
    }
    if !block.ends_with(b"\n") {
        log.write_all(b"\n").unwrap();
    }
    log.write_all(b"needle").unwrap();
    drop(log);
    let result = Command::new("/usr/bin/time")
        .arg("-l")
        .arg(env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into()))
        .args(args)
        .arg("log")
        .args(suffix)
        .current_dir(tmp.path())
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", tmp.path())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, expected);
    let rss = resident_bytes(result.stderr);
    assert!(rss <= 12 << 20, "resident bytes {rss}");
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_closed_pipe_matches_with_or_without_contention() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let bin = env!("CARGO_BIN_EXE_jutils");
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    for i in 0..65 {
        fs::write(tree.join(i.to_string()), if i == 0 { "hit\n" } else { "" }).unwrap();
    }
    // Large searches take turns with a lock on this file. A stopped one keeps it.
    let lock = fs::File::open("/usr/bin/grep").unwrap();
    let mut failures = Vec::new();
    let mut waiting = None;
    for busy in [false, true] {
        if busy {
            lock.lock().unwrap();
            let mut cmd = Command::new(bin);
            cmd.env("LC_ALL", "C").args(["grep", "-rh", "hit"]);
            let child = cmd.arg(&tree).stdout(std::process::Stdio::piped()).spawn();
            waiting = Some(child.unwrap());
        }
        // Each waits half a second for the lock, so one of them is enough.
        let modes = ["default", "ignored", "blocked"];
        for mode in &modes[..if busy { 1 } else { 3 }] {
            let mode = *mode;
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            let mut cmd = Command::new(bin);
            cmd.env("LC_ALL", "C")
                .args(["grep", "-r", "hit"])
                .arg(&tree)
                .stdout(writer);
            // SAFETY: only change the child's disposition and signal mask before exec.
            unsafe {
                cmd.pre_exec(move || {
                    let mut set = 0;
                    libc::sigaddset(&mut set, libc::SIGPIPE);
                    let how = if mode == "blocked" {
                        libc::SIG_BLOCK
                    } else {
                        libc::SIG_UNBLOCK
                    };
                    let error = libc::pthread_sigmask(how, &set, std::ptr::null_mut());
                    if error != 0 {
                        return Err(std::io::Error::from_raw_os_error(error));
                    }
                    let action = if mode == "ignored" {
                        libc::SIG_IGN
                    } else {
                        libc::SIG_DFL
                    };
                    libc::signal(libc::SIGPIPE, action);
                    Ok(())
                });
            }
            let out = cmd.output().unwrap();
            let matches = if mode != "default" {
                out.status.code() == Some(2) && out.stderr == b"grep: stdout: Broken pipe\n"
            } else {
                out.status.signal() == Some(libc::SIGPIPE) && out.stderr.is_empty()
            };
            if !matches {
                failures.push((busy, mode, out));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    let answer = waiting.unwrap().wait_with_output().unwrap();
    assert_eq!(
        (answer.status.code(), &*answer.stdout),
        (Some(0), &b"hit\n"[..])
    );
}

#[cfg(target_os = "macos")]
#[test]
fn searches_at_the_same_time_answer_like_one() {
    let tmp = tempfile::tempdir().unwrap();
    for i in 0..400 {
        let folder = tmp.path().join(format!("tree/{}/{}", i % 7, i % 23));
        fs::create_dir_all(&folder).unwrap();
        let text = if i % 5 == 0 {
            "hit\nmiss\nhit\n"
        } else {
            "miss\n"
        };
        fs::write(folder.join(format!("{i}.rs")), text).unwrap();
    }
    let start = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jutils"));
        cmd.args(args).current_dir(tmp.path()).env("LC_ALL", "C");
        cmd.stdout(std::process::Stdio::piped()).spawn().unwrap()
    };
    let searches = [
        &["grep", "-rnF", "hit", "tree"][..],
        &["rg", "-nF", "hit", "tree"],
        &["search-many", "--root", "tree", "hit"],
        &["understand", "--root", "tree", "hit"],
    ];
    let alone: Vec<_> = (searches.iter())
        .map(|args| start(args).wait_with_output().unwrap())
        .collect();
    for (answer, lines) in alone.iter().zip([160, 160, 160, 1]) {
        assert_eq!(answer.stdout.split(|&b| b == b'\n').count() - 1, lines);
    }
    let crowd: Vec<_> = (0..24).map(|i| start(searches[i % 4])).collect();
    for (i, child) in crowd.into_iter().enumerate() {
        let answer = child.wait_with_output().unwrap();
        assert!(answer == alone[i % 4], "{:?}", searches[i % 4]);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_writers_preserve_append_and_shared_offsets() {
    use std::io::{Seek, SeekFrom};
    use std::process::Stdio;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::write(root.join("a"), b"hit\n").unwrap();
    let dst = root.join("out");
    for append in [false, true] {
        fs::write(&dst, b"start\n").unwrap();
        let mut shared = fs::OpenOptions::new().write(true).open(&dst).unwrap();
        shared.seek(SeekFrom::End(0)).unwrap();
        let children = [0, 1].map(|_| {
            let file = if append {
                fs::OpenOptions::new().append(true).open(&dst).unwrap()
            } else {
                shared.try_clone().unwrap()
            };
            Command::new(env!("CARGO_BIN_EXE_jutils"))
                .current_dir(&root)
                .env("LC_ALL", "C")
                .args(["grep", "-rnF", "hit", "a"])
                .stderr(Stdio::piped())
                .stdout(file)
                .spawn()
                .unwrap()
        });
        for child in children {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{output:?}"
            );
        }
        let expected = b"start\na:1:hit\na:1:hit\n";
        assert_eq!(fs::read(&dst).unwrap(), expected);
        if !append {
            assert_eq!(shared.stream_position().unwrap(), expected.len() as u64);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_descriptor_preserves_matches_and_shared_offset() {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut input = tempfile::tempfile().unwrap();
    let mut log = tempfile::tempfile().unwrap();
    let mut failures = Vec::new();
    for (path, flag, offset, redirected) in [
        ("/dev/fd/0", "-rnF", 4, true),
        ("./0", "-rlF", 0, false),
        ("/dev//fd/0", "-rnF", 0, true),
    ] {
        input.rewind().unwrap();
        input.set_len(0).unwrap();
        if offset != 0 {
            input.write_all(b"aaa\nhit first\nhit second\n").unwrap();
        } else if flag == "-rlF" {
            // Native grep stops after the first input block.
            input.write_all(b"hit\n").unwrap();
            input.set_len(640_000).unwrap();
        } else {
            // A single matched line that exceeds the output staging budget.
            input.write_all(b"hit").unwrap();
            input.write_all(&vec![b'x'; 2 << 20]).unwrap();
        }
        let mut run = |cmd: &mut Command| {
            input.seek(SeekFrom::Start(offset)).unwrap();
            cmd.current_dir("/dev/fd")
                .env("LC_ALL", "C")
                .args([flag, "hit", path])
                .stdin(input.try_clone().unwrap());
            if redirected {
                log.rewind().unwrap();
                log.set_len(0).unwrap();
                cmd.stdout(log.try_clone().unwrap())
                    .stderr(log.try_clone().unwrap());
            }
            let mut result = cmd.output().unwrap();
            if redirected {
                log.rewind().unwrap();
                log.read_to_end(&mut result.stdout).unwrap();
            }
            (result, input.stream_position().unwrap())
        };
        let want = run(&mut Command::new("/usr/bin/grep"));
        let got = run(Command::new(env!("CARGO_BIN_EXE_jutils")).arg("grep"));
        assert!(want.0.status.success());
        if got != want {
            failures.push((path, got.0.status, got.0.stdout.len(), got.1, want.1));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_grep_matches_when_the_results_exceed_the_private_stage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    for i in 0..40 {
        fs::write(tree.join(format!("f{i}")), "hit é\n".repeat(40_000)).unwrap();
    }
    // Files that need the native tool, before and after the stage is full.
    for i in [3, 21, 39] {
        fs::write(tree.join(format!("f{i}")), b"hit\nhit\0\n").unwrap();
    }
    let bin = env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into());
    let bin = fs::canonicalize(bin).unwrap();
    for locale in ["C", "en_US.UTF-8"] {
        for file in [false, true] {
            let run = |cmd: &mut Command| {
                let path = root.join("out");
                cmd.args(["-rnF", "hit", "tree"])
                    .current_dir(root)
                    .env_clear()
                    .env("LC_ALL", locale);
                if file {
                    cmd.stdout(fs::File::create(&path).unwrap());
                }
                let out = cmd.output().unwrap();
                let bytes = if file {
                    fs::read(path).unwrap()
                } else {
                    out.stdout
                };
                (out.status.code(), bytes, out.stderr)
            };
            let want = run(&mut Command::new("/usr/bin/grep"));
            assert!(want.1.len() > 24 << 20);
            let got = run(Command::new(&bin).arg("grep"));
            assert!(got == want, "{locale}, file: {file}");
        }
    }
}

/// Agents ask for files that may not exist, in their own locale and with relative names.
#[cfg(target_os = "macos")]
#[test]
fn ls_reports_missing_names_like_macos() {
    // The folder above belongs to this test too, others change the shared one.
    let above = tempfile::tempdir().unwrap();
    let root = above.path().join("root");
    fs::create_dir(&root).unwrap();
    for name in ["b", "A", "\u{e9}", "a b"] {
        fs::write(root.join(name), "x").unwrap();
    }
    fs::create_dir(root.join("dir")).unwrap();
    for locale in ["C", "en_US.UTF-8", "C.UTF-8", "de_DE.UTF-8"] {
        for args in [
            &["b", "none", "A", "\u{e9}"][..],
            &["-l", "none", "b", "gone"],
            &["-la", "none", "dir"],
            &["dir", "none", "b", "A"],
            &["-lt", "none", "b"],
            &["-la", "."],
            &["-l", "b/"],
            &["-l", "--", "a b"],
        ] {
            let ls = |cmd: &mut Command| {
                cmd.current_dir(&root)
                    .env_clear()
                    .env("LC_ALL", locale)
                    .args(args)
                    .output()
                    .unwrap()
            };
            let own = ls(Command::new(env!("CARGO_BIN_EXE_jutils")).arg("ls"));
            assert_eq!(own, ls(&mut Command::new("/bin/ls")), "{locale} {args:?}");
        }
    }
}
