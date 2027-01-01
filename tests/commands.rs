use std::{fs, os::unix::fs::PermissionsExt as _, process::Command};
fn cli(root: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_jutils"));
    c.current_dir(root);
    c
}
#[test]
fn project_queries_keep_literal_sites_and_report_oversize() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join(".gitignore"), "ignored.rs\n").unwrap();
    for file in [
        "ignored.rs",
        ".env.rs",
        "key.pem",
        "main.min.js",
        "source.vue",
        "feature.kt",
        "source.swift",
        "file.rs",
    ] {
        fs::write(p.join(file), "alpha()\n").unwrap();
    }
    fs::File::create(p.join("huge.ts"))
        .unwrap()
        .set_len((2 << 20) + 1)
        .unwrap();
    let result = cli(p).args(["understand", "alpha"]).output().unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    let v: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        v["literal_lines"],
        serde_json::json!({"source.vue":[1],"feature.kt":[1],"source.swift":[1],"file.rs":[1]})
    );
    assert_eq!(v["index"]["skipped"], serde_json::json!(["huge.ts"]));
    let result = cli(p)
        .args(["search-many", "alpha", "beta"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "feature.kt:1:alpha()\nfile.rs:1:alpha()\nhuge.ts:0:skipped (>2 MiB)\nsource.swift:1:alpha()\nsource.vue:1:alpha()\n.:0:skipped (1 built, 1 size)\n"
    );
}
#[test]
fn grouped_native_reads_match_and_writers_stay_out() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for file in ["a", "b"] {
        fs::write(p.join(file), "hello\nMATCH\ntail\n").unwrap();
    }
    let mut command = cli(p);
    command.arg("batch");
    let mut expected = Vec::new();
    for (i, read) in [
        "head -n 1",
        "tail -n 2",
        "cat",
        "wc -l",
        "grep -nEi -C 1 ^match",
        "grep -ic match",
        "grep -l MATCH",
        "grep -A1 -B1 MATCH",
        "sed -n 1,3p",
        "ls -l",
    ]
    .iter()
    .enumerate()
    {
        let args: Vec<_> = read.split_whitespace().chain(["a", "b"]).collect();
        if i > 0 {
            command.arg(":::");
        }
        command.args(&args);
        let r = Command::new(args[0])
            .current_dir(p)
            .args(&args[1..])
            .output()
            .unwrap();
        assert!(r.status.success());
        expected.extend(r.stdout);
    }
    let r = command.output().unwrap();
    assert!(r.status.success(), "{:?}", r.stderr);
    assert_eq!(r.stdout, expected);
    for stage in [
        "sed -n 1wbad a",
        "sed -i s/x/y/ a",
        "replace a",
        "sh a",
        "sort -o bad a",
        "tee bad",
        "tail -f a",
    ] {
        assert_eq!(
            cli(p)
                .arg("batch")
                .args(stage.split_whitespace())
                .output()
                .unwrap()
                .status
                .code(),
            Some(2)
        );
    }
    assert!(!p.join("bad").exists());
}
#[test]
fn multi_replace_checks_every_target_before_publication() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let text = "x\ny\nfirst\nz\nlast\n";
    for file in ["a", "b"] {
        fs::write(p.join(file), text).unwrap();
    }
    let run = |find: &str| {
        let input = serde_json::json!([{"path":"a","edits":[{"old":"first","new":"FIRST"},{"old":"last","new":"LAST"}]},{"path":"b","edits":[{"old":find,"new":"next"}]}]);
        fs::write(p.join("in"), input.to_string()).unwrap();
        cli(p)
            .arg("replace")
            .stdin(Stdio::from(fs::File::open(p.join("in")).unwrap()))
            .output()
            .unwrap()
    };
    let r = run("firsT");
    assert!(!r.status.success());
    assert!(
        String::from_utf8_lossy(&r.stderr)
            .contains("b: replacement 1: 0 matches on lines none, closest line 3")
    );
    assert_eq!(fs::read_to_string(p.join("a")).unwrap(), text);
    let r = run("first");
    assert!(r.status.success());
    assert!(
        r.stdout
            .starts_with(b"a:1:x\na:2:y\na:3:FIRST\na:4:z\na:5:LAST\n")
    );
    assert_eq!(
        fs::read_to_string(p.join("b")).unwrap(),
        text.replace("first", "next")
    );
}

#[test]
fn changes_includes_both_diffs_and_limits_each_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let git = |args: &[&str]| {
        let o = Command::new("/usr/bin/git")
            .args(args)
            .current_dir(p)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8(o.stdout).unwrap()
    };
    git(&["init", "-q"]);
    fs::write(p.join("a"), "before\n").unwrap();
    git(&["add", "a"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "first",
    ]);
    fs::write(p.join("a"), "middle\n").unwrap();
    git(&["add", "a"]);
    fs::write(p.join("a"), "after\n").unwrap();
    fs::write(p.join("big"), "hello\n".repeat(5000)).unwrap();
    git(&["add", "big"]);
    let r = cli(p).arg("changes").output().unwrap();
    assert!(r.status.success(), "{:?}", r.stderr);
    let summary = String::from_utf8(r.stdout).unwrap();
    for args in [
        &["status", "--porcelain=v2", "--branch"][..],
        &["log", "-5", "--format=%h %s"],
        &["diff", "--cached", "--", "a"],
        &["diff", "--", "a"],
    ] {
        assert!(summary.contains(&git(args)));
    }
    assert!(summary.contains("Run git diff --cached"));
    assert!(summary.len() < 20000);
}

#[test]
fn wait_observes_ready_timeout_block_boundary_and_process_exit() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let check = |args: &[&str], code: i32| {
        // A wait that succeeds returns at once, the long limit is for a busy Mac.
        let limit = if code == 0 { "30000" } else { "1" };
        assert_eq!(
            cli(p)
                .args(["wait", "--timeout", limit])
                .args(args)
                .status()
                .unwrap()
                .code(),
            Some(code)
        )
    };
    check(&["file", "absent"], 124);
    let mut data = vec![b'x'; 65535];
    data.extend(b"ready");
    fs::write(p.join("log"), data).unwrap();
    check(&["file", "log"], 0);
    check(&["text", "log", "ready"], 0);
    check(&["text", "log", "absent"], 124);
    let mut child = Command::new("/bin/cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    check(&["pid", &child.id().to_string()], 124);
    let mut wait = cli(p)
        .args(["wait", "--timeout", "30000", "pid", &child.id().to_string()])
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    child.wait().unwrap();
    assert!(wait.wait().unwrap().success());
}
#[test]
fn failures_keeps_diagnostics_and_drops_passes() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for (header, diagnostic, summary) in [
        (
            "FAIL lib.test.ts",
            "  ● test name\n    Expected: 1",
            "Tests: 1 failed, 1 passed, 2 total",
        ),
        (
            "  1) [webkit] › example.spec.ts:1:1 › test",
            "    Error: failed",
            "  1 failed",
        ),
        (
            "FAILED tests/test_example.py::test_it",
            "E   AssertionError: 1",
            "=== 1 failed in 0.1s ===",
        ),
        (
            "test suite::t ... FAILED",
            "thread 'suite::t' panicked at foo.rs:1",
            "test result: FAILED. 0 passed; 1 failed",
        ),
        (
            "Class > method FAILED",
            "    java.lang.AssertionError",
            "2 tests completed, 1 failed",
        ),
    ] {
        fs::write(p.join("log"),format!("PASS ignore\n\x1b[31m{header}\x1b[0m\r\n{diagnostic}\ntest unrelated ... ok\n{summary}")).unwrap();
        let r = cli(p).args(["failures", "log"]).output().unwrap();
        assert_eq!(
            String::from_utf8(r.stdout).unwrap(),
            format!("{header}\n{diagnostic}\n{summary}\n")
        );
    }
    fs::write(p.join("log"), "unknown build\n").unwrap();
    let r = cli(p).args(["failures", "log"]).output().unwrap();
    assert_eq!(r.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&r.stderr).contains("unknown"));
}

