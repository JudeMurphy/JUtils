#![cfg(target_os = "macos")]
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    process::{Command, Output, Stdio},
};
fn cli(dir: &std::path::Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_jutils"));
    c.current_dir(dir).env("TMPDIR", dir).arg("run").args(args);
    c
}
fn text(r: &Output) -> String {
    String::from_utf8(r.stdout.clone()).unwrap()
}
#[test]
fn a_long_red_run_keeps_its_status_its_failure_and_the_whole_log() {
    let dir = tempfile::tempdir().unwrap();
    let script = "for i in $(seq 900); do echo \"test unit::case_$i ... ok\"; done\n\
        echo 'test unit::broken ... FAILED'; echo \"thread 'unit::broken' panicked at a.rs:1\" >&2\n\
        for i in $(seq 100); do echo \"test late::case_$i ... ok\"; done\n\
        echo 'test result: FAILED. 1000 passed; 1 failed'; echo 'cleaning up'; exit 7";
    let r = cli(dir.path(), &["--log", "all.log", "/bin/sh", "-c", script])
        .output()
        .unwrap();
    let out = text(&r);
    assert_eq!(r.status.code(), Some(7));
    assert!(out.len() < 3000, "{out}");
    for part in [
        "test unit::broken ... FAILED",
        "panicked at a.rs:1",
        "test result: FAILED",
        "cleaning up",
        "\nexit 7, ",
    ] {
        assert!(out.contains(part), "{part}: {out}");
    }
    let log = fs::read_to_string(dir.path().join("all.log")).unwrap();
    assert_eq!(log.lines().filter(|l| l.ends_with("... ok")).count(), 1000);
    assert!(log.ends_with("\njutils run: exit 7\n"));
}
#[test]
fn short_output_is_shown_whole_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let r = cli(
        dir.path(),
        &["/bin/sh", "-c", "echo one; echo two >&2; printf three"],
    )
    .output()
    .unwrap();
    let out = text(&r);
    assert_eq!(r.status.code(), Some(0));
    assert!(out.contains(".log\none\ntwo\nthree\nexit 0, "), "{out}");
    let log = out.lines().next().unwrap().strip_prefix("log ").unwrap();
    assert!(
        fs::read_to_string(log)
            .unwrap()
            .starts_with("one\ntwo\nthree")
    );
}
#[test]
fn an_unknown_or_killed_runner_still_shows_its_last_lines() {
    let dir = tempfile::tempdir().unwrap();
    let script = "seq 5000; echo 'stack gone'; kill -9 $$";
    let r = cli(dir.path(), &["/bin/sh", "-c", script])
        .output()
        .unwrap();
    let out = text(&r);
    assert_eq!(r.status.code(), Some(137));
    assert!(
        out.contains("4999\n5000\nstack gone\nexit 137 (signal 9), "),
        "{out}"
    );
}
#[test]
fn bad_starts_are_reported_and_an_old_log_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("old.log"), "keep").unwrap();
    for (args, code) in [
        (&["--log", "old.log", "/usr/bin/touch", "ran"][..], 2),
        (&["--unknown", "/usr/bin/touch", "ran"], 2),
        (&[], 2),
        (&["./no-such-program"], 127),
        (&["./old.log"], 126),
    ] {
        let r = cli(p, args).output().unwrap();
        assert_eq!(r.status.code(), Some(code), "{args:?}");
    }
    assert!(!p.join("ran").exists());
    assert_eq!(fs::read(p.join("old.log")).unwrap(), b"keep");
}
#[test]
fn a_stopped_run_stops_its_command_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    // The command says when it is ready, waits for input that never comes and notes the signal.
    let script = "trap 'echo stopped > note; exit 9' TERM; echo ready > ready; read x";
    let mut run = cli(dir.path(), &["--log", "log", "/bin/sh", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(run.stdout.take().unwrap());
    let mut first = String::new();
    out.read_line(&mut first).unwrap();
    assert!(first.starts_with("log "), "{first}");
    let ready = Command::new(env!("CARGO_BIN_EXE_jutils"))
        .current_dir(dir.path())
        .args(["wait", "--timeout", "30000", "file", "ready"])
        .status()
        .unwrap();
    assert!(ready.success());
    unsafe { libc::kill(run.id() as i32, libc::SIGTERM) };
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    let code = run.wait().unwrap().code();
    assert_eq!(code, Some(9), "{rest}");
    assert_eq!(fs::read(dir.path().join("note")).unwrap(), b"stopped\n");
}
#[test]
fn a_flood_of_failures_stays_readable() {
    let dir = tempfile::tempdir().unwrap();
    let script = "for i in $(seq 3000); do echo \"FAILED tests/test_a.py::test_$i\"; done; echo '=== 3000 failed in 9.10s ==='; exit 1";
    let r = cli(dir.path(), &["/bin/sh", "-c", script])
        .output()
        .unwrap();
    let out = text(&r);
    assert_eq!(r.status.code(), Some(1));
    assert!(
        out.contains("::test_1\n") && out.contains("... 2801 more report lines"),
        "{out}"
    );
    assert!(
        out.contains("=== 3000 failed in 9.10s ===\nexit 1, "),
        "{out}"
    );
    assert!(out.lines().count() < 230);
}
