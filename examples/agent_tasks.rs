//! Opt-in end-to-end task comparison. See docs/tasks.md for scoring and limits.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

const FILES: &[(&str, &str)] = &[
    (
        "src/lib.rs",
        r#"mod access;
mod pricing;
mod queue;
mod storage;

pub fn authorize(now: u64, expires: u64) -> bool {
    access::active(now, expires)
}
pub fn retry(base: u64, attempt: u64) -> u64 {
    queue::delay(base, attempt)
}
pub fn accept_upload(bytes: usize, quota: usize) -> bool {
    !storage::too_large(bytes, quota)
}
pub fn invoice(subtotal: u32, credit: u32) -> u32 {
    pricing::balance(subtotal, credit)
}

#[test]
fn overpaid_is_free() {
    assert_eq!(invoice(4, 10), 0);
}
"#,
    ),
    (
        "src/access.rs",
        "pub fn active(time: u64, expiry: u64) -> bool {\n    time <= expiry\n}\n",
    ),
    (
        "src/queue.rs",
        "const MAX_BACKOFF: u64 = 30_000;\npub fn delay(ms: u64, count: u64) -> u64 {\n    ms.saturating_mul(count)\n}\n",
    ),
    (
        "src/storage.rs",
        "pub fn too_large(size: usize, limit: usize) -> bool {\n    size >= limit\n}\n",
    ),
    (
        "src/pricing.rs",
        "pub fn balance(total: u32, paid: u32) -> u32 {\n    total - paid\n}\n",
    ),
    (
        "change.diff",
        "--- a/src/storage.rs\n+++ b/src/storage.rs\n@@ -1,3 +1,3 @@\n pub fn too_large(size: usize, limit: usize) -> bool {\n-    size > limit\n+    size >= limit\n }\n",
    ),
];

struct Task {
    name: &'static str,
    request: &'static str,
    path: &'static str,
    function: &'static str,
    expression: &'static str,
}

const TASKS: &[Task] = &[
    Task {
        name: "find_bug",
        request: "Find why authorize accepts expired credentials exactly at expiry. Fix the comparison operator.",
        path: "src/access.rs",
        function: "active",
        expression: "time < expiry",
    },
    Task {
        name: "implement_feature",
        request: "Cap the retry delay at the existing backoff constant by appending .min(...) to the computed delay.",
        path: "src/queue.rs",
        function: "delay",
        expression: "ms.saturating_mul(count).min(MAX_BACKOFF)",
    },
    Task {
        name: "review_diff",
        request: "Review change.diff. Uploads exactly at quota should be allowed. Identify the regression and fix only the comparison operator.",
        path: "src/storage.rs",
        function: "too_large",
        expression: "size > limit",
    },
    Task {
        name: "fix_test",
        request: "The test overpaid_is_free fails with an integer underflow. Fix the production arithmetic using saturating subtraction.",
        path: "src/pricing.rs",
        function: "balance",
        expression: "total.saturating_sub(paid)",
    },
];

impl Task {
    fn correct(&self, answer: &str) -> bool {
        serde_json::from_str::<Value>(answer).is_ok_and(|v| {
            v == json!({"file":self.path,"function":self.function,"expression":self.expression})
        })
    }
}

#[derive(Default)]
struct Trial {
    usage: Value,
    answer: String,
    calls: usize,
    understand: usize,
}

impl Trial {
    fn event(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("turn.completed") => self.usage = event["usage"].clone(),
            Some("item.completed") => {
                let item = &event["item"];
                match item["type"].as_str() {
                    Some("agent_message") => {
                        self.answer = item["text"].as_str().unwrap_or("").into()
                    }
                    Some("command_execution") => self.calls += 1,
                    Some("mcp_tool_call") => {
                        self.calls += 1;
                        if item["server"] == "jutils"
                            && item["tool"] == "jutils_understand"
                            && item["status"] == "completed"
                            && item["error"].is_null()
                            && item["result"]["isError"] != true
                        {
                            self.understand += 1;
                        }
                    }
                    _ => (),
                }
            }
            _ => (),
        }
    }

    fn row(&self, task: &Task, mode: &str, ms: u128) -> io::Result<String> {
        let tokens = |key: &str| {
            self.usage[key]
                .as_u64()
                .ok_or_else(|| io::Error::other(format!("missing token counter {key}")))
        };
        Ok(format!(
            "{},{mode},{ms},{},{},{},{},{},{}",
            task.name,
            tokens("input_tokens")?,
            tokens("cached_input_tokens")?,
            tokens("output_tokens")?,
            self.calls,
            self.understand,
            task.correct(&self.answer)
        ))
    }
}

