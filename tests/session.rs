use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::symlink,
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};
use tempfile::TempDir;

struct Client {
    child: Child,
    output: BufReader<ChildStdout>,
}

fn fixture() -> TempDir {
    let tmp = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target")).unwrap();
    fs::write(tmp.path().join("test file"), b"first\nnext\n").unwrap();
    tmp
}

fn agent() -> Command {
    let mut c = Command::new(
        std::env::var_os("JUTILS_AGENT")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils-agent").into()),
    );
    c.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C");
    c
}

impl Client {
    fn new(root: &Path, flags: &[&str]) -> Self {
        Self::launch(agent(), root, flags)
    }
    fn launch(mut cmd: Command, root: &Path, flags: &[&str]) -> Self {
        let mut child = cmd
            .arg("--root")
            .arg(root)
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self { child, output }
    }
    fn write(&mut self, s: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{s}").unwrap();
    }
    fn receive(&mut self) -> Value {
        let mut answer = String::new();
        assert!(self.output.read_line(&mut answer).unwrap() > 0);
        serde_json::from_str(&answer).unwrap()
    }
    fn send(&mut self, req: Value) -> Value {
        self.write(&req.to_string());
        self.receive()
    }
    fn read(&mut self, reads: Value) -> Value {
        let result = self.send(json!({"id":"abc","reads":reads}));
        assert_eq!(result["id"], "abc");
        result["results"].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        if std::thread::panicking() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[test]
fn private_components_are_skipped_before_worker_reads() {
    let dir = fixture();
    fs::create_dir_all(dir.path().join("src/KeYs")).unwrap();
    fs::write(dir.path().join("src/KeYs/a"), "hidden").unwrap();
    fs::write(dir.path().join("src/open"), "keys\n").unwrap();
    let denied = agent()
        .arg("--root")
        .arg(dir.path().join("src/KeYs"))
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(2));
    let rows = Client::new(dir.path(), &[]).read(json!([
        ["index", "files", "src"],
        ["grep", "keys", "src/open"],
        ["cat", "src/KeYs/a"],
        ["ls", "-l", "src/KeYs"],
        ["index", "lines", "src/KeYs", "hidden"],
        ["understand", "src/KeYs", "hidden"]
    ]));
    assert_eq!(rows[0]["out"], "src/open\n");
    assert_eq!(rows[1]["out"], "keys\n");
    for row in &rows.as_array().unwrap()[2..] {
        assert_eq!(row["status"], 2, "{row}");
    }
}

/// macOS opens a file also by a name with other signs for the same letters.
#[test]
fn private_files_stay_closed_under_every_name_that_opens_them() {
    let dir = fixture();
    let root = dir.path();
    for name in [".ssh", "keys"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    for name in ".ssh/a keys/a credentials.json x.keystore x.key".split(' ') {
        fs::write(root.join(name), "hidden\n").unwrap();
    }
    let any_case = root.join("KEYS").exists();
    let mut client = Client::new(root, &[]);
    for name in [
        ".\u{df}h/a",
        ".\u{1e9e}h/a",
        ".s\u{17f}h/a",
        "\u{212a}eys/a",
        "credential\u{17f}.json",
        "x.key\u{fb05}ore",
        "x.key\u{fb06}ore",
        "x.\u{212a}ey",
    ] {
        if any_case {
            assert_eq!(fs::read(root.join(name)).unwrap(), b"hidden\n", "{name}");
        }
        let place = name.trim_end_matches("/a");
        let rows = client.read(json!([
            ["cat", name],
            ["head", "-n", "1", name],
            ["grep", "-c", "hidden", name],
            ["preview", "tail", "1", "9", name],
            ["ls", "-l", place],
            ["index", "files", place],
            ["index", "lines", place, "hidden"],
            ["understand", place, "hidden"]
        ]));
        assert_refused_without_output(rows.as_array().unwrap());
    }
    let denied = agent().arg("--root").arg(root.join(".\u{df}h")).output();
    assert_eq!(denied.unwrap().status.code(), Some(2));
}

fn git_in(root: &Path) -> impl Fn(&[&str]) -> Vec<u8> {
    let root = root.to_owned();
    move |args| {
        let out = Command::new("/usr/bin/git")
            .current_dir(&root)
            .env_clear()
            .env("HOME", &root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=Test", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    }
}

/// Git compares letter by letter, so for it this tracked file is not the private one.
#[test]
fn a_diff_shows_no_private_file_under_another_name() {
    let dir = fixture();
    let root = dir.path();
    let git = git_in(root);
    let tracked = root.join("credential\u{17f}.json");
    git(&["init", "-q"]);
    fs::write(&tracked, "public\n").unwrap();
    fs::write(root.join("Stra\u{df}e"), "one\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "start"]);
    fs::write(root.join("Stra\u{df}e"), "two\n").unwrap();
    for quoted in ["true", "false"] {
        git(&["config", "core.quotepath", quoted]);
        let mut client = Client::new(root, &["--git", "/usr/bin/git"]);
        let rows = client.read(json!([["git", "diff"]]));
        assert_eq!(rows[0]["out"].as_str().unwrap().as_bytes(), git(&["diff"]));
        fs::remove_file(&tracked).unwrap();
        fs::write(root.join("credentials.json"), "hidden\n").unwrap();
        let rows = client.read(json!([["git", "diff"]]));
        assert_refused_without_output(rows.as_array().unwrap());
        fs::remove_file(root.join("credentials.json")).unwrap();
        fs::write(&tracked, "public\n").unwrap();
    }
}

/// A rename shows lines of the old file, and the change report has a diff of its own.
#[test]
fn a_renamed_or_reported_file_with_a_private_name_stays_closed() {
    let dir = fixture();
    let root = dir.path();
    let git = git_in(root);
    let report = || {
        Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(root)
            .env("HOME", root)
            .arg("changes")
            .output()
            .unwrap()
    };
    let tracked = "credential\u{17f}.json";
    let rows = |last: &str| (0..9).map(|n| format!("MARKER {n}\n")).collect::<String>() + last;
    git(&["init", "-q"]);
    fs::write(root.join(tracked), rows("")).unwrap();
    fs::write(root.join("Stra\u{df}e"), "one\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "start"]);
    fs::write(root.join("Stra\u{df}e"), "two\n").unwrap();
    let shown = String::from_utf8(report().stdout).unwrap();
    assert!(shown.contains("+two"), "{shown}");
    fs::write(root.join(tracked), rows("more\n")).unwrap();
    for quoted in ["true", "false"] {
        git(&["config", "core.quotepath", quoted]);
        for _ in 0..2 {
            let out = report();
            assert!(!out.status.success());
            assert!(!String::from_utf8_lossy(&out.stdout).contains("MARKER"));
            git(&["add", tracked]);
        }
        git(&["reset", "-q"]);
    }
    git(&["mv", tracked, "plain.txt"]);
    git(&["add", "plain.txt"]);
    let names = git(&["diff", "--cached", "--name-only"]);
    assert_eq!(names, b"plain.txt\n", "Git did not see a rename");
    let mut client = Client::new(root, &["--git", "/usr/bin/git"]);
    let rows = client.read(json!([["git", "diff", "--cached"]]));
    assert_refused_without_output(rows.as_array().unwrap());
}

/// Git takes a path rule from the folder that it starts in, and its diff shows all of the repository.
#[test]
fn a_worker_below_the_top_shows_no_private_file_beside_it() {
    let dir = fixture();
    let root = dir.path();
    let git = git_in(root);
    let hidden = [".env", "Keys/a", "other/.env", "src/.env", "src/keys/b"];
    let open = ["open", "src/open"];
    let write = |text: &str| {
        for path in hidden.iter().chain(&open) {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    };
    git(&["init", "-q"]);
    write("one\n");
    git(&["add", "-Af"]);
    git(&["commit", "-qm", "start"]);
    write("MARKER\n");
    // This variable takes the meaning out of the rules, so Git may not see it.
    let literal = |cmd: &mut Command| {
        cmd.env("GIT_LITERAL_PATHSPECS", "1");
    };
    let mut report = Command::new(env!("CARGO_BIN_EXE_jutils"));
    literal(&mut report);
    let report = report.current_dir(root).env("HOME", root).arg("changes");
    let shown = String::from_utf8(report.output().unwrap().stdout).unwrap();
    assert_eq!(shown.matches("+MARKER").count(), open.len(), "{shown}");
    for (folder, odd) in [(root.to_owned(), false), (root.join("src"), true)] {
        let mut cmd = agent();
        if odd {
            literal(&mut cmd);
        }
        let mut client = Client::launch(cmd, &folder, &["--git", "/usr/bin/git"]);
        let rows = client.read(json!([["git", "diff"], ["git", "status"]]));
        let diff = rows[0]["out"].as_str().unwrap();
        assert_eq!(diff.matches("+MARKER").count(), open.len(), "{diff}");
        let status = rows[1].to_string().to_lowercase();
        assert!(status.contains("open") && !status.contains(".env") && !status.contains("keys"));
    }
}

#[test]
fn private_entries_never_produce_a_partial_ls() {
    let dir = fixture();
    fs::write(dir.path().join(".env"), "hidden").unwrap();
    let rows = Client::new(dir.path(), &[]).read(json!([
        ["ls", "-1", "."],
        ["ls", "-a", "."],
        ["ls", "-la", "."]
    ]));
    assert_eq!(rows[0]["out"], "test file\n");
    for row in &rows.as_array().unwrap()[1..] {
        assert_eq!(row["status"], 2, "{row}");
        assert!(row.get("out").is_none());
    }
}

fn assert_refused_without_output(rows: &[Value]) {
    for row in rows {
        assert_eq!(row["status"], 2, "{row}");
        assert!(row.get("out").is_none() && row.get("out_hex").is_none());
    }
}

#[test]
fn preview_bounds_each_line_before_the_worker_reply_limit() {
    let dir = fixture();
    let root = dir.path();
    let mut log = vec![b'x'; (256 << 10) + 1];
    log.extend_from_slice(b"\n\nlast\nok");
    fs::write(root.join("wide log"), log).unwrap();
    fs::write(root.join("accent"), "éclair").unwrap();
    fs::write(root.join(".env"), b"private").unwrap();
    symlink("wide log", root.join("alias")).unwrap();
    let mut client = Client::new(root, &[]);
    let rows = client.read(json!([
        ["preview", "head", "2", "3", "wide log"],
        ["preview", "tail", "2", "3", "wide log"],
        ["preview", "tail", "1", "2", "wide log"],
        ["preview", "head", "1", "1", "accent"],
        ["head", "-1", "wide log"],
        ["preview", "head", "1", "262145", "wide log"],
        ["preview", "head", "1", "3", "alias"],
        ["preview", "tail", "1", "3", ".env"],
        ["preview", "head", "1", "3", "../wide log"],
        ["preview", "tail", "01", "2", "test file"],
        ["preview", "head", "1", "0", "test file"],
        ["preview", "cat", "1", "2", "test file"],
        ["preview", "head", "1", "2", "test file", "extra"]
    ]));
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 13);
    assert_eq!(rows[0], json!({"status":0,"out":"xxx\n\n"}));
    assert_eq!(rows[1], json!({"status":0,"out":"las\nok"}));
    assert_eq!(rows[2], json!({"status":0,"out":"ok\n"}));
    assert_eq!(rows[3], json!({"status":0,"out_hex":"c30a"}));
    assert_refused_without_output(&rows[4..]);
}

#[test]
fn last_matches_preview_discards_oversize_hits_but_rejects_an_oversize_result() {
    let dir = fixture();
    let mut data = b"hit".to_vec();
    data.resize(8 << 20, b'x');
    data.extend_from_slice(b"\nhit\nmiss\nhit");
    fs::write(dir.path().join("log"), data).unwrap();
    let rows = Client::new(dir.path(), &[]).read(json!([
        ["preview", "rg", "9000000", "-nF", "tail", "2", "hit", "log"],
        ["preview", "rg", "9000000", "-nF", "tail", "3", "hit", "log"]
    ]));
    assert_eq!(rows[0], json!({"status":0,"out":"2:hit\n4:hit\n"}));
    assert_refused_without_output(&rows.as_array().unwrap()[1..]);
}

#[test]
fn last_matches_preview_validates_the_entire_file_before_replying() {
    let dir = fixture();
    let root = dir.path();
    let mut log = b"hit\n".repeat(70000);
    log.extend_from_slice(b"miss\nother\nhit");
    fs::write(root.join("log"), &log).unwrap();
    log[0] = 0;
    fs::write(root.join("binary"), log).unwrap();
    symlink("log", root.join("alias")).unwrap();
    let rows = Client::new(root, &[]).read(json!([
        ["preview", "rg", "8", "-n", "tail", "3", "hit|other", "log"],
        ["preview", "rg", "1", "-F", "tail", "2", "hit", "log"],
        ["preview", "rg", "2", "-nF", "tail", "1", "none", "log"],
        ["preview", "rg", "2", "-nF", "tail", "1", "hit", "binary"],
        ["preview", "rg", "2", "-nF", "tail", "1", "hit", "alias"],
        ["preview", "rg", "2", "-nF", "tail", "1", "hit", "../log"],
        ["preview", "rg", "2", "-nF", "tail", "01", "hit", "log"],
        ["preview", "rg", "2", "-nF", "tail", "129", "hit", "log"]
    ]));
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 8);
    assert_eq!(
        rows[0],
        json!({"status":0,"out":"70000:hi\n70002:ot\n70003:hi\n"})
    );
    assert_eq!(rows[1], json!({"status":0,"out":"h\nh\n"}));
    assert_eq!(rows[2], json!({"status":1,"out":""}));
    assert_refused_without_output(&rows[3..]);
}

#[test]
fn large_last_matches_number_rows_and_validate_the_skipped_prefix() {
    use std::os::unix::fs::FileExt;

    let dir = fixture();
    let root = dir.path();
    let mut file = fs::File::create(root.join("log")).unwrap();
    file.write_all(b"error 9\n").unwrap();
    let block = b"normal row here\n".repeat(1 << 16);
    for _ in 0..16 {
        file.write_all(&block).unwrap();
    }
    file.write_all(b"W12: first\nE03: second\nW95: last")
        .unwrap();
    let mut client = Client::new(root, &[]);
    let preview = |flag, n, term| json!(["preview", "rg", "24", flag, "tail", n, term, "log"]);
    let codes = preview("-n", "2", "^[EW][0-9]+:");
    let early = preview("-n", "3", "^(error|warning) [0-9]+");
    let rows = client.read(json!([codes, early]));
    assert_eq!(
        rows[0],
        json!({"status":0,"out":"1048579:E03: second\n1048580:W95: last\n"})
    );
    assert_eq!(rows[1], json!({"status":0,"out":"1:error 9\n"}));
    file.write_all_at(&[0xff], 0).unwrap();
    assert_refused_without_output(client.read(json!([codes])).as_array().unwrap());
    file.write_all_at(&[0], 0).unwrap();
    let fixed = preview("-nF", "2", ":");
    assert_refused_without_output(client.read(json!([fixed])).as_array().unwrap());
}

#[test]
fn search_preview_counts_the_line_number_and_checks_past_the_last_hit() {
    let dir = fixture();
    let root = dir.path();
    let mut log = vec![b'x'; 262145];
    log.extend_from_slice(b"match\n\nlast\nmatch");
    fs::write(root.join("wide"), &log).unwrap();
    log.push(0);
    fs::write(root.join("binary"), log).unwrap();
    fs::write(root.join(".env"), "match").unwrap();
    symlink("wide", root.join("alias")).unwrap();
    let rows = Client::new(root, &[]).read(json!([
        ["preview", "rg", "4", "-n", "match|last", "wide"],
        ["preview", "rg", "4", "-N", "-m", "2", "match|last", "wide"],
        ["preview", "rg", "4", "-N", "tail", "1", "m|last", "wide"],
        ["preview", "rg", "1", "-nF", "-m", "2", "match", "wide"],
        ["preview", "rg", "4", "-F", "-m", "1", "match", "wide"],
        ["preview", "rg", "4", "-n", "absent", "wide"],
        ["preview", "rg", "4", "-n", "-m", "1", "match", "binary"],
        ["preview", "rg", "4", "-n", "match", ".env"],
        ["preview", "rg", "4", "-n", "match", "alias"],
        ["preview", "rg", "4", "-n", "match", "../wide"],
        ["preview", "rg", "0", "-n", "match", "wide"],
        ["preview", "rg", "4", "-n", "-m", "0", "match", "wide"],
        ["preview", "rg", "4", "-n", "match", "wide", "extra"],
        ["preview", "rg", "4", "-N", "-m", "1", "match", "binary"],
        ["preview", "rg", "4", "-N", "match", "alias"],
        ["preview", "rg", "4", "-c", "match", "wide"]
    ]));
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 16);
    assert_eq!(rows[0], json!({"status":0,"out":"1:xx\n3:la\n4:ma\n"}));
    assert_eq!(rows[1], json!({"status":0,"out":"xxxx\nlast\n"}));
    assert_eq!(rows[2], json!({"status":0,"out":"matc\n"}));
    assert_eq!(rows[3], json!({"status":0,"out":"1\n4\n"}));
    assert_eq!(rows[4], json!({"status":0,"out":"xxxx\n"}));
    assert_eq!(rows[5], json!({"status":1,"out":""}));
    assert_refused_without_output(&rows[6..]);
}

#[test]
fn oversized_upper_bounds_are_refused_instead_of_matching_too_much() {
    let dir = fixture();
    let mut data = vec![b'x'; 257];
    data.extend_from_slice(b"\nx\n");
    fs::write(dir.path().join("runs"), data).unwrap();
    let overflow = "^x{1,999999999999999999999}$";
    let rows = Client::new(dir.path(), &[]).read(json!([
        ["preview", "rg", "4", "-n", "-m", "1", "^x{1,}$", "runs"],
        ["preview", "rg", "4", "-N", "-m", "1", "^x{1,256}$", "runs"],
        ["rg", "-n", "-m", "1", overflow, "runs"]
    ]));
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0], json!({"status":0,"out":"1:xx\n"}));
    assert_refused_without_output(&rows[1..]);
}

#[test]
fn class_subtraction_never_returns_the_subtracted_letter() {
    let dir = fixture();
    fs::write(dir.path().join("case.txt"), b"a\nz\n").unwrap();
    let pattern = "^[!--a]$|^z$";
    let rows = Client::new(dir.path(), &[]).read(json!([
        ["preview", "rg", "1", "-N", "-m", "1", pattern, "case.txt"],
        ["preview", "rg", "1", "-n", "-m", "1", pattern, "case.txt"]
    ]));
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_refused_without_output(rows);
}

#[test]
fn independent_bounded_records() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("binary"), [0, 255, 2]).unwrap();
    fs::write(root.join("big"), vec![b'x'; 262145]).unwrap();
    let mut client = Client::new(root, &[]);
    let rows = client.read(json!([
        ["grep", "-Fn", "missing", "test file"],
        ["cat", "binary"],
        ["cat", "big"],
        ["grep", "-Fn", "next", "test file"],
        ["wc", "-l", "test file"],
        ["grep", "-n", "-F", "next", "test file"]
    ]));
    assert_eq!(rows[0], json!({"out":"","status":1}));
    assert_eq!(rows[1], json!({"out_hex":"00ff02","status":0}));
    assert_eq!(rows[2]["status"], 2);
    assert!(rows[2].get("out").is_none());
    assert_eq!(rows[3]["out"], "2:next\n");
    assert_eq!(rows[4]["out"], "       2 test file\n");
    assert_eq!(rows[5], rows[3]);
    client.write("{");
    client.write(&"x".repeat(70000));
    for _ in 0..2 {
        assert_eq!(client.receive()["status"], 2);
    }
    for reads in [
        json!([]),
        json!(vec![vec!["cat", "test file"]; 129]),
        json!([["cat", "a\0b"]]),
        json!([["cat", 1]]),
    ] {
        assert_eq!(client.send(json!({"reads":reads}))["status"], 2);
    }
    assert_eq!(
        client.read(json!([["cat", "test file"]]))[0]["out"],
        "first\nnext\n"
    );
}