#[test]
fn a1_runner_errors_survive_passing_or_missing_summaries() {
    let d = tempfile::tempdir().unwrap();
    for (banner, err) in [
        (
            "test result: ok. 1 passed; 0 failed\n   Doc-tests demo",
            "error: doctest failed, to rerun pass --doc",
        ),
        ("=== test session starts ===", "INTERNALERROR> exception"),
        (
            "Tests: 1 passed, 1 total",
            "Error: Jest: Got error running globalTeardown",
        ),
        (
            "Running 1 test using 1 worker",
            "Error: worker process exited unexpectedly",
        ),
        ("1 tests completed", "Execution failed for task ':test'."),
    ] {
        fs::write(d.path().join("log"), format!("{banner}\n{err}\n")).unwrap();
        let r = cli(d.path()).args(["failures", "log"]).output().unwrap();
        let s = String::from_utf8(r.stdout).unwrap();
        assert!(
            r.status.success() && s.contains(err) && s.contains("incomplete"),
            "{s:?}"
        );
    }
}

#[test]
fn a2_immutable_last_file_prevents_all_edits() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for name in ["a", "b"] {
        fs::write(p.join(name), "old").unwrap();
    }
    let b = p.join("b");
    fs::write(p.join("edits"),r#"[{"path":"a","edits":[{"old":"old","new":"new"}]},{"path":"b","edits":[{"old":"old","new":"new"}]}]"#).unwrap();
    let flags = |flag| {
        Command::new("/usr/bin/chflags")
            .arg(flag)
            .arg(&b)
            .status()
            .unwrap()
            .success()
    };
    assert!(flags("uchg"));
    let result = cli(p)
        .arg("replace")
        .stdin(fs::File::open(p.join("edits")).unwrap())
        .output();
    assert!(flags("nouchg"));
    assert!(!result.unwrap().status.success());
    for name in ["a", "b"] {
        assert_eq!(fs::read(p.join(name)).unwrap(), b"old");
    }
}

#[test]
fn a3_only_generation_headers_hide_source_and_skips_are_named() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(
        p.join("a.rs"),
        "const LABEL: &str = \"automatically generated\";\nfn needle() {}\n",
    )
    .unwrap();
    fs::write(
        p.join("b.rs"),
        "// Code generated by demo. DO NOT EDIT.\nfn needle() {}\n",
    )
    .unwrap();
    let search = cli(p).args(["search-many", "needle"]).output().unwrap();
    let s = String::from_utf8(search.stdout).unwrap();
    assert!(
        s.contains("a.rs:2:fn needle") && s.contains("b.rs:0:skipped") && !s.contains("b.rs:2:"),
        "{s:?}"
    );
    let r = cli(p).args(["understand", "needle"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    assert_eq!(v["literal_lines"], serde_json::json!({"a.rs":[2]}));
    assert_eq!(v["index"]["skipped"], serde_json::json!(["b.rs"]));
}

#[test]
fn a4_worker_preserves_descriptor_data() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let data: String = (3..64)
        .map(|n| format!("/dev/fd/{n}\n/dev/fd/{n}:text\n==> /dev/fd/{n} <==\n"))
        .collect();
    for name in ["a", "b"] {
        fs::write(p.join(name), &data).unwrap();
    }
    let reads = [
        ["grep", "-h", "fd", "a", "b"],
        ["grep", "-H", "fd", "a", "b"],
        ["grep", "-hl", "fd", "a", "b"],
        ["head", "-n", "200", "a", "b"],
        ["tail", "-n", "200", "a", "b"],
    ];
    fs::write(
        p.join("request"),
        serde_json::json!({"id":1,"reads":reads}).to_string() + "\n",
    )
    .unwrap();
    let r = Command::new(env!("CARGO_BIN_EXE_jutils-agent"))
        .current_dir(p)
        .env_remove("COMMAND_MODE")
        .args(["--root", "."])
        .stdin(fs::File::open(p.join("request")).unwrap())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    for (i, argv) in reads.iter().enumerate() {
        let native = Command::new(format!("/usr/bin/{}", argv[0]))
            .current_dir(p)
            .args(&argv[1..])
            .output()
            .unwrap();
        assert_eq!(v["results"][i]["status"], 0);
        assert!(
            v["results"][i]["out"].as_str().unwrap().as_bytes() == native.stdout,
            "{argv:?}"
        );
    }
}

#[test]
fn a5_wait_rescans_overwritten_and_regrown_text() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let log = p.join("log");
    for truncate in [false, true] {
        fs::write(&log, [b'-'; 65536]).unwrap();
        let mut child = cli(p)
            .args(["wait", "--timeout", "20000", "text", "log", "READY"])
            .spawn()
            .unwrap();
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "first scan not observed"
            );
            let r = Command::new("/usr/sbin/lsof")
                .args(["-nP", "-a", "-p", &child.id().to_string(), "-o", "-Fo"])
                .arg(&log)
                .output()
                .unwrap();
            let pos = String::from_utf8_lossy(&r.stdout);
            if pos.contains("65536") || pos.contains("0x10000") {
                break;
            }
        }
        let mut f = fs::OpenOptions::new()
            .write(true)
            .truncate(truncate)
            .open(&log)
            .unwrap();
        if truncate {
            f.set_len(70000).unwrap();
        }
        f.write_all(b"READY").unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn a6_replace_refuses_parent_links() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir_all(p.join("src/sub")).unwrap();
    fs::write(p.join("src/sub/t"), "old").unwrap();
    std::os::unix::fs::symlink("src", p.join("alias")).unwrap();
    fs::write(p.join("old"), "old").unwrap();
    fs::write(p.join("new"), "new").unwrap();
    let run = |file| {
        cli(p)
            .args(["replace", file, "--files", "old", "new"])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!run("alias/sub/t"));
    assert_eq!(fs::read(p.join("src/sub/t")).unwrap(), b"old");
    assert!(run("src/sub/t"));
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let target = tmp.path().join("t");
    fs::write(&target, "old").unwrap();
    assert!(run(target.to_str().unwrap()));
}

#[test]
fn n1_unread_files_share_one_closing_line() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for i in 0..70 {
        fs::write(p.join(format!("{i:02}.png")), b"\x89PNG\0needle").unwrap();
    }
    fs::write(p.join("a.rs"), "fn needle() {}\n").unwrap();
    fs::write(p.join("b.rs"), "// @generated\nfn needle() {}\n").unwrap();
    fs::File::create(p.join("huge.ts"))
        .unwrap()
        .set_len(3 << 20)
        .unwrap();
    std::os::unix::fs::symlink("a.rs", p.join("link.rs")).unwrap();
    let named = "b.rs:0:skipped (generated)\nhuge.ts:0:skipped (>2 MiB)\n";
    let total = ".:0:skipped (70 binary, 1 generated, 1 link, 1 size)\n";
    for (word, hit, code) in [("needle", "a.rs:1:fn needle() {}\n", 0), ("absent", "", 1)] {
        let r = cli(p).args(["search-many", word]).output().unwrap();
        assert_eq!(
            String::from_utf8(r.stdout).unwrap(),
            format!("{hit}{named}{total}")
        );
        assert_eq!(r.status.code(), Some(code));
    }
}

/// Run `jutils failures` on each log and compare the complete output.
fn failure_logs(cases: &[(&str, &str, &str)]) {
    let d = tempfile::tempdir().unwrap();
    for (name, log, want) in cases {
        fs::write(d.path().join("log"), log).unwrap();
        let r = cli(d.path()).args(["failures", "log"]).output().unwrap();
        assert_eq!(String::from_utf8(r.stdout).unwrap(), *want, "{name}");
        assert_eq!(r.status.code(), Some(0), "{name}");
    }
}

#[test]
fn n2_test_output_is_not_a_runner_error() {
    failure_logs(&[
        (
            "jest console",
            "PASS a.test.tsx\n  ● Console\n\n    console.error\n      Error: Not implemented: navigation\n          at module (/x/jsdom.js:1:2)\n\n      at y (z.ts:1:1)\n\nTest Suites: 1 passed, 1 total\nTests: 1 passed, 1 total\nTime: 1 s\n",
            "Test Suites: 1 passed, 1 total\nTests: 1 passed, 1 total\nTime: 1 s\n",
        ),
        (
            "pytest output",
            "=== test session starts ===\ncollected 2 items\ntests/a.py ..\nERROR:    connection reset\nINFO: x\n==== 2 passed in 0.10s ====\n",
            "==== 2 passed in 0.10s ====\n",
        ),
        (
            "pytest verbose, one test",
            "=== test session starts ===\ncollecting ... collected 1 item\nError: expected\n==== 1 passed in 0.10s ====\n",
            "==== 1 passed in 0.10s ====\n",
        ),
        (
            "pytest captured section",
            "=== FAILURES ===\n____ test_a ____\nE   assert 0\n---- Captured stderr call ----\nERROR: from a child\nSegmentation fault: 11\n=== short test summary info ===\nFAILED a.py::test_a\n==== 1 failed in 0.10s ====\n",
            "____ test_a ____\nE   assert 0\nFAILED a.py::test_a\n==== 1 failed in 0.10s ====\n",
        ),
        (
            "cargo output",
            "running 1 test\nerror: bad input\ntest a ... ok\ntest result: ok. 1 passed; 0 failed\n",
            "test result: ok. 1 passed; 0 failed\n",
        ),
        (
            "cargo failing test keeps its message",
            "running 1 test\ntest a ... FAILED\nfailures:\n---- a stdout ----\nerror: bad input\ntest result: FAILED. 0 passed; 1 failed\n",
            "test a ... FAILED\n---- a stdout ----\nerror: bad input\ntest result: FAILED. 0 passed; 1 failed\n",
        ),
    ]);
}

