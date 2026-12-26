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
