//! Syntax queries and their explicit, separately authorized Git variant.
use crate::{Buffer, OUTPUT, Session, index, session_git::Git};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

const HELP: &str = "usage: jutils understand [--root DIR] [--full] [--git /path/to/git] QUERY
       jutils impact --git /path/to/git [--root DIR] [--full] [QUERY]
       jutils search-many [--root DIR] [--] TEXT ...";

fn bounded(answer: Value) -> io::Result<Value> {
    if serde_json::to_vec(&answer)?.len() > OUTPUT {
        return Err(io::Error::other(
            "context exceeds 256 KiB, narrow the project or query",
        ));
    }
    Ok(answer)
}

fn row(answer: Value) -> Value {
    let mut result = json!({"status":0});
    result["context"] = answer;
    result
}

impl Session {
    pub(crate) fn context_group(
        &self,
        root: &str,
        group: &[usize],
        commands: &[&[&str]],
        rows: &mut [Value],
    ) {
        let result = self.index.with_sources(root, |sources| {
            for &i in group {
                let cmd = commands[i];
                rows[i] = sources
                    .query(cmd[2], &[], cmd.len() == 4)
                    .and_then(bounded)
                    .map(row)
                    .unwrap_or_else(crate::failure);
            }
            Ok(())
        });
        if let Err(e) = result {
            for &i in group {
                rows[i] = crate::failure(&e);
            }
        }
    }

    pub(crate) fn understand(
        &self,
        root: &str,
        query: &str,
        full: bool,
        impact: bool,
    ) -> io::Result<Value> {
        index::validate_root(root)?;
        if query.len() > 4096 {
            return Err(io::Error::other("query exceeds 4096 bytes"));
        }
        if query.trim().is_empty() && !impact {
            return Err(io::Error::other("expected a non-empty context query"));
        }
        let change = if impact {
            let git = self.git.as_ref().ok_or_else(|| {
                io::Error::other(
                    "impact requires --git /absolute/path/to/git in a trusted checkout",
                )
            })?;
            Some(git.impact(root)?)
        } else {
            None
        };
        let ranges = change.as_ref().map_or(&[][..], |c| c.ranges.as_slice());
        let mut answer = if impact && ranges.is_empty() && query.trim().is_empty() {
            json!({"tests":[],"impacted":[],"definitions":[],"advisory":true,"truncated":false})
        } else {
            self.index
                .with_sources(root, |sources| sources.query(query, ranges, full))?
        };
        if let Some(change) = change {
            answer["changes"] = change.summary;
            if !change.warnings.is_empty() {
                answer["git_stderr"] = Value::String(change.warnings);
            }
        }
        bounded(answer)
    }

    pub(crate) fn context_row(&self, args: &[&str], impact: bool) -> io::Result<Value> {
        let (dir, query, full) = match args {
            [root] if impact => (*root, "", false),
            [root, query] => (*root, *query, false),
            [root, query, "full"] => (*root, *query, true),
            _ => return Err(io::Error::other("expected DIR QUERY [full]")),
        };
        self.understand(dir, query, full, impact).map(row)
    }
}

fn run(tool: &str, args: &[OsString], out: &mut impl Write) -> io::Result<u8> {
    let usage = || io::Error::other(HELP);
    let words = args
        .iter()
        .map(|s| s.to_str().ok_or_else(usage))
        .collect::<io::Result<Vec<_>>>()?;
    let mut args = words.as_slice();
    let mut root = ".";
    let mut git = None;
    let mut full = false;
    let many = tool == "search-many";
    while let Some((arg, rest)) = args.split_first() {
        match *arg {
            "--root" => {
                let (value, more) = rest.split_first().ok_or_else(usage)?;
                root = value;
                args = more;
            }
            "--full" if !many => {
                full = true;
                args = rest;
            }
            "--git" if !many && git.is_none() => {
                let (value, more) = rest.split_first().ok_or_else(usage)?;
                let path = PathBuf::from(value);
                if !path.is_absolute() || !path.is_file() {
                    return Err(usage());
                }
                git = Some(Git::new(path));
                args = more;
            }
            "--" => {
                args = rest;
                break;
            }
            "--help" => {
                writeln!(out, "{HELP}")?;
                return Ok(0);
            }
            v if v.starts_with('-') => return Err(usage()),
            _ => break,
        }
    }
    let impact = tool == "impact" || git.is_some();
    let session = Session::new(Some(1), git);
    if many {
        let mut command = vec!["many", root];
        command.extend_from_slice(args);
        let mut result = Buffer::default();
        let status = session.index.run(&command, &mut result)?;
        out.write_all(&result.0)?;
        return Ok(status);
    }
    let text = match args {
        [query] => *query,
        [] if tool == "impact" => "",
        _ => return Err(usage()),
    };
    let result = session.understand(root, text, full, impact)?;
    serde_json::to_writer(&mut *out, &result)?;
    writeln!(out)?;
    Ok(0)
}

pub fn command(tool: &str, args: &[OsString]) -> ExitCode {
    let mut out = io::stdout().lock();
    match run(tool, args, &mut out).and_then(|s| out.flush().map(|_| s)) {
        Ok(status) => ExitCode::from(status),
        Err(e) => {
            eprintln!("jutils {tool}: {e}");
            ExitCode::from(2)
        }
    }
}