#[test]
fn n2_real_errors_near_test_output_stay() {
    let end = "incomplete results: check runner exit status\n";
    failure_logs(&[
        (
            "error after the console block",
            "  ● Console\n\n    console.error\n      Error: noise\n\nTests: 1 passed, 1 total\nError: Jest: Got error running globalTeardown\n",
            &format!(
                "Error: Jest: Got error running globalTeardown\n{end}Tests: 1 passed, 1 total\n"
            ),
        ),
        (
            "coverage gate",
            "collected 2 items\ntests/a.py ..\nERROR: Coverage failure: total of 5 is less than fail-under=9\n==== 2 passed in 0.10s ====\n",
            &format!(
                "ERROR: Coverage failure: total of 5 is less than fail-under=9\n{end}==== 2 passed in 0.10s ====\n"
            ),
        ),
        (
            "log cut off during the tests",
            "collected 2 items\nERROR: disk full\n",
            &format!("ERROR: disk full\n{end}"),
        ),
        (
            "cargo log cut off during the tests",
            "running 2 tests\nerror: disk full\n",
            &format!("error: disk full\n{end}"),
        ),
        (
            "crash in the first of two runs",
            "collected 2 items\nFatal Python error: Aborted\n=== next step ===\n=== test session starts ===\ncollected 1 item\n==== 1 passed in 0.10s ====\n",
            &format!("Fatal Python error: Aborted\n{end}==== 1 passed in 0.10s ====\n"),
        ),
        (
            "crash before another runner",
            "running 2 tests\nSegmentation fault: 11\nTests: 1 passed, 1 total\n",
            &format!("Segmentation fault: 11\n{end}Tests: 1 passed, 1 total\n"),
        ),
        (
            "test binary dies",
            "running 1 test\nerror: last words\nerror: test failed, to rerun pass `--lib`\n",
            &format!("error: last words\n{end}error: test failed, to rerun pass `--lib`\n"),
        ),
    ]);
}

#[test]
fn n3_crashes_after_a_passing_summary_stay() {
    for (summary, crash) in [
        (
            "Tests: 1 passed, 1 total",
            "FATAL ERROR: Reached heap limit Allocation failed - JavaScript heap out of memory",
        ),
        (
            "==== 4 passed in 1.12s ====",
            "Fatal Python error: Segmentation fault",
        ),
        (
            "test result: ok. 1 passed; 0 failed",
            "Segmentation fault: 11",
        ),
        (
            "Tests: 1 passed, 1 total",
            "npm ERR! code ELIFECYCLE\nnpm ERR! errno 1",
        ),
        (
            "Tests: 1 passed, 1 total",
            "npm error code ELIFECYCLE\nnpm error errno 1",
        ),
    ] {
        failure_logs(&[(
            crash,
            &format!("{summary}\n{crash}\n"),
            &format!("{crash}\nincomplete results: check runner exit status\n{summary}\n"),
        )]);
    }
    // npm repeats an ordinary failure that the runner already reported in full.
    failure_logs(&[(
        "npm echo",
        "FAIL a.test.ts\nTests: 1 failed, 1 total\nnpm ERR! Test failed.\n",
        "FAIL a.test.ts\nTests: 1 failed, 1 total\n",
    )]);
}

#[test]
fn n4_worker_refused_counts_print_no_header() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for name in ["a", "b"] {
        fs::write(p.join(name), "1\n2\n3\n4\n").unwrap();
    }
    let reads = [
        ["head", "-n", "0", "a", "b"],
        ["head", "-n", "-3", "a", "b"],
        ["head", "-c", "0", "a", "b"],
        ["head", "-n", "2", "a", "b"],
        ["tail", "-n", "0", "a", "b"],
        ["tail", "-n", "-3", "a", "b"],
    ];
    fs::write(
        p.join("request"),
        serde_json::json!({"id":1,"reads":reads}).to_string() + "\n",
    )
    .unwrap();
    let r = Command::new(env!("CARGO_BIN_EXE_jutils-agent"))
        .current_dir(p)
        .env_remove("COMMAND_MODE")
        .args(["--root", "."])
        .stdin(fs::File::open(p.join("request")).unwrap())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    for (i, argv) in reads.iter().enumerate() {
        let native = Command::new(format!("/usr/bin/{}", argv[0]))
            .current_dir(p)
            .args(&argv[1..])
            .output()
            .unwrap();
        let got = &v["results"][i];
        assert_eq!(
            (
                got["status"].as_i64(),
                got["out"].as_str().unwrap().as_bytes()
            ),
            (
                native.status.code().map(i64::from),
                native.stdout.as_slice()
            ),
            "{argv:?}"
        );
    }
}

