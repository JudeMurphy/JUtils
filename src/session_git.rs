//! Trusted raw sessions only. Git remains responsible for refs, index, filters and permissions.
use crate::{Buffer, bytes, failure, files::privacy::component, git_config};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Mutex,
    thread,
};

fn private_patterns() -> impl Iterator<Item = String> {
    use crate::files::privacy::{EXACT, PREFIX, SUFFIX};
    EXACT
        .iter()
        .map(|s| s.to_string())
        .chain(PREFIX.iter().map(|s| format!("{s}*")))
        .chain(SUFFIX.iter().map(|s| format!("*{s}")))
}

/// Everywhere in the repository, also above the folder that Git starts in.
pub(crate) fn exclusions() -> impl Iterator<Item = String> {
    private_patterns().flat_map(|name| {
        let path = format!(":(top,exclude,icase,glob)**/{name}");
        [format!("{path}/**"), path]
    })
}

// Git must prune the directory itself before reading its ignore file. Keep public rules case sensitive.
pub(crate) fn exclude_private(cmd: &mut Command) {
    for name in private_patterns() {
        let mut arg = String::from("--exclude=");
        for ch in name.chars() {
            if ch.is_ascii_lowercase() {
                arg.extend(['[', ch, ch.to_ascii_uppercase(), ']']);
            } else {
                arg.push(ch);
            }
        }
        cmd.arg(arg);
    }
}
/// Looking for changes inside a submodule would run its programs.
pub(crate) const IGNORE_DIRTY: &str = "--ignore-submodules=dirty";
pub struct Git {
    path: PathBuf,
    status: Mutex<Option<Vec<u8>>>,
}

fn programs_run() -> io::Error {
    io::Error::other("cannot keep Git from starting programs")
}

fn read(mut stream: impl Read) -> io::Result<Vec<u8>> {
    let mut buf = Buffer::default();
    io::copy(&mut stream, &mut buf)?;
    Ok(buf.0)
}

