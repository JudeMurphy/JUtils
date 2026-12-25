//! Trusted raw sessions only. Git remains responsible for refs, index, filters and permissions.
use crate::{Buffer, bytes, failure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Mutex,
    thread,
};

pub struct Git {
    path: PathBuf,
    status: Mutex<Option<Vec<u8>>>,
}

fn read(mut stream: impl Read) -> io::Result<Vec<u8>> {
    let mut buf = Buffer::default();
    io::copy(&mut stream, &mut buf)?;
    Ok(buf.0)
}

impl Git {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            status: Mutex::default(),
        }
    }

    pub fn read(&self, args: &[&str]) -> io::Result<Value> {
        let mut cmd = Command::new(&self.path);
        cmd.args(["--no-pager", "--no-optional-locks"])
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut input = Vec::new();
        match args {
            ["status" | "changes"] => {
                cmd.args([
                    "status",
                    "--porcelain=v1",
                    "--no-renames",
                    "--untracked-files=all",
                    "-z",
                ]);
            }
            ["diff"] | ["diff", "--cached"] => {
                cmd.args(["diff", "--no-ext-diff", "--no-textconv", "--no-color"])
                    .args(&args[1..])
                    .arg("--");
            }
            [mode @ ("objects" | "sizes"), names @ ..] if !names.is_empty() => {
                for name in names {
                    if name.is_empty() || name.contains(['\r', '\n']) || name.starts_with('-') {
                        return Ok(failure("invalid Git object expression"));
                    }
                    writeln!(&mut input, "{name}")?;
                }
                cmd.arg("cat-file")
                    .arg(if *mode == "objects" {
                        "--batch"
                    } else {
                        "--batch-check"
                    })
                    .stdin(Stdio::piped());
            }
            _ => {
                return Ok(failure(
                    "expected git status, changes, diff [--cached], objects or sizes",
                ));
            }
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let captured = thread::scope(|scope| -> io::Result<_> {
            // Drain both pipes while feeding object names so full pipe buffers cannot deadlock.
            let diagnostics = thread::Builder::new()
                .spawn_scoped(scope, move || read(stderr))
                .inspect_err(|_| {
                    let _ = child.kill();
                })?;
            let sender = stdin
                .map(|mut pipe| {
                    thread::Builder::new().spawn_scoped(scope, move || pipe.write_all(&input))
                })
                .transpose()
                .inspect_err(|_| {
                    let _ = child.kill();
                })?;
            let out = read(stdout);
            if out.is_err() {
                let _ = child.kill();
            }
            Ok((
                out,
                diagnostics.join().unwrap(),
                sender.map(|w| w.join().unwrap()),
            ))
        });
        let exit = child.wait()?;
        let (out, err, sent) = captured?;
        let (out, err) = (out?, err?);
        let mut result = json!({"status":exit.code().unwrap_or(2)});
        if !err.is_empty() {
            bytes(&mut result, "stderr", &err);
        }
        if !exit.success() {
            bytes(&mut result, "out", &out);
            if exit.code().is_none() {
                result["error"] = Value::from(exit.to_string());
            }
            return Ok(result);
        }
        if let Some(sent) = sent {
            sent?;
        }
        if args == ["changes"] {
            let mut last = self.status.lock().unwrap();
            result["initial"] = Value::Bool(last.is_none());
            let old = entries(last.as_deref().unwrap_or_default());
            let new = entries(&out);
            for (label, a, b) in [("added", &new, &old), ("removed", &old, &new)] {
                let buf: Vec<_> = a
                    .difference(b)
                    .flat_map(|entry| entry.iter().copied())
                    .collect();
                bytes(&mut result, label, &buf);
            }
            *last = Some(out);
        } else {
            bytes(&mut result, "out", &out);
        }
        Ok(result)
    }
}

fn entries(data: &[u8]) -> BTreeSet<&[u8]> {
    data.split_inclusive(|&c| c == 0).collect()
}