fn batch_of(root: &std::path::Path, stages: &[&str]) -> std::process::Output {
    let mut c = cli(root);
    c.env_remove("COMMAND_MODE").arg("batch");
    c.args(stages.join(" ::: ").split_whitespace());
    c.output().unwrap()
}
#[test]
fn batch_runs_every_stage_after_a_miss_or_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("a"), "one\ntwo\n").unwrap();
    // failing stage, its exit code, a word its message must contain
    for (bad, code, word) in [
        ("grep -nF zzz a", 1, "(grep)"),
        ("cat gone", 1, "gone"),
        ("sed -n 1,2p gone", 1, "gone"),
        ("grep -nE o|t gone", 2, "gone"),
        ("tee x", 2, "(tee) unavailable"),
    ] {
        for at in 0..3 {
            let mut stages = vec!["head -n 1 a", "tail -n 1 a"];
            stages.insert(at, bad);
            let r = batch_of(p, &stages);
            let err = String::from_utf8(r.stderr).unwrap();
            assert_eq!(r.stdout, b"one\ntwo\n", "{bad} at {at}: {err}");
            assert_eq!(r.status.code(), Some(code), "{bad} at {at}: {err}");
            assert!(err.contains(word), "{bad} at {at}: {err}");
            assert!(err.contains(&format!("batch stage {} ", at + 1)), "{err}");
        }
    }
    // The first non-zero code wins.
    let r = batch_of(p, &["grep -nF zzz a", "tee x", "cat a"]);
    assert_eq!(
        (r.status.code(), &r.stdout[..]),
        (Some(1), &b"one\ntwo\n"[..])
    );
    assert!(!p.join("x").exists());
    assert!(batch_of(p, &["cat a", "wc -l a"]).stderr.is_empty());
}
#[test]
fn unix2003_command_mode_is_the_default_mode() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("a"), "one\n\ttwo\n").unwrap();
    for args in [
        "batch grep -nF two a ::: ls -l a ::: wc -lc a",
        "pipe cat -n a :: sed -n 1,2p",
        "pipe grep -aF two a :: wc -l",
    ] {
        let run = |mode: Option<&str>| {
            let mut c = cli(p);
            c.env_remove("COMMAND_MODE").args(args.split(' '));
            if let Some(m) = mode {
                c.env("COMMAND_MODE", m);
            }
            let r = c.output().unwrap();
            (r.status.code(), r.stdout, r.stderr)
        };
        let unset = run(None);
        assert_eq!(unset.0, Some(0), "{args}");
        assert_eq!(run(Some("unix2003")), unset, "{args}");
        if args.starts_with("batch") {
            assert_eq!(run(Some("legacy")).0, Some(2), "{args}");
        }
    }
    for (mode, ok) in [("unix2003", true), ("legacy", false)] {
        let r = Command::new(env!("CARGO_BIN_EXE_jutils-agent"))
            .current_dir(p)
            .env("COMMAND_MODE", mode)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(r.status.success(), ok, "{mode}: {:?}", r.stderr);
    }
}
#[test]
fn replace_show_prints_the_changed_lines() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let text: String = (1..=20).map(|i| format!("row {i}.\n")).collect();
    fs::write(p.join("old"), "row 9.").unwrap();
    fs::write(p.join("new"), "nine\nand more").unwrap();
    let run = |args: &[&str]| {
        fs::write(p.join("a"), &text).unwrap();
        cli(p).args(["replace", "a"]).args(args).output().unwrap()
    };
    let r = run(&["--show", "--files", "old", "new"]);
    assert_eq!(
        String::from_utf8(r.stdout).unwrap(),
        "a:7:row 7.\na:8:row 8.\na:9:nine\na:10:and more\na:11:row 10.\na:12:row 11.\n"
    );
    assert!(r.status.success());
    assert!(
        fs::read_to_string(p.join("a"))
            .unwrap()
            .contains("nine\nand more\n")
    );
    // Quiet without the option, and nothing is shown or written on an error.
    assert!(run(&["--files", "old", "new"]).stdout.is_empty());
    fs::write(p.join("old"), "row").unwrap();
    let r = run(&["--show", "--files", "old", "new"]);
    assert!(!r.status.success() && r.stdout.is_empty());
    assert_eq!(fs::read_to_string(p.join("a")).unwrap(), text);
    // Text where a file name belongs.
    let err = String::from_utf8(run(&["--files", "row 3.", "three"]).stderr).unwrap();
    assert!(
        err.contains("--files takes file names, \"row 3.\""),
        "{err}"
    );
    // A long change is cut with a notice.
    fs::write(p.join("old"), "row 9.").unwrap();
    fs::write(p.join("new"), "x\n".repeat(900)).unwrap();
    let out = String::from_utf8(run(&["--show", "--files", "old", "new"]).stdout).unwrap();
    assert_eq!(out.lines().count(), 401);
    assert!(
        out.ends_with("a: … changes continue at line 407\n"),
        "{out}"
    );
}
#[test]
fn wait_tail_prints_the_end_when_ready_and_on_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("log"), "one\ntwo\nRC 0\n").unwrap();
    let run = |args: &str| {
        let r = cli(p).arg("wait").args(args.split(' ')).output().unwrap();
        (r.status.code(), String::from_utf8(r.stdout).unwrap())
    };
    for (args, code, out) in [
        ("--tail 2 text log RC", 0, "two\nRC 0\n"),
        ("--timeout 20 --tail 1 text log never", 124, "RC 0\n"),
        ("--tail 9 --timeout 20 file log", 0, "one\ntwo\nRC 0\n"),
        ("--timeout 20 --tail 3 file gone", 124, ""),
        ("--tail 0 file log", 2, ""),
        ("--tail 5 pid 1", 2, ""),
        ("text log RC", 0, ""),
    ] {
        assert_eq!(run(args), (Some(code), out.to_owned()), "{args}");
    }
    // The text arrives later.
    let child = cli(p)
        .args([
            "wait",
            "--timeout",
            "10000",
            "--tail",
            "1",
            "text",
            "log",
            "DONE",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    let mut log = fs::File::options()
        .append(true)
        .open(p.join("log"))
        .unwrap();
    log.write_all(b"DONE 5\n").unwrap();
    let r = child.wait_with_output().unwrap();
    assert_eq!(
        (r.status.code(), &r.stdout[..]),
        (Some(0), &b"DONE 5\n"[..])
    );
}
#[test]
fn grep_block_shows_functions_once_and_caps_the_output() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(
        p.join("a.py"),
        "import x\n\ndef one():\n    a = 1\n    hit(a)\n    hit(2)\n\n\ndef two():\n    pass\n",
    )
    .unwrap();
    let plain: String = (1..=100).map(|i| format!("l{i}.\n")).collect();
    fs::write(p.join("b.txt"), &plain).unwrap();
    let run = |args: &str| {
        let r = cli(p).arg("grep").args(args.split(' ')).output().unwrap();
        (
            r.status.code(),
            String::from_utf8(r.stdout).unwrap(),
            String::from_utf8(r.stderr).unwrap(),
        )
    };
    let body = "a.py-3-def one():\na.py-4-    a = 1\na.py:5:    hit(a)\na.py:6:    hit(2)\n";
    assert_eq!(
        run("-nF --block hit( a.py"),
        (Some(0), body.into(), "".into())
    );
    assert_eq!(run("--block -n hit( a.py a.py").1, body);
    let (code, out, _) = run("-nF --block l50. b.txt");
    let rows: Vec<_> = out.lines().collect();
    assert_eq!((code, rows.len()), (Some(0), 31));
    assert_eq!(
        (rows[0], rows[15], rows[30]),
        ("b.txt-35-l35.", "b.txt:50:l50.", "b.txt-65-l65.")
    );
    assert_eq!(run("-nF --block zzz a.py"), (Some(1), "".into(), "".into()));
    let (code, out, err) = run("-F --block hit(2 gone a.py");
    assert_eq!((code, out.lines().count()), (Some(2), 4));
    assert!(err.contains("gone: No such file"), "{err}");
    for bad in [
        "--block x",
        "--block",
        "-r --block x .",
        "-c --block x a.py",
    ] {
        assert_eq!(run(bad).0, Some(2), "{bad}");
    }
    assert!(
        run("--block l b.txt .")
            .2
            .contains(".: expected a regular file")
    );
    // 60 far apart hits need more than the limit. Every hit is still listed once.
    let far: String = (1..=6000)
        .map(|i| if i % 50 == 0 { "hit\n" } else { "-\n" })
        .collect();
    fs::write(p.join("far.txt"), far).unwrap();
    let (code, out, _) = run("-nF --block hit far.txt");
    assert_eq!(code, Some(0));
    assert_eq!(
        out.lines().filter(|l| l.starts_with("far.txt")).count(),
        400 + 100
    );
    assert!(
        out.contains("… 400 line limit reached, 107 hits without their block:\n"),
        "{out}"
    );
    assert!(out.ends_with("… 7 more hits\n"));
    // Same lines as grep itself, also where --block is only the text.
    assert_eq!(run("-c -- --block b.txt").1, "0\n");
}
#[test]
fn grep_block_prints_an_outer_function_after_inner_ones_once() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let text = "def outer():\n    def one():\n        hit()\n\n\n    x = 1\n    y = 2\n    def two():\n        hit()\n\n\n    z = 3\n    hit()\n";
    fs::write(p.join("a.py"), text).unwrap();
    let r = cli(p)
        .args(["grep", "-nF", "--block", "hit(", "a.py"])
        .output()
        .unwrap();
    let out = String::from_utf8(r.stdout).unwrap();
    let want: String = text
        .lines()
        .enumerate()
        .map(|(i, l)| {
            let mark = if l.contains("hit(") { ':' } else { '-' };
            format!("a.py{mark}{}{mark}{l}\n", i + 1)
        })
        .collect();
    assert_eq!(out, want);
}
#[test]
fn a_closed_output_pipe_does_not_hide_a_finished_replace_or_wait() {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("a"), "old\n").unwrap();
    let mut child = cli(p)
        .args(["replace", "a", "--show"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let edits = br#"[{"old":"old","new":"new"}]"#;
    child.stdin.take().unwrap().write_all(edits).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert_eq!(fs::read(p.join("a")).unwrap(), b"new\n");
    fs::write(p.join("log"), "start\n").unwrap();
    let mut child = cli(p)
        .args([
            "wait",
            "--timeout",
            "10000",
            "--tail",
            "5",
            "text",
            "log",
            "DONE",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut log = fs::File::options()
        .append(true)
        .open(p.join("log"))
        .unwrap();
    log.write_all(b"DONE\n").unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn search_many_keeps_the_path_order_across_groups_and_readers() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::create_dir(p.join("src")).unwrap();
    let mut want = String::new();
    for i in 0..300 {
        // Large files between small ones let a later group finish first.
        let size = if i % 40 == 0 { 400_000 } else { i };
        let text = format!("{}\nneedle {i}\n", "x".repeat(size));
        std::fs::write(p.join(format!("src/{i:03}.txt")), text).unwrap();
        want += &format!("src/{i:03}.txt:2:needle {i}\n");
    }
    let r = cli(p)
        .args(["search-many", "--root", "src", "needle"])
        .output()
        .unwrap();
    assert_eq!(r.status.code(), Some(0));
    assert_eq!(String::from_utf8(r.stdout).unwrap(), want);
}

#[test]
fn f5_a_killed_program_is_a_failure() {
    let end = "incomplete results: check runner exit status\n";
    for crash in [
        "Killed: 9",
        "Killed",
        "k.sh: line 1: 30714 Killed: 9               npx jest",
        "/bin/bash: line 12: 30719 Segmentation fault: 11  npx jest",
        "zsh: segmentation fault  npx jest",
        "zsh: killed     npx jest",
        // Bash 5 in a container pads the process number.
        "k.sh: line 1:     8 Killed                  npx jest",
        "k.sh: line 1:   345 Aborted                 (core dumped) npx jest",
        "k.sh: line 1: 30719 Terminated: 15          npx jest",
        "k.sh: line 1: 30719 Illegal instruction: 4  npx jest",
        "k.sh: line 1: 30719 Trace/BPT trap: 5       npx jest",
        "Abort trap: 6",
        "Bus error: 10",
        "Terminated",
        "Aborted (core dumped)",
        "zsh: abort      npx jest",
        "zsh: terminated  npx jest",
        "zsh: trace trap  npx jest",
        "zsh: illegal hardware instruction  npx jest",
    ] {
        failure_logs(&[(
            crash,
            &format!("PASS a.test.ts\n{crash}\n"),
            &format!("{crash}\n{end}"),
        )]);
    }
}

#[test]
fn f5_stack_overflow_in_cargo_is_named() {
    let crash = "thread 'deep' (43099102) has overflowed its stack\nfatal runtime error: stack overflow, aborting\n";
    let tail = "Caused by:\n  process didn't exit successfully: `x` (signal: 6, SIGABRT: process abort signal)\n";
    let last = "error: test failed, to rerun pass `--lib`\n";
    failure_logs(&[(
        "stack overflow",
        &format!("running 1 test\n\n{crash}{last}\n{tail}"),
        &format!("{crash}{tail}incomplete results: check runner exit status\n{last}"),
    )]);
}

#[test]
fn f5_pytest_exit_reason_and_python_crash_stay() {
    let end = "incomplete results: check runner exit status\n";
    let exit = "!!!!!!!!!!! _pytest.outcomes.Exit: database is gone !!!!!!!!!!!!\n";
    let crash = "Fatal Python error: Segmentation fault\n";
    let sum = "=== 1 passed in 0.10s ===\n";
    failure_logs(&[
        (
            "the first test of a file crashes, a rerun is green",
            &format!("collected 1 item\ntest_a.py {crash}collected 1 item\ntest_a.py .\n{sum}"),
            &format!("test_a.py {crash}{end}{sum}"),
        ),
        (
            "exit after the summary",
            &format!("collected 2 items\ntest_exit.py .\n{sum}{exit}"),
            &format!("{exit}{end}{sum}"),
        ),
        (
            "crash behind the progress dots, no summary",
            &format!("collected 3 items\n\ntest_crash.py .{crash}"),
            &format!("test_crash.py .{crash}{end}"),
        ),
        (
            "crash, then a passing summary",
            &format!("collected 3 items\n{crash}{sum}"),
            &format!("{crash}{end}{sum}"),
        ),
        (
            "quiet run",
            &format!("..{crash}1 passed in 0.10s\n"),
            &format!("..{crash}{end}1 passed in 0.10s\n"),
        ),
    ]);
}

#[test]
fn f5_ordinary_output_is_no_crash() {
    let sum = "=== 1 passed in 0.10s ===\n";
    failure_logs(&[
        (
            "a child of a test crashed",
            &format!(
                "--- Captured stderr call ---\nFatal Python error: Aborted\nk.sh: line 1: 7 Killed: 9  x\n{sum}"
            ),
            sum,
        ),
        (
            "words",
            &format!("Killed 3 old workers\nkilled time\nsee guide: line 4: killed by hand\n{sum}"),
            sum,
        ),
    ]);
}

#[test]
fn k3_k4_words_about_crashes_are_no_crash() {
    let sum = "=== 1 passed in 0.10s ===\n";
    let jest = "Tests: 1 passed, 1 total\n";
    failure_logs(&[
        (
            "pytest names, live log and warning",
            &format!(
                "collected 1 item\na.py::t[Fatal Python error: x] PASSED\na.py::t[Killed] PASSED\nERROR    app:a.py:3 Fatal Python error: x\n  /a.py:3: UserWarning: Fatal Python error: old\n{sum}"
            ),
            // Shown for the word error, but the run is not called incomplete.
            &format!(
                "ERROR    app:a.py:3 Fatal Python error: x\n  /a.py:3: UserWarning: Fatal Python error: old\n{sum}"
            ),
        ),
        (
            "exclamation marks of a jest test",
            &format!(
                "PASS a.test.ts\n!!! careful !!!\n  console.log\n    !!! KeyboardInterrupt !!!\n\n{jest}"
            ),
            jest,
        ),
        (
            "exclamation marks of a pytest test",
            &format!(
                "collected 1 item\n!!! careful !!!\n=== PASSES ===\n--- Captured stdout call ---\n!!! KeyboardInterrupt !!!\n{sum}"
            ),
            sum,
        ),
        (
            "exclamation marks of a cargo test",
            "running 1 test\n!!! x !!!\ntest result: ok. 1 passed; 0 failed\n",
            "test result: ok. 1 passed; 0 failed\n",
        ),
        (
            "jest titles",
            &format!(
                "PASS a.test.ts\n  Killed\n    \u{2713} zsh: killed is shown\n  Fatal Python error: parser\n    \u{2713} Fatal Python error: is parsed\n{jest}Killed 3 leftover servers\nTerminated nothing\n"
            ),
            jest,
        ),
    ]);
}

#[test]
fn k5_a_run_that_stopped_or_failed_outside_a_test_is_named() {
    let end = "incomplete results: check runner exit status\n";
    let sum = "=== 1 passed in 0.10s ===\n";
    for line in [
        "!!!!! KeyboardInterrupt !!!!!\n",
        "!!!!! stopping after 1 failures !!!!!\n",
        "!!!!! Interrupted: 1 error during collection !!!!!\n",
        "!!!!! xdist.dsession.Interrupted: stopping after 1 failures !!!!!\n",
        "FAIL Required test coverage of 100% not reached. Total coverage: 50.00%\n",
    ] {
        failure_logs(&[(
            line,
            &format!("collected 2 items\n.\n{line}{sum}"),
            &format!("{line}{end}{sum}"),
        )]);
    }
    let line = "  1 error was not a part of any test, see above for details\n";
    failure_logs(&[(
        "playwright",
        &format!("Running 1 test using 1 worker\n  1 passed (3s)\n{line}"),
        &format!("{line}{end}  1 passed (3s)\n"),
    )]);
}

#[test]
fn a_repository_below_the_current_folder_is_searched() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let git = |cwd: &std::path::Path, args: &[&str]| {
        let r = Command::new("/usr/bin/git")
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
            .args(["-c", "protocol.file.allow=always"])
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "{args:?} {r:?}");
    };
    let fill = |at: &std::path::Path| {
        fs::create_dir_all(at.join("src/gen")).unwrap();
        fs::create_dir_all(at.join("empty")).unwrap();
        fs::write(at.join(".gitignore"), "/src/gen/\n").unwrap();
        fs::write(at.join("src/a.rs"), "fn needle() {}\n").unwrap();
        fs::write(at.join("src/gen/b.rs"), "fn needle() {}\n").unwrap();
    };
    for name in ["one", "two"] {
        fill(&p.join(name));
        git(&p.join(name), &["init", "-q"]);
        git(&p.join(name), &["add", "."]);
        git(&p.join(name), &["commit", "-qm", "x"]);
    }
    git(&p.join("one"), &["worktree", "add", "-q", "../tree"]);
    fill(&p.join("tree"));
    let run = |args: &[&str]| {
        let r = cli(p).args(args).output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        (r.status.code(), text(r.stdout), text(r.stderr))
    };
    let check = |names: &[&str]| {
        for name in names {
            let hit = format!("{name}/src/a.rs:1:fn needle() {{}}\n");
            for root in [format!("{name}/src"), (*name).to_owned()] {
                let r = run(&["search-many", "--root", &root, "--", "needle"]);
                assert_eq!(r, (Some(0), hit.clone(), String::new()), "{root}");
                let r = run(&["understand", "--root", &root, "needle"]);
                let v: serde_json::Value = serde_json::from_str(&r.1).unwrap();
                let lines = &v["literal_lines"];
                assert_eq!(lines, &serde_json::json!({format!("{name}/src/a.rs"): [1]}));
            }
            // Ignored, empty: nothing was read, which must not look like no match.
            for root in [format!("{name}/src/gen"), format!("{name}/empty")] {
                for args in [
                    ["search-many", "--root", &root, "needle"],
                    ["understand", "--root", &root, "needle"],
                ] {
                    let r = run(&args);
                    assert_eq!((r.0, r.1.as_str()), (Some(2), ""), "{args:?}");
                    assert!(r.2.contains("no ") && r.2.contains(&root), "{r:?}");
                }
            }
        }
    };
    check(&["one", "two", "tree"]);
    // The folder around them holds nothing of its own.
    let r = run(&["search-many", "needle"]);
    assert_eq!((r.0, r.1.as_str()), (Some(2), ""));
    assert!(r.2.contains("one/") && r.2.contains("two/"), "{r:?}");
    // It can be a repository too, with rules that leave the others out.
    git(p, &["init", "-q"]);
    fs::write(p.join(".gitignore"), "two/\ntree/\n").unwrap();
    git(p, &["submodule", "add", "-q", "./one", "deep/sub"]);
    fill(&p.join("deep/sub"));
    fs::write(p.join("top.rs"), "fn needle() {}\n").unwrap();
    check(&["one", "two", "tree", "deep/sub"]);
    let r = run(&["search-many", "needle"]);
    let want = "top.rs:1:fn needle() {}\n.:0:skipped (2 inner repository)\n";
    assert_eq!(r, (Some(0), want.to_owned(), String::new()));
    let r = run(&["understand", "needle"]);
    let v: serde_json::Value = serde_json::from_str(&r.1).unwrap();
    assert_eq!(
        v["index"]["skipped"],
        serde_json::json!(["deep/sub/", "one/"])
    );
    // Git runs programs that a repository names, so changes need a step into it.
    fs::write(p.join("hook"), "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
    let mut mode = fs::metadata(p.join("hook")).unwrap().permissions();
    mode.set_mode(0o755);
    fs::set_permissions(p.join("hook"), mode).unwrap();
    let hook = p.join("hook");
    for name in ["one", "tree", "deep/sub"] {
        let set = ["config", "core.fsmonitor", hook.to_str().unwrap()];
        git(&p.join(name), &set);
        fs::write(p.join(name).join("src/a.rs"), "fn needle() {}\n\n").unwrap();
        let root = format!("{name}/src");
        let r = run(&["impact", "--root", &root]);
        assert_eq!((r.0, r.1.as_str()), (Some(2), ""));
        assert!(r.2.contains(&format!("run impact inside {name}")), "{r:?}");
        let r = run(&["search-many", "--root", &root, "needle"]);
        assert_eq!(r.0, Some(0));
    }
    // From outside, Git must not look into a changed submodule either.
    git(p, &["add", "top.rs"]);
    git(p, &["commit", "-qm", "x"]);
    fs::write(p.join("top.rs"), "fn needle() {}\nfn other() {}\n").unwrap();
    for root in [".", "deep"] {
        let r = run(&["impact", "--root", root]);
        assert_eq!(r.0, Some(0), "{r:?}");
        assert!(!p.join("hook.ran").exists(), "{root}");
    }
    // Settings of the own repository start nothing either.
    git(p, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
    git(p, &["config", "filter.f.clean", hook.to_str().unwrap()]);
    let r = run(&["impact", "--root", "."]);
    assert_eq!(r.0, Some(0), "{r:?}");
    fs::write(p.join(".gitattributes"), "top.rs filter=f\n").unwrap();
    let r = run(&["impact", "--root", "."]);
    assert_eq!((r.0, r.1.as_str()), (Some(2), ""), "{r:?}");
    assert!(!p.join("hook.ran").exists());
    fs::remove_file(p.join(".gitattributes")).unwrap();
    git(p, &["config", "--unset", "core.fsmonitor"]);
    // Nor into one that moved, when the user likes to see such changes in full.
    let sub = p.join("deep/sub");
    git(&sub, &["config", "--unset", "core.fsmonitor"]);
    git(&sub, &["commit", "-qam", "y"]);
    git(&sub, &["config", "diff.external", hook.to_str().unwrap()]);
    git(p, &["config", "diff.submodule", "diff"]);
    let r = run(&["impact", "--root", "."]);
    assert!(!p.join("hook.ran").exists());
    let v: serde_json::Value = serde_json::from_str(&r.1).unwrap();
    assert_eq!(v["changes"][0]["path"], "deep/sub", "{r:?}");
    assert_eq!(v["changes"][1]["path"], "top.rs", "{r:?}");
}

/// Each import costs the loader 50,000 instructions. A new one belongs into src/start.rs.
#[cfg(target_arch = "aarch64")]
#[test]
fn starts_with_few_imports() {
    let known = "__DefaultRuneLocale ___stack_chk_guard ___stderrp __exit _dlopen _dlsym \
                 _mprotect _write dyld_stub_binder";
    for program in [
        env!("CARGO_BIN_EXE_jutils"),
        env!("CARGO_BIN_EXE_jutils-agent"),
    ] {
        let r = Command::new("/usr/bin/nm")
            .args(["-u", program])
            .output()
            .unwrap();
        assert!(r.status.success());
        let names = String::from_utf8(r.stdout).unwrap();
        let new: Vec<_> = names
            .split_whitespace()
            .filter(|n| !known.split_whitespace().any(|k| k == *n))
            .collect();
        assert!(
            new.is_empty(),
            "{program}: add these to src/start.rs: {new:?}"
        );
    }
}

#[test]
fn edit_changes_whole_lines_in_all_files_or_none() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join("src")).unwrap();
    let a = "fn one() {\n    old();\n}\n\nfn two() {\n    bold();\n}";
    let run = |args: &[&str], input: &str| {
        fs::write(p.join("src/a.rs"), a).unwrap();
        fs::write(p.join("b c.md"), "# Head\n\nx\ny\nx").unwrap();
        fs::write(p.join("in"), input).unwrap();
        let r = cli(p)
            .arg("edit")
            .args(args)
            .stdin(fs::File::open(p.join("in")).unwrap())
            .output()
            .unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        let files = ["src/a.rs", "b c.md"].map(|f| fs::read_to_string(p.join(f)).unwrap());
        (r.status.code(), text(r.stdout), text(r.stderr), files)
    };
    let block =
        |old: &str, new: &str| format!("<<<<<<< SEARCH\n{old}=======\n{new}>>>>>>> REPLACE\n");
    // Two files, two blocks in one of them, an insertion, a deletion and an open last line.
    let input = format!(
        "src/a.rs\n{}\n{}\nb c.md\n{}",
        block("    old();\n", "    new();\n    more();\n"),
        block("    bold();\n}\n", "}\n"),
        block("# Head\n\n", "")
    );
    let r = run(&[], &input);
    let want = "src/a.rs:2-3,7\nb c.md:1\n";
    assert_eq!((r.0, r.1.as_str(), r.2.as_str()), (Some(0), want, ""));
    let text = "fn one() {\n    new();\n    more();\n}\n\nfn two() {\n}";
    assert_eq!(r.3, [text, "x\ny\nx"]);
    let r = run(&["--show"], &input);
    assert!(r.1.contains("src/a.rs:3:    more();\n"), "{}", r.1);
    // Nothing is written when one block fits nowhere, twice or only inside a line.
    let good = format!("src/a.rs\n{}", block("}\n\n", "}\n"));
    for (bad, why) in [
        (block("x\n", "z\n"), "2 matches on lines 3, 5"),
        (
            block("ead\n", "z\n"),
            "0 matches on lines none, closest line 1",
        ),
        (block("# Heat\n", "z\n"), "closest line 1\n# Head\n"),
    ] {
        let r = run(&[], &format!("{good}b c.md\n{bad}"));
        assert_eq!((r.0, r.1.as_str()), (Some(1), ""), "{bad}");
        assert!(r.2.starts_with("jutils edit: nothing changed\nb c.md: "));
        assert!(r.2.contains(why), "{} {why}", r.2);
        assert_eq!(r.3, [a, "# Head\n\nx\ny\nx"]);
    }
    // TEXT takes a part of a line, also over line ends, and stands next to whole lines.
    let part =
        |old: &str, new: &str| format!("<<<<<<< TEXT\n{old}\n=======\n{new}>>>>>>> REPLACE\n");
    let input = format!(
        "src/a.rs\n{}{}{}b c.md\n{}{}",
        part("one", "1\n"),
        part(" {\n    bold();\n}", " {}\n"),
        block("    old();\n", "    new();\n"),
        part("# ", ""),
        part("y\nx", "é\n\n"),
    );
    let r = run(&[], &input);
    assert_eq!((r.0, r.2.as_str()), (Some(0), ""));
    assert_eq!(r.1, "src/a.rs:1,2,5\nb c.md:1,4\n");
    let text = "fn 1() {\n    new();\n}\n\nfn two() {}";
    assert_eq!(r.3, [text, "Head\n\nx\né\n"]);
    for (bad, why) in [
        (part("old", "z\n"), "2 matches on lines 2, 6"),
        (part("two(x) {", "z\n"), "closest line 5\nfn two() {\n"),
        (part("    bolt();", "z\n"), "closest line 6\n    bold();\n"),
        (block("one\n", "z\n"), "a part of a line, use <<<<<<< TEXT"),
        (block("old\n", "z\n"), "closest line 2\n    old();\n"),
        (part("", "z\n"), "the first part needs the text"),
        (
            format!("{}{}", part("fn one", "z\n"), part("one()", "z\n")),
            "overlapping",
        ),
    ] {
        let r = run(
            &[],
            &format!("b c.md\n{}src/a.rs\n{bad}", part("Head", "z\n")),
        );
        assert_eq!((r.0, r.1.as_str()), (Some(1), ""), "{bad}");
        assert!(r.2.contains(why), "{} {why}", r.2);
        assert_eq!(r.3, [a, "# Head\n\nx\ny\nx"]);
    }
    // The line ends of the blocks may be CRLF, the file keeps its own.
    fs::write(p.join("odd"), "a one b\r\nc").unwrap();
    let r = run(
        &[],
        &format!("odd\n{}", part("one", "two\n")).replace('\n', "\r\n"),
    );
    assert_eq!(r.0, Some(0), "{}", r.2);
    assert_eq!(fs::read(p.join("odd")).unwrap(), b"a two b\r\nc");
    fs::remove_file(p.join("odd")).unwrap();
    // A folder that takes no new file stops the call before the first file changes.
    let locked = p.join("src");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let both = format!("b c.md\n{}{good}", block("# Head\n", "# New\n"));
    let r = run(&[], &both);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!((r.0, r.1.as_str()), (Some(1), ""));
    assert!(r.2.contains("nothing changed, src/a.rs: "), "{}", r.2);
    assert_eq!(r.3, [a, "# Head\n\nx\ny\nx"]);
    assert_eq!(fs::read_dir(p).unwrap().count(), 3, "leftover file");
    // More files than the usual limit of open handles.
    let many = p.join("many");
    fs::create_dir(&many).unwrap();
    let mut input = String::new();
    for i in 0..300 {
        fs::write(many.join(i.to_string()), "a\n").unwrap();
        input += &format!("many/{i}\n{}", block("a\n", "b\n"));
    }
    fs::write(p.join("in"), input).unwrap();
    let r = Command::new("/bin/sh")
        .args(["-c", "ulimit -Sn 256; exec \"$0\" edit <in"])
        .arg(env!("CARGO_BIN_EXE_jutils"))
        .current_dir(p)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    for i in 0..300 {
        assert_eq!(fs::read(many.join(i.to_string())).unwrap(), b"b\n");
    }
    // Every block that does not fit is named in the first answer.
    let wrong = |s: &str| block(&format!("{s}\n"), "z\n");
    let r = run(
        &[],
        &format!(
            "src/a.rs\n{}{}b c.md\n{}",
            wrong("fn on() {"),
            wrong("fn tw() {"),
            wrong("# He")
        ),
    );
    for part in [
        "src/a.rs: replacement 1: 0",
        "\nreplacement 2: 0",
        "\nb c.md: replacement 1: 0",
    ] {
        assert!(r.0 == Some(1) && r.2.contains(part), "{} {part}", r.2);
    }
    let r = run(
        &[],
        &format!(
            "src/a.rs\n{}{}",
            wrong("    old();\n}"),
            wrong("}\n\nfn two() {")
        ),
    );
    assert!(
        r.0 == Some(1) && r.2.contains("overlapping replacements at line 3"),
        "{}",
        r.2
    );
    // A miss stays short and says what the eye cannot see.
    let long = format!("a{}\n", "é".repeat(200_000));
    let twice = format!(
        "src/a.rs\n{0}./src/a.rs\n{0}",
        block("fn one() {\n", "fn 1() {\n")
    );
    for (file, input, why) in [
        (
            long.as_str(),
            block("ab\n", "z\n"),
            "… (bytes 0 to 299 of 400001)\n",
        ),
        (
            &format!("{}yz\n", "x".repeat(500)),
            block(&format!("{}zz\n", "x".repeat(500)), "z\n"),
            "xyz (bytes 440 to 502 of 502)\n",
        ),
        ("one\r\n", block("one\n", "z\n"), "the file has CRLF"),
        ("one\n", block("one\r\n", "z\n"), "the block has CRLF"),
        ("\u{feff}one\n", block("one\n", "z\n"), "a UTF-8 mark"),
        ("", twice, "src/a.rs: the file is locked or named twice"),
    ] {
        fs::write(p.join("odd"), file).unwrap();
        let input = if file.is_empty() {
            input
        } else {
            format!("odd\n{input}")
        };
        let r = run(&[], &input);
        assert!(r.0 == Some(1) && r.2.len() < 600, "{}", r.2.len());
        assert!(r.2.contains(why), "{} {why}", r.2);
        assert_eq!(fs::read_to_string(p.join("odd")).unwrap(), file);
    }
    // Input that could mean something else is refused.
    let one = block("x\n", "y\n");
    for bad in [
        String::new(),
        one.clone(),
        "src/a.rs\n".into(),
        format!("src/a.rs\nb c.md\n{one}"),
        format!("{good}b c.md\n"),
        format!("src/a.rs\n{}", block("", "y\n")),
        format!("src/a.rs\n{}", block("Title\n=======\n", "y\n")),
        format!("src/a.rs\n{}", good.trim_end().trim_end_matches("REPLACE")),
        good.replace(">>>>>>> REPLACE", ""),
    ] {
        let r = run(&[], &bad);
        assert_eq!((r.0, r.1.as_str()), (Some(1), ""), "{bad}");
        assert!(r.2.starts_with("jutils edit: input line "), "{}", r.2);
        assert_eq!(r.3[0], a);
    }
}

#[test]
fn private_ignore_rules_cannot_change_public_search_results() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/KeYs")).unwrap();
    fs::create_dir(root.join("src/build")).unwrap();
    fs::write(root.join("src/safe.py"), "MATCH\n").unwrap();
    fs::write(root.join("src/build/other"), "MATCH\n").unwrap();
    // An escaped space normally delegates listing to Git.
    for rule in ["# control\n", "a\\ b\n"] {
        fs::write(root.join("src/KeYs/.gitignore"), rule).unwrap();
        let out = cli(root)
            .args(["search-many", "--root", "src", "MATCH"])
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(
            out.stdout,
            b"src/safe.py:1:MATCH\nsrc/build/:0:skipped (tool folder)\n\
            src:0:skipped (1 tool folder)\n"
        );
    }
}

