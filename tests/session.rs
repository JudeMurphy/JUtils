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
        let mut child = agent()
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
        ["wc", "-l", "test file"]
    ]));
    assert_eq!(rows[0], json!({"out":"","status":1}));
    assert_eq!(rows[1], json!({"out_hex":"00ff02","status":0}));
    assert_eq!(rows[2]["status"], 2);
    assert!(rows[2].get("out").is_none());
    assert_eq!(rows[3]["out"], "2:next\n");
    assert_eq!(rows[4]["out"], "       2 test file\n");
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
        ["index", "lines", ".", "xt"]
    ])));
    let result = &answer["result"];
    assert_eq!(result["isError"], false);
    let rows: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rows[0]["out"], "first\n");
    assert_eq!(rows[1]["out"], "test file:2:next\n");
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
    let change = c.read(changes.clone())[0].clone();
    assert_eq!(change["added"], " M test file\u{0}?? new\nname\0");
    assert_eq!(c.read(changes.clone())[0]["added"], "");
    let rows = c.read(json!([
        ["git", "status"],
        ["git", "objects", "HEAD:test file", ":test file"],
        ["git", "sizes", "HEAD:test file"],
        ["git", "diff"],
        ["git", "checkout", "."],
        ["git", "objects", "HEAD\nbad"]
    ]));
    assert_eq!(rows[0]["out"], change["added"]);
    let hash = String::from_utf8(git(&["rev-parse", "HEAD:test file"])).unwrap();
    let header = format!("{} blob 11\n", hash.trim());
    assert_eq!(rows[1]["out"], format!("{header}first\nnext\n\n").repeat(2));
    assert_eq!(rows[2]["out"], header);
    assert_eq!(rows[3]["out"].as_str().unwrap().as_bytes(), git(&["diff"]));
    assert_eq!(rows[4]["status"], 2);
    assert_eq!(rows[5]["status"], 2);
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