#[test]
fn multi_range_sed_reads_past_32_mib_and_rejects_a_late_nul() {
    let dir = fixture();
    let mut log = fs::File::create(dir.path().join("log")).unwrap();
    let block = b"x\n".repeat(65536);
    log.write_all(b"first\n").unwrap();
    for _ in 0..256 {
        log.write_all(&block).unwrap();
    }
    log.write_all(b"last").unwrap();
    let mut client = Client::new(dir.path(), &[]);
    let read = json!([["sed", "-n", "16777218p;1,2p;1p", "log"]]);
    assert_eq!(
        client.read(read.clone()),
        json!([{"status":0,"out":"first\nfirst\nx\nlast"}])
    );
    log.write_all(b"\0").unwrap();
    let rows = client.read(read);
    assert_eq!(rows[0]["status"], 2);
    assert!(rows[0].get("out").is_none() && rows[0].get("out_hex").is_none());
}

#[test]
fn limited_rg_keeps_the_first_matches_and_checks_the_entire_file() {
    let dir = fixture();
    let root = dir.path();
    let mut data = b"skip\nx\nx\n".to_vec();
    data.extend_from_slice(&b"x\n".repeat(40_000));
    fs::write(root.join("log"), &data).unwrap();
    let mut client = Client::new(root, &[]);
    let preview = json!(["rg", "-nF", "-m", "2", "x", "log"]);
    let rows = client.read(json!([
        ["rg", "-nF", "x", "log"],
        preview,
        ["rg", "-F", "-m", "1", "x", "log"],
        ["rg", "-Fn", "-m", "5", "missing", "log"]
    ]));
    assert_eq!(rows[0]["status"], 2); // All matches exceed the reply limit.
    assert_eq!(rows[1], json!({"status":0,"out":"2:x\n3:x\n"}));
    assert_eq!(rows[2], json!({"status":0,"out":"x\n"}));
    assert_eq!(rows[3], json!({"status":1,"out":""}));

    data.resize((128 << 10) - 3, b'\n');
    data.extend_from_slice(b"needle\nlate");
    fs::write(root.join("log"), &data).unwrap();
    let limited = json!(["rg", "-n", "-m", "2", "skip|x", "log"]);
    let rows = client.read(json!([
        limited,
        ["rg", "-n", "-m", "3", "needle|late", "log"],
        ["rg", "-n", "-m", "1", "miss|other", "log"],
        ["rg", "-N", "-m", "2", "needle|late", "log"],
        ["rg", "-N", "-m", "1", "miss|other", "log"]
    ]));
    assert_eq!(rows[0], json!({"status":0,"out":"1:skip\n2:x\n"}));
    let n = data.iter().filter(|&&b| b == b'\n').count();
    assert_eq!(
        rows[1],
        json!({"status":0,"out":format!("{n}:needle\n{}:late\n", n + 1)})
    );
    assert_eq!(rows[2], json!({"status":1,"out":""}));
    assert_eq!(rows[3], json!({"status":0,"out":"needle\nlate\n"}));
    assert_eq!(rows[4], rows[2]);

    data.resize(140_000, b'a');
    data.push(0);
    fs::write(root.join("log"), data).unwrap();
    fs::write(root.join(".env"), b"x\n").unwrap();
    symlink("test file", root.join("alias")).unwrap();
    let refused = client.read(json!([
        preview,
        limited,
        ["rg", "-N", "-m", "1", "skip|x", "log"],
        ["rg", "-n", "-m", "1", "x|y", ".env"],
        ["rg", "-n", "-m", "1", "next|x", "alias"],
        ["rg", "-n", "-m", "0", "next|x", "test file"],
        ["rg", "-nF", "-m", "1", "x", ".env"],
        ["rg", "-nF", "-m", "1", "next", "alias"],
        ["rg", "-nF", "-m", "0", "next", "test file"],
        ["rg", "-nF", "-m", "x", "next", "test file"]
    ]));
    for row in refused.as_array().unwrap() {
        assert_eq!(row["status"], 2);
        assert!(row.get("out").is_none() && row.get("out_hex").is_none());
    }
}