#[test]
fn search_many_checks_each_leaf_and_exact_parent_with_nested_globs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in [
        "src/a",
        "src/b",
        "src/.EnV.local",
        "src/CREDENTIALS.json",
        "src/KeYs/a",
        "src/KeYs/b",
        "src/KeYs2/a",
        "src/KeYs2/b.PEM",
        "src/KeYs2/log-2.txt",
        "src/café-3.log",
        "src/café-4.log",
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "hit\n").unwrap();
    }
    fs::write(root.join(".gitignore"), "src/KeYs2/log-[0-9].txt\n").unwrap();
    fs::write(root.join("src/.gitignore"), "café-?.log\n!café-4.log\n").unwrap();
    let out = cli(root).args(["search-many", "hit"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "src/KeYs2/a:1:hit\nsrc/a:1:hit\nsrc/b:1:hit\nsrc/café-4.log:1:hit\n"
    );
}

#[test]
fn a_search_counts_what_it_leaves_out_and_takes_one_root() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for f in ["src", "src/vendor/deep", "node_modules", "keys/out"] {
        fs::create_dir_all(p.join(f)).unwrap();
    }
    for f in [
        "src/a.rs",
        "src/a.min.js",
        "src/vendor/deep/b.rs",
        "node_modules/c.js",
        "keys/out/d.rs",
    ] {
        fs::write(p.join(f), "needle\n").unwrap();
    }
    fs::write(p.join(".gitignore"), "node_modules/\n").unwrap();
    let run = |args: &[&str]| {
        let r = cli(p).args(args).output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        (r.status.code(), text(r.stdout), text(r.stderr))
    };
    // The project itself ignores node_modules, private names stay unnamed.
    let r = run(&["search-many", "needle"]);
    let want = "src/a.rs:1:needle\nsrc/vendor/:0:skipped (tool folder)\n\
        .:0:skipped (1 built, 1 tool folder)\n";
    assert_eq!(r, (Some(0), want.to_owned(), String::new()));
    let r = run(&["search-many", "--root", "src", "--root", "keys", "needle"]);
    assert_eq!((r.0, r.1.as_str()), (Some(2), ""));
    assert!(r.2.contains("usage") || r.2.contains("--root"), "{r:?}");
}

