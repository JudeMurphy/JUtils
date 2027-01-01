//! Syntax queries and their explicit, separately authorized Git variant.
use crate::{OUTPUT, Session, index, session_git::Git};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

const HELP: &str = "usage: jutils understand [--root DIR] [--full] [--git /path/to/git] QUERY
       jutils impact [--git /path/to/git] [--root DIR] [--full] [QUERY]
       jutils search-many [--root DIR] [--] TEXT ...
Project reads respect .gitignore. Inspect literal_lines, index.literal_only and index.skipped. Folders such as vendor or build are named as skipped: read one with --root. search-many names generated files and files over 2 MiB on line 0 and counts every skipped file on a last line 0.";

pub(crate) fn bounded(mut answer: Value) -> io::Result<Value> {
    if serde_json::to_vec(&answer)?.len() > OUTPUT {
        answer["truncated"] = true.into();
        answer["notice"] =
            "Literal sites exceed the worker reply budget. Use CLI understand or narrow --root."
                .into();
        answer["literal_lines"] = json!({});
        answer["changed_symbol_lines"] = json!({});
        answer["index"]["literal_only"] = json!([]);
        if serde_json::to_vec(&answer)?.len() > OUTPUT {
            return Err(io::Error::other(
                "context exceeds 256 KiB, narrow the query",
            ));
        }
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
        let result = self.index.with_sources(
            root,
            &group
                .iter()
                .map(|&i| commands[i][2].trim())
                .collect::<Vec<_>>(),
            &[],
            |sources| {
                for &i in group {
                    let cmd = commands[i];
                    rows[i] = sources
                        .query(cmd[2], &[], cmd.len() == 4)
                        .and_then(bounded)
                        .map(row)
                        .unwrap_or_else(crate::failure);
                }
                Ok(())
            },
        );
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
                .with_sources(root, &[query.trim()], ranges, |sources| {
                    sources.query(query, ranges, full)
                })?
        };
        // On a large tree a change-only first pass parses the modified sources.
        // Search their declaration names across the rest of the repository too.
        if !ranges.is_empty() && answer["index"]["scanned"].as_u64().unwrap_or(0) > 128 {
            let names = answer["definitions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d["name"].as_str())
                .collect::<std::collections::BTreeSet<_>>();
            if !names.is_empty() {
                let names: Vec<_> = names.into_iter().collect();
                let sites = self.index.with_sources(root, &names, &[], |sources| {
                    Ok(serde_json::to_value(&sources.lexical)?)
                })?;
                answer["changed_symbol_lines"] = sites;
            }
        }
        if let Some(change) = change {
            answer["changes"] = change.summary;
            if !change.warnings.is_empty() {
                answer["git_stderr"] = Value::String(change.warnings);
            }
        }
        Ok(answer)
    }

    pub(crate) fn context_row(&self, args: &[&str], impact: bool) -> io::Result<Value> {
        let (dir, query, full) = match args {
            [root] if impact => (*root, "", false),
            [root, query] => (*root, *query, false),
            [root, query, "full"] => (*root, *query, true),
            _ => return Err(io::Error::other("expected DIR QUERY [full]")),
        };
        self.understand(dir, query, full, impact)
            .and_then(bounded)
            .map(row)
    }
}

fn run(tool: &str, args: &[OsString], out: &mut impl Write) -> io::Result<u8> {
    let usage = || io::Error::other(HELP);
    let words = args
        .iter()
        .map(|s| s.to_str().ok_or_else(usage))
        .collect::<io::Result<Vec<_>>>()?;
    let mut args = words.as_slice();
    let mut root = None;
    let mut git = None;
    let mut full = false;
    let many = tool == "search-many";
    while let Some((arg, rest)) = args.split_first() {
        match *arg {
            // A second root would replace the first one in silence.
            "--root" if root.is_none() => {
                let (value, more) = rest.split_first().ok_or_else(usage)?;
                root = Some(value);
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
    let root = root.map_or(".", |root: &&str| root);
    let impact = tool == "impact" || git.is_some();
    if impact && git.is_none() {
        git = Some(Git::new("/usr/bin/git".into()))
    }
    let session = Session::new(None, git);
    // A look at a change asks twice.
    crate::stamp::ONCE.store(!impact, std::sync::atomic::Ordering::Relaxed);
    if many {
        let status = session.index.project_many(root, args, out)?;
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