#[test]
fn rejects_escapes_stdin_and_execution() {
    let tmp = fixture();
    let root = tmp.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("keep"), "safe").unwrap();
    symlink("../test file", root.join("link")).unwrap();
    symlink("..", root.join("parent")).unwrap();
    let mut client = Client::new(&root, &[]);
    let queries = json!([
        ["cat", "../test file"],
        ["head", "parent/test file"],
        ["cat", "link"],
        ["diff", "keep", "link"],
        ["index", "lines", "..", "next"],
        ["index", "files", "parent"],
        ["cat", tmp.path().join("test file")],
        ["sed", "-i", "", "keep"],
        ["awk", "BEGIN {system(\"false\")}", "keep"],
        ["rm", "keep"],
        ["cp", "keep", "leak"],
        ["mkdir", "leak"],
        ["tr", "a", "b"],
        ["git", "status"],
        ["sh", "-c", "rm keep"],
        ["wc", "-l"],
        ["pipe", "cat", "keep"],
        ["find", ".", "-exec", "false"]
    ]);
    let rows = client.read(queries);
    assert_eq!(rows.as_array().unwrap().len(), 18);
    for row in rows.as_array().unwrap() {
        assert_eq!(row["status"], 2, "{row}");
    }
    assert_eq!(client.read(json!([["cat", "keep"]]))[0]["out"], "safe");
    assert!(!root.join("leak").exists());
}