/// An empty answer looked complete, and `--root vendor` was an error.
#[test]
fn a_folder_such_as_vendor_is_named_and_can_be_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for f in [
        "src/a.rs",
        "src/vendor/deep/b.rs",
        "src/vendor/deep/build/c.rs",
        "src/vendor/own.log.rs",
        "only/:x/vendor/d.rs",
        "node_modules/e.js",
        "keys/out/f.rs",
        "out/g.rs",
    ] {
        fs::create_dir_all(p.join(f).parent().unwrap()).unwrap();
        fs::write(p.join(f), "fn needle() {}\n").unwrap();
    }
    let run = |args: &[&str]| {
        let r = cli(p).args(args).output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        (r.status.code(), text(r.stdout), text(r.stderr))
    };
    let skipped = |root: &str| {
        let r = run(&["understand", "--root", root, "needle"]);
        let v: serde_json::Value = serde_json::from_str(&r.1).unwrap();
        assert_eq!(v["truncated"], true);
        v["index"]["skipped"].clone()
    };
    // Without and with a rule that only Git can read.
    for rare in ["", "a/**/b\n"] {
        let rules = format!("node_modules/\n/out/\n*.log.rs\n{rare}");
        fs::write(p.join(".gitignore"), rules).unwrap();
        // What the project ignores itself and private names stay unnamed.
        let want = serde_json::json!(["only/:x/vendor/", "src/vendor/"]);
        assert_eq!(skipped("."), want, "{rare}");
        let want = "src/a.rs:1:fn needle() {}\nonly/:x/vendor/:0:skipped (tool folder)\n\
            src/vendor/:0:skipped (tool folder)\n.:0:skipped (2 tool folder)\n";
        assert_eq!(run(&["search-many", "needle"]).1, want, "{rare}");

        for root in ["src/vendor", "src/vendor/deep"] {
            let want = serde_json::json!(["src/vendor/deep/build/"]);
            assert_eq!(skipped(root), want, "{rare}");
            let want = format!(
                "src/vendor/deep/b.rs:1:fn needle() {{}}\n\
                src/vendor/deep/build/:0:skipped (tool folder)\n{root}:0:skipped (1 tool folder)\n"
            );
            let r = run(&["search-many", "--root", root, "needle"]);
            assert_eq!(r, (Some(0), want, String::new()), "{rare}");
        }
        // The rules of the project count for a named root too.
        let r = run(&["search-many", "--root", "out", "needle"]);
        assert_eq!((r.0, r.1.as_str()), (Some(2), ""), "{rare}");
        assert!(r.2.contains("ignored by Git"), "{r:?}");
    }
}