impl Git {
    pub fn new(mut path: PathBuf) -> Self {
        if path == std::path::Path::new("/usr/bin/git") {
            path = git_config::apple_git().into();
        }
        Self {
            path,
            status: Mutex::default(),
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.path);
        cmd.args(["--no-pager", "--no-optional-locks"])
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            // These would change the meaning of the rules that leave private files out.
            .env_remove("GIT_LITERAL_PATHSPECS")
            .env_remove("GIT_GLOB_PATHSPECS")
            .env_remove("GIT_NOGLOB_PATHSPECS")
            .env_remove("GIT_ICASE_PATHSPECS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// The filters and hooks that the checkout in `dir` names.
    pub(crate) fn programs(&self, dir: &str) -> io::Result<Vec<String>> {
        git_config::program_keys(&self.path, &[dir]).ok_or_else(programs_run)
    }

    /// A command that starts no monitor and none of these programs.
    pub(crate) fn quiet(&self, programs: &[String]) -> io::Result<Command> {
        // A caller's `git -c` would win over these settings.
        if std::env::var_os("GIT_CONFIG_PARAMETERS").is_some() {
            return Err(programs_run());
        }
        let mut cmd = self.command();
        git_config::override_config(&mut cmd, programs).ok_or_else(programs_run)?;
        Ok(cmd)
    }

    pub(crate) fn capture(
        mut cmd: Command,
        input: Vec<u8>,
    ) -> io::Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)> {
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
        if let Some(sent) = sent
            && exit.success()
        {
            sent?
        }
        Ok((exit, out, err))
    }

    fn inspect(&self, args: &[&str], warnings: &mut String) -> io::Result<Vec<u8>> {
        let mut cmd = self.quiet(&self.programs(".")?)?;
        let (root, opts) = args.split_last().unwrap();
        cmd.args(opts);
        if opts[0] == "ls-files" {
            exclude_private(&mut cmd);
        }
        cmd.arg("--")
            .arg(format!(":(literal){root}"))
            .args(exclusions());
        let (exit, out, err) = Self::capture(cmd, Vec::new())?;
        warnings.push_str(std::str::from_utf8(&err).map_err(io::Error::other)?);
        if !exit.success() {
            return Err(io::Error::other(format!("git {exit}: {warnings}")));
        }
        Ok(out)
    }

    pub fn impact(&self, root: &str) -> io::Result<Impact> {
        // Git would run the filters and hooks that the other repository names.
        let (base, _) = crate::index::project::split(root);
        if base != "." {
            return Err(io::Error::other(format!(
                "{root} is in another repository, run impact inside {base}"
            )));
        }
        let mut warnings = String::new();
        let patch = self.inspect(
            &[
                "diff",
                "--relative",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-renames",
                IGNORE_DIRTY,
                "--submodule=short",
                "--unified=0",
                "--inter-hunk-context=0",
                "--patch",
                "--raw",
                "-z",
                "HEAD",
                root,
            ],
            &mut warnings,
        )?;
        // "diff HEAD" alone reports merge conflicts as ordinary modifications.
        // Ask for tagged records so even untracked names containing tabs are unambiguous.
        let other = self.inspect(
            &[
                "ls-files",
                "-t",
                "--others",
                "--unmerged",
                "--exclude-standard",
                "-z",
                root,
            ],
            &mut warnings,
        )?;
        Impact::parse(&patch, &other, warnings)
    }

    fn diff(&self, options: &[&str]) -> io::Result<Command> {
        let mut cmd = self.quiet(&self.programs(".")?)?;
        cmd.args(["diff", "--no-ext-diff", "--no-textconv", "--no-color"])
            .arg(IGNORE_DIRTY)
            .args(options)
            .arg("--")
            .args(exclusions());
        Ok(cmd)
    }

    /// Whether a changed file opens a private one. Git goes by letters, so its list of private
    /// names lets `credential\u{17f}.json` pass. It quotes such a name, or prints it as it is.
    fn opens_private(&self, options: &[&str], out: &[u8]) -> io::Result<bool> {
        let quoted = |line: &[u8]| line.starts_with(b"diff --") && line.contains(&b'"');
        if out.is_ascii() && !out.split(|&b| b == b'\n').any(quoted) {
            return Ok(false);
        }
        // A renamed file shows lines of its old name.
        let cmd = self.diff(&[options, &["--no-renames", "--name-only", "-z"]].concat())?;
        let (exit, names, _) = Self::capture(cmd, Vec::new())?;
        let mut parts = names.split(|&b| b == 0 || b == b'/');
        Ok(!exit.success() || parts.any(component))
    }

    pub fn read(&self, args: &[&str]) -> io::Result<Value> {
        let mut cmd;
        let mut input = Vec::new();
        match args {
            ["status" | "changes"] => {
                cmd = self.quiet(&self.programs(".")?)?;
                cmd.args([
                    "status",
                    "--porcelain=v1",
                    "--no-renames",
                    "--untracked-files=all",
                    IGNORE_DIRTY,
                    "-z",
                    "--",
                ])
                .args(exclusions());
            }
            ["diff"] | ["diff", "--cached"] => {
                cmd = self.diff(&args[1..])?;
            }
            [mode @ ("objects" | "sizes"), names @ ..] if !names.is_empty() => {
                for name in names {
                    if name.is_empty() || name.contains(['\r', '\n']) || name.starts_with('-') {
                        return Ok(failure("invalid Git object expression"));
                    }
                    let path = name.split_once(':').map_or("", |(_, path)| path);
                    if path.split([':', '/']).any(|s| component(s.as_bytes())) {
                        return Ok(failure("private path"));
                    }
                    writeln!(&mut input, "{name}")?;
                }
                // A name in the index reads it, and with it the monitor. Filters stay out.
                cmd = self.quiet(&[])?;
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
        let (exit, out, err) = Self::capture(cmd, input)?;
        if args[0] == "diff" && self.opens_private(&args[1..], &out)? {
            return Ok(failure("a changed file has a private name"));
        }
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

pub struct Impact {
    pub ranges: Vec<(String, usize, usize)>,
    pub summary: Value,
    pub warnings: String,
}

impl Impact {
    // Raw NUL names keep tabs, line breaks, quoting and non-ASCII paths unambiguous.
    fn parse(mut patch: &[u8], other: &[u8], warnings: String) -> io::Result<Self> {
        let bad = || {
            io::Error::other(
                "unrecognized Git patch or unresolved merge, inspect git diff separately",
            )
        };
        let path = |data: &[u8]| {
            std::str::from_utf8(data)
                .map(str::to_owned)
                .map_err(io::Error::other)
        };
        let mut tracked = Vec::new();
        while patch.starts_with(b":") {
            let (header, rest) = patch.split_at(memchr::memchr(0, patch).ok_or_else(bad)?);
            let status = *header.last().ok_or_else(bad)?;
            if !matches!(status, b'A' | b'M' | b'D' | b'T') {
                return Err(bad());
            }
            let name = &rest[1..];
            let end = memchr::memchr(0, name).ok_or_else(bad)?;
            tracked.push((path(&name[..end])?, status));
            patch = &name[end + 1..];
        }
        let mut summary = Vec::new();
        let mut ranges = Vec::new();
        if !tracked.is_empty() {
            patch = patch.strip_prefix(b"\0").ok_or_else(bad)?;
        }
        let mut sections = Vec::<Vec<(usize, usize)>>::new();
        for line in patch.split(|&b| b == b'\n') {
            if line.starts_with(b"diff --git ") {
                sections.push(Vec::new());
            } else if line.starts_with(b"@@ ") {
                let plus = line
                    .split(|&b| b == b' ')
                    .nth(2)
                    .and_then(|v| v.strip_prefix(b"+"))
                    .ok_or_else(bad)?;
                let plus = std::str::from_utf8(plus).map_err(|_| bad())?;
                let (start, count) = plus.split_once(',').unwrap_or((plus, "1"));
                let first = start.parse::<usize>().map_err(|_| bad())?;
                let count = count.parse::<usize>().map_err(|_| bad())?;
                // A pure deletion is anchored between two surviving lines.
                let end = first
                    .checked_add(if count == 0 { 1 } else { count - 1 })
                    .ok_or_else(bad)?;
                sections
                    .last_mut()
                    .ok_or_else(bad)?
                    .push((first.max(1), end));
            }
        }
        let mut sections = sections.into_iter();
        for (name, kind) in tracked {
            // One raw T record corresponds to a deletion plus an addition.
            // Only the latter describes line numbers in the working copy.
            if kind == b'T' {
                sections.next().ok_or_else(bad)?;
            }
            let mut spans = sections.next().ok_or_else(bad)?;
            if kind == b'D' {
                spans = vec![(0, 0)]
            }
            if spans.is_empty() {
                ranges.push((name.clone(), 1, usize::MAX))
            } else {
                for &(a, b) in &spans {
                    ranges.push((name.clone(), a, b))
                }
            }
            summary.push(json!({"path":name,"kind":kind as char,"ranges":spans}));
        }
        if sections.next().is_some() {
            return Err(bad());
        }
        for raw in other.split(|&b| b == 0).filter(|r| !r.is_empty()) {
            let name = path(raw.strip_prefix(b"? ").ok_or_else(bad)?)?;
            ranges.push((name.clone(), 1, usize::MAX));
            summary.push(json!({"path":name,"kind":"?","ranges":[]}));
        }
        Ok(Impact {
            ranges,
            summary: Value::Array(summary),
            warnings,
        })
    }
}