#[test]
fn multiplexed_queries_and_edits() {
    let dir = fixture();
    let mut client = Client::new(dir.path(), &["--jobs", "4"]);
    for id in 0..100 {
        client.write(&json!({"id":id,"reads":[["index","lines",".","first"],["index","files","."],["index","lines",".","new"],["index","lines",".","first"]]}).to_string());
        if id % 5 == 4 {
            for i in id - 4..=id {
                let resp = client.receive();
                assert_eq!(resp["id"], i);
                let rows = &resp["results"];
                assert_eq!(rows[0], rows[3]);
                assert_eq!(rows[0]["out"], "test file:1:first\n");
                assert_eq!(rows[1]["out"], "test file\n");
                assert_eq!(rows[2]["status"], 1);
            }
        }
    }
    fs::write(dir.path().join("test file"), "newer\nnext\n").unwrap();
    let mut queries: Vec<_> = (0..100)
        .map(|n| json!(["basename", format!("a/entry{n}")]))
        .collect();
    queries.push(json!(["index", "lines", ".", "new"]));
    let rows = client.read(Value::Array(queries));
    assert_eq!(rows[100]["out"], "test file:1:newer\n");
    for n in 0..100 {
        assert_eq!(rows[n]["out"], format!("entry{n}\n"));
    }
}

#[test]
fn concurrent_projects_keep_identical_requests_isolated() {
    let roots: Vec<_> = (0..30).map(|_| fixture()).collect();
    let mut clients: Vec<_> = roots
        .iter()
        .map(|dir| Client::new(dir.path(), &["--jobs", "1"]))
        .collect();
    let reads: Vec<_> = [
        json!(["index", "lines", ".", "new"]),
        json!(["head", "test file"]),
        json!(["wc", "-l", "test file"]),
        json!(["cat", "test file"]),
    ]
    .into_iter()
    .cycle()
    .take(100)
    .collect();
    for version in ["old", "new"] {
        let request = json!({"id":version,"reads":reads}).to_string();
        for (n, (root, client)) in roots.iter().zip(&mut clients).enumerate() {
            fs::write(root.path().join("test file"), format!("{version}-{n}\n")).unwrap();
            client.write(&request);
        }
        for (n, client) in clients.iter_mut().enumerate() {
            let response = client.receive();
            assert_eq!(response["id"], version);
            let rows = response["results"].as_array().unwrap();
            assert_eq!(rows.len(), 100);
            let line = format!("{version}-{n}\n");
            let hit = if version == "old" {
                json!({"status":1,"out":""})
            } else {
                json!({"status":0,"out":format!("test file:1:{line}")})
            };
            for group in rows.as_chunks::<4>().0 {
                assert_eq!(group[0], hit);
                assert_eq!(group[1], json!({"status":0,"out":line}));
                assert_eq!(group[2], json!({"status":0,"out":"       1 test file\n"}));
                assert_eq!(group[3], group[1]);
            }
        }
    }
}

