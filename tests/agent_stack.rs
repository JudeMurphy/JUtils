//! End-to-end isolation and freshness check using trusted, local builds.
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use wait_timeout::ChildExt;

fn frames(path: &Path) -> Vec<Value> {
    BufReader::new(File::open(path).unwrap())
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect()
}

#[test]
#[ignore = "requires trusted JTERM_JOBS, JBASH, JCORE and JUTILS absolute paths"]
fn isolated_agent_workflows() {
    let tool = |key: &str| {
        let path = PathBuf::from(env::var_os(key).unwrap_or_else(|| panic!("set {key}")));
        assert!(path.is_absolute() && path.is_file(), "{key}");
        path
    };
    let tmp = tempfile::tempdir_in("target").unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let bash = tool("JBASH");
    let core = tool("JCORE");
    let mut input = File::create(root.join("input")).unwrap();
    fs::write(root.join("outside"), "must stay outside").unwrap();
    for id in 1..=100 {
        let project = format!("project {id}");
        let dir = root.join(&project);
        fs::create_dir(&dir).unwrap();
        symlink("../outside", dir.join("link")).unwrap();
        fs::write(
            dir.join("lib.rs"),
            format!("fn entry() {{ old_{id}(); }}\n"),
        )
        .unwrap();
        let mut script = File::create(dir.join("steps")).unwrap();
        let reads = json!([["understand", ".", "entry"], ["cat", "link"]]);
        writeln!(script, "{}", json!({"id":1,"reads":reads})).unwrap();
        let edit = format!(
            "\"$JUTILS\" head -n 1 lib.rs && printf 'fn entry() {{ new_{id}(); }}\\n' > next && /bin/mv next lib.rs"
        );
        writeln!(script, "{}", json!({"id":2,"script":edit})).unwrap();
        writeln!(script, "{}", json!({"id":3,"reads":reads})).unwrap();
        writeln!(script, "{}", json!({"id":4,"script":"exit 0"})).unwrap();

        let launch = "cd \"$1\" && exec \"$JBASH\" --session --jcore \"$JCORE\" < steps";
        writeln!(
            input,
            "{}",
            json!({"op":"run","id":id,"argv":[bash,"-c",launch,"agent",project]})
        )
        .unwrap();
        writeln!(input, "{}",json!({"op":"read","id":100+id,"after":[id],"reads":[["cat",format!("{project}/lib.rs")]]})).unwrap();
    }
    drop(input);
    let mut child = Command::new(tool("JTERM_JOBS"))
        .current_dir(&root)
        .env_clear()
        .env("HOME", &root)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("JBASH", bash)
        .env("JCORE", &core)
        .env("JUTILS", tool("JUTILS"))
        .args(["--jobs", "100", "--preview", "0", "--logs"])
        .arg(&root)
        .arg("--jcore")
        .arg(core)
        .stdin(File::open(root.join("input")).unwrap())
        .stdout(File::create(root.join("events")).unwrap())
        .spawn()
        .unwrap();
    if let Some(status) = child.wait_timeout(Duration::from_secs(45)).unwrap() {
        assert!(status.success(), "{status}");
    } else {
        let _ = child.kill();
        child.wait().unwrap();
        panic!("workflow deadline exceeded");
    }
    let events = frames(&root.join("events"));
    assert_eq!(events[0]["event"], "ready");
    let log = Path::new(events[0]["logs"].as_str().unwrap());
    let mut done = [false; 201];
    for e in events.iter().skip(1) {
        let id = e["id"].as_u64().unwrap() as usize;
        assert!((1..=200).contains(&id));
        match e["event"].as_str().unwrap() {
            "queued" | "started" => continue,
            "done" => assert!(
                !done[id] && e["ok"] == true,
                "{e} stderr: {}",
                fs::read_to_string(log.join(format!("{id}.stderr"))).unwrap_or_default()
            ),
            _ => panic!("{e}"),
        }
        done[id] = true;
        if id > 100 {
            let i = id - 100;
            assert!(done[i]);
            assert_eq!(
                e["reply"]["results"][0]["out"],
                format!("fn entry() {{ new_{i}(); }}\n")
            );
            continue;
        }
        assert_eq!(e["stderr_bytes"], 0);
        let rows = frames(&log.join(format!("{id}.stdout")));
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1]["status"], 0);
        assert_eq!(rows[1]["stdout"], format!("fn entry() {{ old_{id}(); }}\n"));
        for (i, prefix) in [(0, "old"), (2, "new")] {
            let result = &rows[i]["results"];
            assert_eq!(
                result[0]["context"]["dependencies"][0]["name"],
                format!("{prefix}_{id}")
            );
            assert_eq!(result[1]["status"], 2);
            assert!(result[1].get("out").is_none());
        }
        assert_eq!(rows[3]["exit"], true);
    }
    assert!(done[1..].iter().all(|v| *v));
}