#[test]
fn a_count_replaces_the_lines_and_date_takes_every_form() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("f"), "foo x\nb\nFoo \u{e9}\n").unwrap();
    let ask = |program: &str, words: &[&str], locale: &str| {
        let r = Command::new(program)
            .args(words)
            .current_dir(p)
            .env("LC_ALL", locale)
            .env_remove("COMMAND_MODE")
            .output()
            .unwrap();
        (r.status.code(), String::from_utf8(r.stdout).unwrap())
    };
    let ours = env!("CARGO_BIN_EXE_jutils");
    for locale in ["C", "en_US.UTF-8"] {
        for syntax in ["-E", "-F", "-G"] {
            for flags in [
                "-nc", "-cn", "-ncv", "-nci", "-nch", "-nl", "-nq", "-cl", "-cm1", "-n",
            ] {
                let words = [flags, syntax, "foo", "f"];
                let got = ask(ours, &[&["grep"][..], &words].concat(), locale);
                assert_eq!(
                    got,
                    ask("/usr/bin/grep", &words, locale),
                    "{locale} {words:?}"
                );
            }
        }
    }
    for words in [&["-r", "1", "+%s"][..], &["-u", "-r", "86400"], &["+%Y"]] {
        let got = ask(ours, &[&["date"][..], words].concat(), "C");
        assert_eq!(got, ask("/bin/date", words, "C"), "{words:?}");
    }
}