/// Agents read the skill to know what they can call.
#[test]
fn the_skill_names_the_tools_that_the_server_offers() {
    let tmp = fixture();
    fs::write(tmp.path().join("build.log"), "error: missing type\n").unwrap();
    fs::create_dir(tmp.path().join("src")).unwrap();
    fs::write(tmp.path().join("src/main.rs"), "fn main() {\n}\n").unwrap();
    let short = include_str!("../.agents/skills/jutils/SKILL.md");
    // The short skill is loaded in every session that uses it, the details only on demand.
    assert!(short.len() < 8 * 1024, "{} bytes", short.len());
    let details = include_str!("../.agents/skills/jutils/references/details.md");
    let skill = &format!("{short}{details}");
    let rows: Vec<_> = short
        .lines()
        .filter(|l| l.starts_with("| `jutils_"))
        .collect();
    for flags in [&["--mcp"][..], &["--mcp", "--trusted-git"]] {
        let mut c = Client::new(tmp.path(), flags);
        let init = json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}});
        let hello = c.send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":init}));
        assert_eq!(
            hello["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        let instructions = hello["result"]["instructions"].as_str().unwrap();
        for hint in ["JBash", "jutils git ls-files", "JTerm jterm-jobs", "done event"] {
            assert!(instructions.contains(hint), "missing guidance for {hint}");
        }
        assert!(instructions.contains("separate approval"));
        c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        let list = c.send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        let tools = list["result"]["tools"].as_array().unwrap();
        let offered: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        let named: Vec<_> = rows
            .iter()
            .filter(|l| flags.len() == 2 || !l.contains("--trusted-git"))
            .map(|l| l.split('`').nth(1).unwrap())
            .collect();
        assert_eq!(offered, named, "{flags:?}");
        for name in ["jutils_read", "jutils_understand", "jutils_search_many"] {
            assert!(instructions.contains(name) && offered.contains(&name));
        }
        // What the server cannot do has to lead to the command that can.
        for command in ["jutils batch", "jutils git", "jutils edit", "jutils run"] {
            assert!(
                instructions.contains(command) && short.contains(command),
                "{command}"
            );
        }
        for field in ["snippets", "index.reused", "index.rescanned"] {
            assert!(
                instructions.contains(field),
                "startup guidance missing {field}"
            );
            assert!(skill.contains(field), "skill missing {field}");
        }
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            let description = tool["description"].as_str().unwrap();
            match name {
                "jutils_read" => {
                    assert!(description.contains("queued"));
                    assert!(description.contains(":: filters are CLI-only"));
                    for preview in [
                        r#"["preview","tail","5","200","log"]"#,
                        r#"["preview","rg","200","-n","-m","5","error|warning","log"]"#,
                        r#"["preview","rg","200","-n","tail","5","error|warning","log"]"#,
                    ] {
                        assert!(description.contains(&preview.replace('"', "'")));
                        assert!(skill.contains(preview));
                    }
                    assert!(description.contains("rg -nF TEXT FILE :: head -5"));
                    assert!(description.contains("rg -cF TEXT FILE"));
                    assert!(description.contains("large literal counts"));
                    assert!(description.contains("large logs") && skill.contains("large logs"));
                    assert!(description.contains("-N") && skill.contains(r#""-N","-m","5""#));
                    assert!(description.contains("'-nF','-m','5'"));
                    assert!(description.contains("'-n','-m','5','error|warning'"));
                    assert!(skill.contains(r#"["rg","-n","-m","5","error|warning","file"]"#));
                    assert!(description.contains("1,3p;20,22p"));
                    // Every example of the description is a read that the server takes.
                    for (n, example) in description.split("['").skip(1).enumerate() {
                        let words = example.split("']").next().unwrap().split("','");
                        let read: Vec<_> = words
                            .map(|w| match w {
                                "file" | "log" | "a.rs" | "b.rs" => "src/main.rs",
                                w => w,
                            })
                            .collect();
                        let call = json!({"name":"jutils_read","arguments":{"reads":[read]}});
                        let reply = c.send(
                            json!({"jsonrpc":"2.0","id":100 + n,"method":"tools/call","params":call}),
                        );
                        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
                        let rows: Value = serde_json::from_str(text).unwrap();
                        assert!(rows[0]["status"].as_i64().unwrap() < 2, "{read:?}: {text}");
                    }
                }
                "jutils_understand" | "jutils_impact" => assert!(description.contains("snippets")),
                _ => (),
            }
        }
        assert!(
            !instructions.contains("jutils_changes") && !instructions.contains("jutils_impact")
        );
    }
}

#[test]
fn mcp_requires_handshake_and_has_no_shell() {
    let tmp = fixture();
    let mut c = Client::new(tmp.path(), &["--mcp"]);
    let req = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":42,"method":method,"params":params});
    let list = req("tools/list", json!({}));
    assert_eq!(c.send(list.clone())["error"]["code"], -32600);
    let init=c.send(req("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}})));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert_eq!(c.send(list)["result"]["tools"][0]["name"], "jutils_read");
    let call = |reads: Value| {
        req(
            "tools/call",
            json!({"name":"jutils_read","arguments":{"reads":reads}}),
        )
    };
    let answer = c.send(call(json!([
        ["sed", "-n", "1p", "test file"],
        ["index", "lines", ".", "xt"],
        ["grep", "-F", "-n", "next", "test file"]
    ])));
    let result = &answer["result"];
    assert_eq!(result["isError"], false);
    let rows: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rows[0]["out"], "first\n");
    assert_eq!(rows[1]["out"], "test file:2:next\n");
    assert_eq!(rows[2], json!({"status":0, "out":"2:next\n"}));
    assert_eq!(
        c.send(call(json!([["git", "status"]])))["result"]["isError"],
        true
    );
    assert_eq!(
        c.send(req("tools/call", json!({"name":"exec","arguments":{}})))["error"]["code"],
        -32602
    );
    assert_eq!(c.send(req("ping", json!({})))["id"], 42);
    assert_eq!(
        agent()
            .args(["--mcp", "--git", "/usr/bin/git"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn fresh_git_deltas_and_batch_objects() {
    let dir = fixture();
    let git = |args: &[&str]| {
        let out = Command::new("/usr/bin/git")
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    git(&["init", "-q"]);
    git(&["add", "test file"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=t@example.invalid",
        "commit",
        "-qm",
        "start",
    ]);
    let mut c = Client::new(dir.path(), &["--git", "/usr/bin/git"]);
    let changes = json!([["git", "changes"]]);
    assert_eq!(
        c.read(changes.clone())[0],
        json!({"status":0,"initial":true,"added":"","removed":""})
    );
    fs::write(dir.path().join("test file"), "dirty\n").unwrap();
    fs::write(dir.path().join("new\nname"), "new\n").unwrap();
    fs::create_dir_all(dir.path().join("src/KeYs")).unwrap();
    fs::write(dir.path().join("src/KeYs/untracked"), "hidden").unwrap();
    let change = c.read(changes.clone())[0].clone();
    assert_eq!(change["added"], " M test file\u{0}?? new\nname\0");
    assert_eq!(c.read(changes.clone())[0]["added"], "");
    let rows = c.read(json!([
        ["git", "status"],
        ["git", "objects", "HEAD:test file", ":test file"],
        ["git", "sizes", "HEAD:test file"],
        ["git", "diff"],
        ["git", "checkout", "."],
        ["git", "objects", "HEAD\nbad"],
        ["git", "objects", "HEAD:src/KeYs/a"],
        ["git", "sizes", ":0:.env"]
    ]));
    assert_eq!(rows[0]["out"], change["added"]);
    let hash = String::from_utf8(git(&["rev-parse", "HEAD:test file"])).unwrap();
    let header = format!("{} blob 11\n", hash.trim());
    assert_eq!(rows[1]["out"], format!("{header}first\nnext\n\n").repeat(2));
    assert_eq!(rows[2]["out"], header);
    assert_eq!(rows[3]["out"].as_str().unwrap().as_bytes(), git(&["diff"]));
    assert_refused_without_output(&rows.as_array().unwrap()[4..]);
    // Such a branch is not a path.
    let next = c.read(json!([["git", "sizes", "topic/keys:a"]]));
    assert_eq!(next[0]["out"], "topic/keys:a missing\n");
    fs::remove_file(dir.path().join("new\nname")).unwrap();
    git(&["add", "test file"]);
    let new = c.read(changes);
    assert_eq!(new[0]["removed"], change["added"]);
    assert_eq!(new[0]["added"], "M  test file\0");
    let next = c.read(json!([["git", "objects", ":test file"]]));
    assert!(
        next[0]["out"]
            .as_str()
            .unwrap()
            .ends_with("blob 6\ndirty\n\n")
    );
}

/// `changes` and a session read a checkout. Neither may start what its settings name.
#[test]
fn a_checkout_is_read_without_the_programs_it_names() {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture();
    let p = dir.path();
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("/usr/bin/git")
            .current_dir(dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", p)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=Test", "-c", "user.email=t@example.invalid"])
            .args(["-c", "core.fsmonitor=false"])
            .args(["-c", "protocol.file.allow=always"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
    };
    let hook = p.join("hook");
    fs::write(&hook, "#!/bin/sh\ntouch \"$0.ran\"\ncat\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let evil = hook.to_str().unwrap();
    for name in ["lib", "main"] {
        let r = p.join(name);
        fs::create_dir(&r).unwrap();
        git(&r, &["init", "-q"]);
        fs::write(r.join("a.rs"), "one\n").unwrap();
        git(&r, &["add", "a.rs"]);
        git(&r, &["commit", "-qm", "first"]);
    }
    let main = p.join("main");
    let sub = main.join("sub");
    git(&main, &["submodule", "--quiet", "add", "../lib", "sub"]);
    git(&main, &["commit", "-qm", "second"]);
    fs::write(main.join("a.rs"), "two\n").unwrap();
    fs::write(sub.join("a.rs"), "two\n").unwrap();
    // Status and errors of the command, then those of the session.
    let read = || {
        let r = Command::new(env!("CARGO_BIN_EXE_jutils"))
            .current_dir(&main)
            .env("HOME", p)
            .arg("changes")
            .output()
            .unwrap();
        let mut c = Client::new(&main, &["--git", "/usr/bin/git"]);
        let rows = [
            json!(["git", "status"]),
            json!(["git", "changes"]),
            json!(["git", "diff"]),
            json!(["git", "objects", ":a.rs"]),
            json!(["git", "sizes", ":0:a.rs"]),
        ]
        .map(|a| c.read(json!([a]))[0].clone());
        let text = String::from_utf8(r.stdout).unwrap();
        (r.status.success(), text, rows)
    };
    for repo in [&main, &sub] {
        git(repo, &["config", "core.fsmonitor", evil]);
    }
    // Only the submodule knows this filter, so it cannot be switched off from outside.
    git(&sub, &["config", "filter.s.clean", evil]);
    fs::write(sub.join(".gitattributes"), "a.rs filter=s\n").unwrap();
    let (ok, text, rows) = read();
    assert!(
        !p.join("hook.ran").exists(),
        "fsmonitor or submodule filter"
    );
    assert!(ok && text.contains("+two"), "{text}");
    for row in &rows {
        assert_eq!(row["status"], 0, "{row}");
    }
    assert!(rows[2]["out"].as_str().unwrap().contains("+two"));
    // A moved submodule is named with its commits, without a look inside.
    fs::remove_file(sub.join(".gitattributes")).unwrap();
    git(&sub, &["commit", "-qam", "third"]);
    git(&sub, &["config", "diff.external", evil]);
    git(&main, &["config", "diff.submodule", "diff"]);
    let (_, text, rows) = read();
    assert!(!p.join("hook.ran").exists(), "submodule");
    for text in [&text, rows[2]["out"].as_str().unwrap()] {
        assert!(text.contains("+Subproject commit "), "{text}");
    }
    // A changed file that needs a filter is an error, not a guess.
    git(&main, &["config", "filter.f.clean", evil]);
    fs::write(main.join(".gitattributes"), "a.rs filter=f\n").unwrap();
    let (ok, text, rows) = read();
    assert!(!p.join("hook.ran").exists(), "filter");
    assert!(!ok && text.is_empty(), "{text}");
    assert_ne!(rows[2]["status"], 0, "{}", rows[2]);
}

#[test]
fn fused_reads_match_independent_commands_even_at_boundaries() {
    let tmp = fixture();
    let mut client = Client::new(tmp.path(), &[]);
    let queries = json!([
        ["head", "test file"],
        ["tail", "test file"],
        ["cat", "test file"],
        ["wc", "-l", "test file"],
        ["wc", "-c", "test file"],
        ["head", "-n", "2", "test file"],
        ["tail", "-n", "2", "test file"],
        ["tail", "-n", "01", "test file"],
        ["sed", "-n", "3,7p", "test file"],
        ["sed", "-n", "$p", "test file"],
        ["grep", "-Fn", "z", "test file"],
        ["grep", "-F", "x", "test file"],
        ["grep", "-Fn", "y", "test file"],
    ]);
    for n in [
        0, 1, 2, 15, 127, 8191, 8192, 8193, 131071, 131072, 131073, 262144, 262145,
    ] {
        let mut data = vec![b'x'; n];
        for i in (0..n).step_by(127) {
            data[i] = b'\n';
        }
        if n > 2 {
            data[2] = b'z';
        }
        if n == 15 {
            data[9] = 255;
        }
        if n == 127 {
            data[10] = 0;
        }
        fs::write(tmp.path().join("test file"), data).unwrap();
        let all = client.read(queries.clone());
        for (i, query) in queries.as_array().unwrap().iter().enumerate() {
            let single = client.read(json!([query]));
            assert!(all[i] == single[0], "size={n} read={query}");
        }
    }
    fs::write(tmp.path().join("test file"), vec![b'X'; 262144]).unwrap();
    let huge = client.send(json!({"reads":vec![vec!["cat","test file"];128]}));
    assert_eq!(huge["status"], 2);
    assert_eq!(
        client.read(json!([["head", "-c", "1", "test file"]]))[0]["out"],
        "X"
    );
}

#[test]
fn giant_record_is_rejected_and_protocol_stays_open() {
    let tmp = fixture();
    let f = fs::File::create(tmp.path().join("long")).unwrap();
    f.set_len((32 << 20) + 1).unwrap();
    let mut c = Client::new(tmp.path(), &[]);
    let rows = c.read(json!([
        ["grep", "-aF", "missing", "long"],
        ["cut", "-f", "1", "long"]
    ]));
    for row in rows.as_array().unwrap() {
        assert_eq!(row["status"], 2);
    }
    assert_eq!(
        c.read(json!([["head", "-n", "1", "test file"]]))[0]["out"],
        "first\n"
    );
}

#[test]
fn context_tracks_edits_and_rejects_escapes() {
    let tmp = fixture();
    let dir = tmp.path();
    let path = dir.join("api.rs");
    fs::write(
        &path,
        "pub fn process_payment() { send(); }\nfn send() {}\n",
    )
    .unwrap();
    fs::create_dir(dir.join("tests")).unwrap();
    fs::write(
        dir.join("tests/api.rs"),
        "#[test]\nfn pays() { process_payment(); }\n",
    )
    .unwrap();
    fs::create_dir(dir.join("target")).unwrap();
    fs::write(dir.join("target/bogus.rs"), "pub fn process_payment() {}").unwrap();
    symlink("api.rs", dir.join("alias.rs")).unwrap();
    let mut c = Client::new(dir, &[]);
    let q = json!([["understand", ".", "payment processing"]]);
    let first = c.read(q.clone());
    let ctx = &first[0]["context"];
    assert_eq!(ctx["index"]["parsed"], 2, "{first}");
    assert_eq!(ctx["definitions"][0]["name"], "process_payment");
    assert_eq!(ctx["callers"][0]["caller"], "pays");
    assert_eq!(ctx["dependencies"][0]["name"], "send");
    assert_eq!(ctx["tests"], json!(["tests/api.rs"]));
    let snippets = ctx["snippets"].as_array().expect("surrounding source");
    assert!(
        snippets
            .iter()
            .any(|s| s["test"] == true && s["text"].as_str().unwrap().contains("#[test]"))
    );
    for (role, text) in [
        ("definition", "fn send()"),
        ("caller", "process_payment();"),
    ] {
        assert!(
            snippets
                .iter()
                .any(|s| s["role"] == role && s["text"].as_str().unwrap().contains(text)),
            "{ctx}"
        );
    }
    let warm = c.read(q.clone());
    assert_eq!(warm[0]["context"]["index"]["parsed"], 0);
    assert_eq!(warm[0]["context"]["index"]["reused"], 2);
    assert_eq!(warm[0]["context"]["index"]["rescanned"], 0);
    let stamp = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(
        &path,
        "pub fn process_payment() { post(); }\nfn post() {}\n",
    )
    .unwrap();
    fs::File::open(&path).unwrap().set_modified(stamp).unwrap();
    let next = c.read(q);
    assert_eq!(next[0]["context"]["index"]["parsed"], 1);
    assert_eq!(next[0]["context"]["index"]["rescanned"], 1);
    assert_eq!(next[0]["context"]["index"]["reused"], 1);
    assert!(
        !next[0]["context"]["snippets"]
            .to_string()
            .contains("fn send()")
    );
    assert_eq!(next[0]["context"]["dependencies"][0]["name"], "post");
    fs::write(
        dir.join("replacement"),
        "pub fn process_payment() { push(); }\nfn push() {}\n",
    )
    .unwrap();
    fs::rename(dir.join("replacement"), &path).unwrap();
    let atomic = c.read(json!([["understand", ".", "process_payment"]]));
    assert_eq!(atomic[0]["context"]["index"]["parsed"], 1);
    assert_eq!(atomic[0]["context"]["dependencies"][0]["name"], "push");
    let blocked = c.read(json!([
        ["understand", "..", "post"],
        ["understand", "alias.rs", "post"],
        ["git", "impact", "."]
    ]));
    assert!(blocked.as_array().unwrap().iter().all(|r| r["status"] == 2));
}

#[test]
fn many_literals_match_a_single_ripgrep_pass() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/s"),
        "unmatched\nneedle511 needle001\nneedle005\r\nλ needle011",
    )
    .unwrap();
    let mut c = Client::new(dir, &[]);
    let mut command = vec!["index".to_string(), "many".to_string(), "src".to_string()];
    let mut rg = Command::new("rg");
    rg.current_dir(dir).args([
        "--no-config",
        "--no-ignore",
        "--hidden",
        "-nFH",
        "--sort",
        "path",
    ]);
    for i in 0..512 {
        let key = format!("needle{i:03}");
        rg.arg("-e").arg(&key);
        command.push(key);
    }
    let control = rg.arg("src").output().unwrap();
    assert!(control.status.success());
    for _ in 0..2 {
        let rows = c.read(json!([command]));
        assert_eq!(rows[0]["status"], 0);
        assert_eq!(rows[0]["out"].as_str().unwrap().as_bytes(), control.stdout);
    }
    fs::write(dir.join("src/s"), "nothing\n").unwrap();
    assert_eq!(c.read(json!([command]))[0]["status"], 1);
    command.push("another".to_string());
    assert_eq!(c.send(json!({"reads":[command]}))["status"], 2);
}

#[test]
fn mcp_understand_returns_structured_context_without_git() {
    let tmp = fixture();
    fs::write(
        tmp.path().join("service.py"),
        "def payment():\n    return 42\n",
    )
    .unwrap();
    let mut c = Client::new(tmp.path(), &["--mcp"]);
    let request = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":"q","method":method,"params":params});
    c.send(request(
        "initialize",
        json!({"protocolVersion":"2025-11-25"}),
    ));
    c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let tools = c.send(request("tools/list", json!({})));
    assert_eq!(tools["result"]["tools"][1]["name"], "jutils_understand");
    let call = |args: Value| {
        request(
            "tools/call",
            json!({"name":"jutils_understand","arguments":args}),
        )
    };
    assert_eq!(
        c.send(call(json!({"query":"payment","git":true})))["error"]["code"],
        -32602
    );
    let result = c.send(call(json!({"query":"payment","full":true})));
    assert_eq!(result["result"]["isError"], false);
    let ctx: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ctx["definitions"][0]["path"], "service.py");
    assert_eq!(ctx["definitions"][0]["line"], 1);
}

#[test]
fn mcp_symbol_batches_match_reads_and_refresh_after_edits() {
    let tmp = fixture();
    let src = tmp.path().join("src");
    fs::create_dir(&src).unwrap();
    symlink("src", tmp.path().join("alias")).unwrap();
    let file = src.join("api.rs");
    fs::write(&file, "fn start() { step(); }\nfn step() {}\n").unwrap();
    let mut c = Client::new(tmp.path(), &["--mcp"]);
    let request = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":3,"method":method,"params":params});
    c.send(request(
        "initialize",
        json!({"protocolVersion":"2025-06-18"}),
    ));
    c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let call = |args: Value| {
        request(
            "tools/call",
            json!({"name":"jutils_understand","arguments":args}),
        )
    };
    let rows = |reply: Value| -> Value {
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let batch = call(json!({"root":"src","query":["start","step","start"],"full":true}));
    let first = rows(c.send(batch.clone()));
    assert_eq!(first[0]["context"]["index"]["parsed"], 1);
    assert_eq!(first.as_array().unwrap().len(), 3);
    assert_eq!(first[1]["context"]["index"]["parsed"], 0);
    assert_eq!(first[1]["context"]["callers"][0]["caller"], "start");
    assert_eq!(first[0], first[2]);
    let mixed = request(
        "tools/call",
        json!({"name":"jutils_read","arguments":{"reads":[
            ["understand","src","start","full"],["understand","src","step","full"],["understand","src","start","full"]
        ]}}),
    );
    assert_eq!(rows(c.send(batch.clone())), rows(c.send(mixed)));
    fs::write(&file, "fn start() { next(); }\nfn next() {}\n").unwrap();
    let next = rows(c.send(batch));
    assert_eq!(next[0]["context"]["callees"][0]["name"], "next");
    assert_eq!(next[1]["context"]["definitions"], json!([]));
    let partial = c.send(call(json!({"root":"src","query":["next","   "]})));
    assert_eq!(partial["result"]["isError"], true);
    let partial = rows(partial);
    assert_eq!(partial[0]["status"], 0);
    assert_eq!(partial[1]["status"], 2);
    for root in ["..", "/", "alias"] {
        let denied = c.send(call(json!({"root":root,"query":["start","step"]})));
        assert_eq!(denied["result"]["isError"], true);
        assert!(
            rows(denied)
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["status"] == 2)
        );
    }
    for query in [
        json!([]),
        json!(["start", false]),
        json!(["x\0y"]),
        json!([["git", "status"]]),
        json!(vec!["x"; 129]),
    ] {
        assert_eq!(
            c.send(call(json!({"query":query})))["error"]["code"],
            -32602
        );
    }
    let max = call(json!({"root":"src","query":vec!["start";128],"full":true}));
    assert_eq!(rows(c.send(max.clone())).as_array().unwrap().len(), 128);
    fs::write(
        &file,
        format!("fn start() {{ /* {} */ }}", "a".repeat(17000)),
    )
    .unwrap();
    assert_eq!(c.send(max)["error"]["code"], -32602);
    assert_eq!(
        rows(c.send(call(json!({"root":"src","query":["start"]}))))[0]["status"],
        0
    );
}

#[test]
fn impact_handles_spaces_untracked_files_and_deletions() {
    let tmp = fixture();
    let dir = tmp.path();
    let git = |args: &[&str]| {
        let output = Command::new("/usr/bin/git")
            .env_clear()
            .env("HOME", dir)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-q"]);
    fs::write(
        dir.join("my api.rs"),
        "fn kept() {}\nfn compute() { run(1); }\nfn other() {}\n",
    )
    .unwrap();
    fs::write(dir.join("del.rs"), "fn deleted() {}\n").unwrap();
    fs::write(dir.join("test_api.py"), "def test_call():\n    compute()\n").unwrap();
    git(&["add", "."]);
    let commit = |message: &str| {
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qam",
            message,
        ]);
    };
    commit("base");
    let mut c = Client::new(dir, &["--git", "/usr/bin/git"]);
    let req = json!([["git", "impact", "."]]);
    assert_eq!(c.read(req.clone())[0]["context"]["changes"], json!([]));
    fs::write(
        dir.join("my api.rs"),
        "fn kept() {}\nfn compute() { run(2); }\nfn other() {}\n",
    )
    .unwrap();
    git(&["add", "my api.rs"]);
    fs::remove_file(dir.join("del.rs")).unwrap();
    fs::write(dir.join("new.js"), "function added() { return 1; }").unwrap();
    let first = c.read(req.clone());
    let ctx = &first[0]["context"];
    assert_eq!(ctx["changes"].as_array().map(Vec::len), Some(3), "{first}");
    assert_eq!(ctx["changes"][0]["kind"], "D");
    assert_eq!(ctx["changes"][1]["path"], "my api.rs");
    assert_eq!(ctx["changes"][1]["ranges"], json!([[2, 2]]));
    assert_eq!(ctx["changes"][2]["kind"], "?");
    assert!(
        ctx["tests"]
            .as_array()
            .unwrap()
            .contains(&json!("test_api.py"))
    );
    assert!(
        !ctx["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "kept")
    );
    fs::write(
        dir.join("my api.rs"),
        "fn kept() {}\nfn compute() { run(3); }\nfn other() {}\n",
    )
    .unwrap();
    let next = c.read(req.clone());
    assert!(
        next[0]["context"]["definitions"]
            .to_string()
            .contains("run(3)")
    );

    symlink("my api.rs", dir.join("del.rs")).unwrap();
    fs::rename(dir.join("new.js"), dir.join("M tagged\tname.js")).unwrap();
    git(&["config", "diff.interHunkContext", "8"]);
    fs::write(
        dir.join("my api.rs"),
        "fn kept() { x(); }\nfn compute() { run(1); }\nfn other() { y(); }\n",
    )
    .unwrap();
    let typed = c.read(req.clone());
    let changes = &typed[0]["context"]["changes"];
    assert_eq!(changes[0]["kind"], "T", "{typed}");
    assert_eq!(changes[0]["ranges"], json!([[1, 1]]));
    assert_eq!(changes[1]["ranges"], json!([[1, 1], [3, 3]]));
    assert_eq!(changes[2]["path"], "M tagged\tname.js");

    // Construct an unmerged index whose working copy still matches HEAD.
    // Git diff HEAD alone would incorrectly report a clean tree.
    git(&["add", "-A"]);
    commit("ours");
    fs::write(dir.join("my api.rs"), "fn theirs() {}\n").unwrap();
    commit("theirs");
    git(&["read-tree", "HEAD^"]);
    git(&["read-tree", "-i", "-m", "HEAD^^", "HEAD^", "HEAD"]);
    let conflict = c.read(req);
    assert_eq!(conflict[0]["status"], 2, "{conflict}");
    assert!(
        conflict[0]["error"]
            .as_str()
            .unwrap()
            .contains("unresolved merge")
    );
}

#[test]
fn never_round_request_ids() {
    let tmp = fixture();
    let mut raw = Client::new(tmp.path(), &[]);
    raw.write(r#"{"id":18446744073709551616,"reads":[["cat","test file"]]}"#);
    let error = raw.receive();
    assert_eq!(error["status"], 2);
    assert!(error.get("results").is_none());
    let id = "18446744073709551616";
    let next = raw.send(json!({"id":id,"reads":[["cat","test file"]]}));
    assert_eq!(next["id"], id);
    let mut mcp = Client::new(tmp.path(), &["--mcp"]);
    mcp.write(r#"{"jsonrpc":"2.0","id":18446744073709551617,"method":"ping"}"#);
    let error = mcp.receive();
    assert!(error["id"].is_null());
    assert_eq!(error["error"]["code"], -32600);
}

#[test]
fn structured_paths_and_batched_context_survive_edits_and_errors() {
    let tmp = fixture();
    let root = tmp.path();
    let path = "odd:\nsource.rs";
    fs::write(root.join(path), "fn alpha() { beta(); }\nfn beta() {}\n").unwrap();
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(root.join("lib/other.rs"), "fn beta() { extra(); }\n").unwrap();
    let mut client = Client::new(root, &[]);
    let reads = json!([
        ["understand", ".", "alpha"],
        ["understand", ".", "!!!"],
        ["understand", ".", "beta", "full"],
        ["understand", ".", "alpha"],
        ["understand", "lib", "beta"],
        ["index", "lines", ".", "beta"],
        ["index", "many", ".", "alpha", "beta"],
        ["understand", ".", " "],
        ["understand", ".", "alpha", "extra"],
        ["understand", "..", "beta"]
    ]);
    let result = client.read(reads.clone());
    assert_eq!(result[0]["context"]["definitions"][0]["path"], path);
    assert_eq!(result[0], result[3]);
    assert_eq!(
        result[2]["context"]["definitions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(result[2]["context"]["index"]["parsed"], 0);
    assert_eq!(
        result[4]["context"]["definitions"][0]["path"],
        "lib/other.rs"
    );
    for i in [1, 5, 6, 7, 8, 9] {
        assert_eq!(result[i]["status"], 2, "{result}");
    }
    fs::write(root.join(path), "fn alpha() { zeta(); }\nfn zeta() {}\n").unwrap();
    let next = client.read(reads);
    assert_eq!(next[0]["context"]["callees"][0]["name"], "zeta");
    assert_eq!(
        next[2]["context"]["definitions"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn directory_watches_do_not_exhaust_small_descriptor_tables() {
    use std::os::unix::process::CommandExt;
    let tmp = fixture();
    let root = tmp.path();
    for i in 0..84 {
        fs::create_dir(root.join(format!("d{i}"))).unwrap();
    }
    let mut cmd = agent();
    // SAFETY: only the child changes its descriptor limit before exec.
    unsafe {
        cmd.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 24,
                rlim_max: 24,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut c = Client::launch(cmd, root, &[]);
    for i in 0..10 {
        let name = format!("d{i}/file.rs");
        fs::write(root.join(&name), format!("fn entry{i}() {{}}")).unwrap();
        let list = c.read(json!([["index", "files", "."]]));
        assert!(list[0]["out"].as_str().unwrap().contains(&name));
        let result = c.read(json!([
            ["understand", ".", format!("entry{i}")],
            ["cat", name]
        ]));
        assert_eq!(
            result[0]["context"]["definitions"][0]["path"], name,
            "{result}"
        );
        assert_eq!(result[1]["status"], 0);
    }
}

#[test]
fn shared_reads_never_expose_replace_or_paths_outside_root() {
    let tmp = fixture();
    fs::write(tmp.path().join("empty"), "").unwrap();
    symlink("..", tmp.path().join("escape")).unwrap();
    let reads = json!([
        ["grep", "-nE", "^fir|ext$", "test file"],
        ["grep", "-F", "-e", "first", "-e", "next", "test file"],
        ["shasum", "-a", "256", "empty"],
        ["sed", "-n", "2p;1,2p", "test file"],
        ["head", "-1", "test file"],
        ["tail", "-1", "test file"],
        ["wc", "-l", "empty", "test file"],
        ["sed", "-n", "/^fir/,/ext$/p;/x/p", "test file"],
        ["ls", "-t", "."],
        ["ls", "-t", "escape/."],
        ["sed", "-n", "/a/w bad", "test file"],
        ["ls", "-d", ".."],
        ["ls", "-d", "escape"],
        ["ls", "empty", ".."],
        ["ls", "-dt", "empty", "escape/empty"],
        ["ls", ".", "escape"],
        ["sed", "-n", "/a/p", "../empty"],
        ["sed", "-n", "/a/,$p", "escape/empty"],
        ["wc", "-l", "test file", "../test file"],
        ["shasum", "-a", "256", "../empty"],
        ["replace", "test file", "--files", "test file", "empty"]
    ]);
    let mut worker = Client::new(tmp.path(), &[]);
    let expected = worker.read(reads.clone());
    assert_eq!(expected[0]["out"], "1:first\n2:next\n");
    assert_eq!(expected[1]["out"], "first\nnext\n");
    assert_eq!(
        expected[2]["out"],
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  empty\n"
    );
    assert_eq!(expected[3]["out"], "first\nnext\nnext\n");
    assert_eq!(expected[4]["out"], "first\n");
    assert_eq!(expected[5]["out"], "next\n");
    assert_eq!(
        expected[6]["out"],
        "       0 empty\n       2 test file\n       2 total\n"
    );
    assert_eq!(expected[7]["out"], "first\nnext\nnext\n");
    assert_eq!(expected[8]["status"], 0);
    for row in &expected.as_array().unwrap()[9..] {
        assert_eq!(row["status"], 2);
    }
    fs::write(tmp.path().join("big"), "some words\n".repeat(200_000)).unwrap();
    let often = ["/s/p"; 40].join(";");
    let row = worker.read(json!([["sed", "-n", often, "big"]]))[0].clone();
    assert_eq!(row["error"], "output exceeds 256 KiB, narrow the read");
    fs::remove_file(tmp.path().join("big")).unwrap();
    let mut mcp = Client::new(tmp.path(), &["--mcp"]);
    let request = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":42,"method":method,"params":params});
    mcp.send(request("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}})));
    mcp.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let answer = mcp.send(request(
        "tools/call",
        json!({"name":"jutils_read","arguments":{"reads":reads}}),
    ));
    let rows: Value =
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rows, expected);
    assert_eq!(
        fs::read(tmp.path().join("test file")).unwrap(),
        b"first\nnext\n"
    );
}

#[test]
fn native_batch_uses_physical_inputs_and_preserves_labels() {
    let tmp = fixture();
    fs::write(tmp.path().join("a"), "Hello\nthere\n").unwrap();
    fs::write(tmp.path().join("b"), "Hello\n").unwrap();
    symlink("a", tmp.path().join("outside")).unwrap();
    let mut c = Client::new(tmp.path(), &[]);
    let rows = c.read(json!([
        ["grep", "-nEi", "^hello", "a", "b"],
        ["cat", "a", "b"],
        ["sed", "-n", "1,2p", "a", "b"],
        ["cat", "a", "outside"],
        ["sed", "-n", "1wbad", "a"],
        ["ls", "-la", "."]
    ]));
    assert_eq!(rows[0]["out"], "a:1:Hello\nb:1:Hello\n", "{rows}");
    assert_eq!(rows[1]["out"], "Hello\nthere\nHello\n");
    assert_eq!(rows[2]["out"], "Hello\nthere\n");
    for i in [3, 4] {
        assert_eq!(rows[i]["status"], 2);
    }
    assert_eq!(rows[5]["status"], 0);
    assert!(!tmp.path().join("bad").exists());
}

#[test]
fn dedicated_mcp_tools_keep_edits_out_of_the_server() {
    let tmp = fixture();
    let root = tmp.path();
    fs::write(
        root.join("tests.log"),
        "test bad ... FAILED\ntest result: FAILED.\n",
    )
    .unwrap();
    fs::write(root.join("module.rs"), "fn entry() {}").unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=Example",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "initial",
        ],
    ] {
        assert!(
            Command::new("/usr/bin/git")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let mut c = Client::new(root, &["--mcp", "--trusted-git"]);
    let req = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    c.send(req("initialize", json!({"protocolVersion":"2025-06-18"})));
    c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    for (name, args, expected) in [
        (
            "jutils_search_many",
            json!({"terms":["entry"]}),
            "module.rs:1:",
        ),
        ("jutils_changes", json!({}), "branch.oid"),
        ("jutils_impact", json!({}), "module.rs"),
        (
            "jutils_failures",
            json!({"path":"tests.log"}),
            "test bad ... FAILED",
        ),
    ] {
        let r = c.send(req("tools/call", json!({"name":name,"arguments":args})));
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(expected)
        );
    }
    let r = c.send(req(
        "tools/call",
        json!({"name":"jutils_replace","arguments":{}}),
    ));
    assert_eq!(r["error"]["code"], -32602);
}

#[test]
fn answers_name_the_file_that_was_asked_for() {
    let tmp = fixture();
    fs::write(tmp.path().join("nul"), "foo\0\n").unwrap();
    // A text that only looks like the message stays as it is.
    fs::write(tmp.path().join("text"), "Binary file nul matches foo\n").unwrap();
    fs::create_dir(tmp.path().join("folder")).unwrap();
    let asked = [
        &["grep", "foo", "nul"][..],
        &["grep", "-n", "foo", "nul", "text"],
        &["grep", "-H", "foo", "nul"],
        &["grep", "-h", "foo", "text", "nul"],
        &["grep", "-c", "foo", "nul", "text"],
        &["grep", "-nc", "-E", "foo", "text"],
        &["ls", "-d", "folder"],
        &["ls", "-ld", "folder"],
        &["ls", "-dF", "folder"],
        &["ls", "-dp", "folder"],
        &["ls", "-d"],
        &["ls", "-a", "folder"],
    ];
    let mut mcp = Client::new(tmp.path(), &["--mcp"]);
    let request = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    mcp.send(request("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}})));
    mcp.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let answer = mcp.send(request(
        "tools/call",
        json!({"name":"jutils_read","arguments":{"reads":asked}}),
    ));
    let rows: Value =
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    for (words, row) in asked.iter().zip(rows.as_array().unwrap()) {
        let folder = if words[0] == "ls" {
            "/bin/"
        } else {
            "/usr/bin/"
        };
        let want = Command::new(folder.to_owned() + words[0])
            .args(&words[1..])
            .current_dir(tmp.path())
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(
            (row["status"].as_i64(), row["out"].as_str()),
            (
                want.status.code().map(i64::from),
                std::str::from_utf8(&want.stdout).ok()
            ),
            "{words:?} {row}"
        );
    }
}

#[test]
fn queued_reads_keep_each_clients_id_status_and_freshness() {
    let root = fixture();
    for protocol in [false, true] {
        let flags = if protocol { &["--mcp"][..] } else { &[][..] };
        let mut c = Client::new(root.path(), flags);
        if protocol {
            c.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}));
            c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        }
        let frame = |id: i32, cmd: Value| {
            if protocol {
                json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"jutils_read","arguments":{"reads":[cmd]}}})
            } else {
                json!({"id":id,"reads":[cmd]})
            }
        };
        let list = [
            json!(["head", "test file"]),
            json!(["cat", "../outside"]),
            json!(["wc", "-l", "test file"]),
            json!(["cat", "test file"]),
        ];
        fs::write(root.path().join("test file"), "first\n").unwrap();
        c.write(
            &list
                .into_iter()
                .enumerate()
                .map(|(i, cmd)| frame(i as i32, cmd).to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        for (i, code) in [0, 2, 0, 0].into_iter().enumerate() {
            let r = c.receive();
            assert_eq!(r["id"], i);
            let rows = if protocol {
                assert_eq!(r["result"]["isError"], code == 2);
                serde_json::from_str::<Value>(r["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap()
            } else {
                r["results"].clone()
            };
            assert_eq!(rows[0]["status"], code);
        }
        fs::write(root.path().join("test file"), "after\n").unwrap();
        assert!(
            c.send(frame(5, json!(["cat", "test file"])))
                .to_string()
                .contains("after")
        );
    }
}

#[test]
fn warm_search_applies_changed_terms_membership_and_ignore_rules() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(dir.join("a.rs"), "fn launch() {}\n").unwrap();
    fs::write(dir.join("b.rs"), "fn coffee() {}\n").unwrap();
    let mut c = Client::new(dir, &[]);
    for (q, file) in [("launch", "a.rs"), ("coffee", "b.rs"), ("launch", "a.rs")] {
        let rows = c.read(json!([["understand", ".", q]]));
        assert_eq!(rows[0]["context"]["definitions"][0]["path"], file, "{rows}");
        if q == "coffee" {
            assert_eq!(rows[0]["context"]["index"]["reused"], 1);
        }
    }
    fs::write(dir.join(".gitignore"), "a.rs\n").unwrap();
    fs::write(dir.join("c.rs"), "fn launch() {}\n").unwrap();
    let rows = c.read(json!([["understand", ".", "launch"]]));
    let ctx = &rows[0]["context"];
    assert_eq!(ctx["index"]["rescanned"], 1);
    assert_eq!(ctx["index"]["reused"], 1);
    assert_eq!(ctx["definitions"][0]["path"], "c.rs");
    assert!(!ctx.to_string().contains("a.rs"));
    fs::remove_file(dir.join("c.rs")).unwrap();
    symlink("a.rs", dir.join("c.rs")).unwrap();
    assert_eq!(
        c.read(json!([["understand", ".", "launch"]]))[0]["context"]["definitions"],
        json!([])
    );
}