fn run(agent: &Path, task: &Task, assisted: bool) -> io::Result<String> {
    let dir = tempfile::Builder::new()
        .prefix("agent-task-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("target")?;
    let root = dir.path().canonicalize()?;
    fs::create_dir(root.join("src"))?;
    for (name, data) in FILES {
        fs::write(root.join(name), data)?;
    }
    let (mode, method) = if assisted {
        (
            "assisted",
            "Use the jutils_understand MCP tool to inspect code. You may supplement with shell reads.",
        )
    } else {
        ("baseline", "Use shell reads to inspect code.")
    };
    let prompt = format!(
        "Read only the synthetic Rust fixture in ./src and ./change.diff. {method} \
         No other tools, parent directories, external data, edits, builds or execution of source. \
         {} Return ONLY a JSON object with three strings: file (src/... path), function \
         (bare name of the helper to edit), expression (entire corrected Rust tail expression \
         in that helper, rustfmt spacing, no braces or semicolon).",
        task.request
    );
    eprintln!("{} {mode}", task.name);
    let start = Instant::now();
    let mut child = Command::new("codex")
        .current_dir(&root)
        .args([
            "exec",
            "--sandbox",
            "read-only",
            "--ephemeral",
            "--json",
            "--effort",
            "low",
            "--color",
            "never",
            "--web-search",
            "disabled",
            "--no-read-memories",
            "--no-subagents",
        ])
        .arg("-c")
        .arg(format!("mcp_servers.jutils.command={}", json!(agent)))
        .arg("-c")
        .arg(format!("mcp_servers.jutils.cwd={}", json!(root)))
        .args(["-c", r#"mcp_servers.jutils.args=["--mcp","--root","."]"#])
        .arg("-c")
        .arg(format!("mcp_servers.jutils.enabled={assisted}"))
        .arg(prompt)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let read = thread::spawn(move || -> io::Result<Trial> {
        let mut trial = Trial::default();
        for line in BufReader::new(stdout).lines() {
            trial.event(&serde_json::from_str(&line?)?);
        }
        Ok(trial)
    });
    let Some(status) = child.wait_timeout(Duration::from_secs(120))? else {
        let _ = child.kill();
        child.wait()?;
        return Err(io::Error::other("Codex timed out"));
    };
    let ms = start.elapsed().as_millis();
    if !status.success() {
        return Err(io::Error::other(format!(
            "Codex exited with {status}. Check login and project trust."
        )));
    }
    let trial = read
        .join()
        .map_err(|_| io::Error::other("event reader failed"))??;
    trial.row(task, mode, ms)
}

fn main() -> io::Result<()> {
    if env::args().skip(1).ne(["--live"]) {
        return Err(io::Error::other(
            "usage: cargo run --example agent_tasks -- --live (8 live Codex sessions, see docs/tasks.md)",
        ));
    }
    let agent = Path::new("dist/jutils-agent").canonicalize()?;
    let mut rows = Vec::new();
    for (index, task) in TASKS.iter().enumerate() {
        for assisted in [index % 2 == 0, index % 2 != 0] {
            rows.push(run(&agent, task, assisted)?);
        }
    }
    println!(
        "task,mode,wall_ms,input_tokens,cached_input_tokens,output_tokens,tool_calls,understand_successes,correct"
    );
    println!("{}", rows.join("\n"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_structured_edits_only() {
        for task in TASKS {
            assert!(FILES.iter().any(|(name, contents)| *name == task.path
                && contents.contains(&format!("fn {}(", task.function))));
            let mut answer =
                json!({"function":task.function,"file":task.path,"expression":task.expression});
            assert!(task.correct(&answer.to_string()));
            answer["expression"] = json!("unexpected()");
            assert!(!task.correct(&answer.to_string()));
            assert!(!task.correct("not JSON"));
        }
    }

    #[test]
    fn records_finished_calls_and_token_counts_only() {
        let mut trial = Trial::default();
        let mut call = json!({"type":"item.completed","item":{
            "type":"mcp_tool_call","server":"jutils","tool":"jutils_understand",
            "status":"completed","result":{"isError":false}}});
        trial.event(&call);
        call["item"]["result"]["isError"] = json!(true);
        trial.event(&call);
        trial.event(&json!({"type":"item.started","item":{"type":"command_execution"}}));
        trial.event(&json!({"type":"item.completed","item":{"type":"command_execution"}}));
        trial.event(
            &json!({"type":"item.completed","item":{"type":"agent_message","text":"private"}}),
        );
        assert!(trial.row(&TASKS[0], "assisted", 10).is_err());
        trial.event(&json!({"type":"turn.completed","usage":{
            "input_tokens":100,"cached_input_tokens":40,"output_tokens":15}}));
        assert_eq!(
            trial.row(&TASKS[0], "assisted", 10).unwrap(),
            "find_bug,assisted,10,100,40,15,3,1,false"
        );
    }
}
