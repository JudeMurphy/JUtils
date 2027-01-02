//! `jutils failures` on real logs: Jest 30, Playwright, pytest 9, cargo and
//! Gradle 9, each green, red, killed or stopped early. Paths are shortened.
use std::process::Command;

const CUT: &str = "incomplete results";

#[test]
fn every_runner_log_names_its_failure_and_only_that() {
    // log, exit code of `failures`, text that must be there, text that must not
    let cases: &[(&str, i32, &[&str], &[&str])] = &[
        ("cargo-green", 0, &["3 passed; 0 failed"], &[CUT, "error"]),
        (
            "cargo-red",
            0,
            &["test wrong ... FAILED", "left: 2", "right: 3", "1 failed"],
            &[CUT, "test adds"],
        ),
        ("cargo-killed", 0, &["signal: 9, SIGKILL", CUT], &[]),
        ("gradle-green", 0, &["BUILD SUCCESSFUL"], &[CUT, "> Task"]),
        (
            "gradle-red",
            0,
            &[
                "ATest > wrong FAILED",
                "AssertionError at ATest.java:6",
                "3 tests completed, 1 failed",
            ],
            &["compileJava"],
        ),
        (
            "gradle-killed",
            0,
            &["exit value 137", "BUILD FAILED", CUT],
            &["compileJava"],
        ),
        ("jest-green", 0, &["1 passed, 1 total"], &[CUT, "●"]),
        (
            "jest-red",
            0,
            &["FAIL", "● adds", "Expected: 3", "1 failed, 1 passed"],
            &[CUT, "only noise\n", "\u{1b}"],
        ),
        ("jest-stop", 0, &["● a", "Expected: 2", "1 failed"], &[CUT]),
        // Jest prints nothing at all here. Only the exit code of the run tells.
        ("jest-killed", 2, &[], &["passed"]),
        ("pw-green", 0, &["1 passed"], &[CUT, "failed"]),
        (
            "pw-red",
            0,
            &["› adds", "Expected: 3", "1 failed", "1 passed"],
            &[CUT],
        ),
        (
            "pw-killed",
            0,
            &["› dies", "signal=SIGKILL", "1 failed"],
            &[],
        ),
        ("pw-stop", 0, &["› a", "1 failed", "2 did not run"], &[]),
        ("pytest-green", 0, &["1 passed"], &[CUT, "FAILED"]),
        (
            "pytest-red",
            0,
            &["assert (1 + 1) == 3", "FAILED test_red.py::test_adds"],
            &[CUT, "only noise"],
        ),
        ("pytest-killed", 0, &[CUT], &["passed"]),
        (
            "pytest-crash",
            0,
            &["Fatal Python error: Aborted", CUT],
            &[],
        ),
        ("pytest-stop", 0, &["Exit: database is gone", CUT], &[]),
    ];
    for (name, code, wanted, unwanted) in cases {
        let r = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .env_remove("COMMAND_MODE")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["failures", &format!("tests/logs/{name}.log")])
            .output()
            .unwrap();
        let out = String::from_utf8(r.stdout).unwrap();
        assert_eq!(r.status.code(), Some(*code), "{name}: {out}");
        for text in *wanted {
            assert!(out.contains(text), "{name} lacks {text:?}: {out}");
        }
        for text in *unwanted {
            assert!(!out.contains(text), "{name} has {text:?}: {out}");
        }
    }
    let files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/logs"));
    assert_eq!(files.unwrap().count(), cases.len(), "every log has a case");
}

#[test]
fn colored_pass_ends_the_block_without_hiding_runner_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runner.log");
    let mut log =
        b"test sample ... FAILED\rtest clean::case ... \x1b[32mok\x1b[0m\r\n   ignored".to_vec();
    // Split a color escape and a UTF-8 character at successive 128 KiB reads.
    log.resize(128 * 1024 - 3, b' ');
    log.extend_from_slice(
        b"\r\x1b[31merror:\x1b[0m bad \xff\x00\t \n\tcaret\x1b[\nKiLlEd (CORE DUMPED)\n",
    );
    log.resize(256 * 1024 - 9, b'x');
    log.extend_from_slice(
        "\rerror: 中\r+2 passed\n+3) suite.spec.ts\ntest result: ... ok".as_bytes(),
    );
    std::fs::write(&path, log).unwrap();
    assert_eq!(
        jcore::failures::command(path.to_str().unwrap()).unwrap(),
        "test sample ... FAILED\nerror: bad �\n\tcaret\nKiLlEd (CORE DUMPED)\nerror: 中\n\
         +3) suite.spec.ts\nincomplete results: check runner exit status\n\
         +2 passed\ntest result: ... ok\n",
    );
}

#[test]
fn controls_after_text_preserve_diagnostics_and_indentation() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("build.log");
    std::fs::write(
        &log,
        "   Compiling project v1\nerror:\x1b[31m broken\x1b[0m\n  at\tmain.rs:1  \n\
         x.sh: line 10: 123 Killed: 9 cmd\nfile.py Fatal Python error: Aborted\n",
    )
    .unwrap();
    assert_eq!(
        jcore::failures::command(log.to_str().unwrap()).unwrap(),
        "error: broken\n  at\tmain.rs:1\nx.sh: line 10: 123 Killed: 9 cmd\n\
         file.py Fatal Python error: Aborted\nincomplete results: check runner exit status\n"
    );
}

#[test]
fn repeated_pytest_collection_keeps_runner_output_separate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("build.log");
    std::fs::write(
        &path,
        "collecting ... collecting ... collected 2 items\nerror: held for pytest\n\
         ===== 2 passed in 0.1s =====\n1 test completed\nx.sh: line 9: 321 Killed: 9\n",
    )
    .unwrap();
    assert_eq!(
        jcore::failures::command(path.to_str().unwrap()).unwrap(),
        "x.sh: line 9: 321 Killed: 9\nincomplete results: check runner exit status\n\
         ===== 2 passed in 0.1s =====\n1 test completed\n"
    );
}