/// A caller that ignores or blocks SIGPIPE wants an error. Each tool has its own words and code.
#[cfg(target_os = "macos")]
#[test]
fn a_closed_pipe_is_an_error_where_the_signal_is_off() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("t")).unwrap();
    fs::write(dir.path().join("t/f"), "needle\nb\na\n").unwrap();
    fs::write(dir.path().join("t/.env"), "needle\n").unwrap();
    let run = |program: &str, first: &[&str], args: &[&str], how: &'static str| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        // A program that another test starts right now can have a copy of the reader.
        let mut end = libc::pollfd {
            fd: std::os::fd::AsRawFd::as_raw_fd(&writer),
            events: libc::POLLOUT,
            revents: 0,
        };
        let start = std::time::Instant::now();
        while end.revents & libc::POLLHUP == 0 {
            assert!(start.elapsed().as_secs() < 10, "somebody reads");
            // SAFETY: `end` is one valid entry.
            assert!(unsafe { libc::poll(&mut end, 1, 1000) } > 0);
            std::thread::yield_now();
        }
        let mut cmd = Command::new(program);
        cmd.args(first).args(args).current_dir(dir.path());
        cmd.env_clear().env("LC_ALL", "C").stdout(writer);
        // SAFETY: both functions may be called there.
        unsafe {
            cmd.pre_exec(move || {
                if how == "blocked" {
                    let mut set = 0;
                    libc::sigaddset(&mut set, libc::SIGPIPE);
                    libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                } else if how == "ignored" {
                    libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                } else {
                    libc::fcntl(1, libc::F_SETNOSIGPIPE, 1);
                }
                Ok(())
            });
        }
        let done = cmd.output().unwrap();
        (done.status, String::from_utf8(done.stderr).unwrap())
    };
    let bin = env!("CARGO_BIN_EXE_jutils");
    for args in [
        &["/usr/bin/grep", "-rn", "needle", "t"][..],
        &["/usr/bin/grep", "-n", "needle", "t/f"],
        &["/bin/cat", "t/f"],
        &["/usr/bin/head", "-n", "2", "t/f"],
        &["/usr/bin/tail", "-n", "2", "t/f"],
        &["/usr/bin/sed", "-n", "1,2p", "t/f"],
        &["/usr/bin/sort", "t/f"],
        &["/usr/bin/wc", "-l", "t/f"],
        &["/bin/ls", "t"],
        &["/usr/bin/find", "t"],
    ] {
        let name = args[0].rsplit('/').next().unwrap();
        for how in ["ignored", "blocked", "a pipe that sends none"] {
            let want = run(args[0], &[], &args[1..], how);
            assert!(want.0.code().is_some(), "{want:?}");
            let got = run(bin, &[name], &args[1..], how);
            assert_eq!(got, want, "{args:?} {how}");
            if args[1] == "-rn" {
                assert_eq!(run(bin, &["batch", name], &args[1..], how), want, "{how}");
            }
        }
    }
    // A search of folders leaves private files out, also where macOS grep once took over.
    for first in [&[][..], &["batch"]] {
        let mut cmd = Command::new(bin);
        cmd.args(first).args(["grep", "-rn", "needle", "t"]);
        // SAFETY: signal may be called there.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
        let done = cmd.current_dir(dir.path()).env("LC_ALL", "C").output();
        assert_eq!(done.unwrap().stdout, b"t/f:1:needle\n", "{first:?}");
    }
    // Rust gives up with a message and an abort when it cannot print.
    for (bin, arg) in [
        (bin, "--help"),
        (bin, "--version"),
        (env!("CARGO_BIN_EXE_jutils-agent"), "--version"),
    ] {
        let done = run(bin, &[], &[arg], "ignored");
        assert_eq!((done.0.code(), done.1.as_str()), (Some(0), ""), "{arg}");
    }
}
