//! One permission domain per stdio session. No socket or shell. Native fallbacks take only validated reads.
const SESSION: bool = true;
const EMBEDDED: bool = false;
mod alternatives;
pub mod block;
mod bridge;
pub mod changes;
#[allow(dead_code)] // Only the standalone command follows the caller's locale.
mod collate;
pub mod context;
#[allow(dead_code)] // Only the standalone command reads while it lists.
mod crowd;
mod diff;
mod excerpts;
pub mod failures;
mod files;
mod git_config;
mod index;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod lines;
#[cfg(target_os = "macos")]
mod ls;
mod mcp;
mod native_read;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
#[allow(dead_code)] // The worker never starts a fallback pipeline.
mod records;
#[allow(dead_code)] // The worker reads bounded files on one thread.
mod regions;
#[cfg(target_os = "macos")]
mod sed;
mod session_git;
#[cfg(target_os = "macos")]
mod sha256;
#[allow(dead_code)]
mod sorted;
mod stamp;
mod streams;
mod symbols;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod tree;

use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const FRAME: usize = 64 * 1024;
const OUTPUT: usize = 256 * 1024;
const MAX_READS: usize = 128;

#[derive(Default)]
struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > OUTPUT - self.0.len() {
            return Err(io::Error::other("output exceeds 256 KiB, narrow the read"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// serde_json rounds out-of-range JSON integers to floats. Never echo a lossy ID.
fn valid_id(id: &Value) -> bool {
    id.is_null() || id.is_string() || id.is_u64() || id.is_i64()
}

fn failure(message: impl ToString) -> Value {
    json!({"status":2, "error":message.to_string()})
}

fn bytes(result: &mut Value, key: &str, buf: &[u8]) {
    if let Ok(text) = std::str::from_utf8(buf) {
        result[key] = Value::from(text);
    } else {
        const HEX: &[u8] = b"0123456789abcdef";
        let mut encoded = String::with_capacity(2 * buf.len());
        for &b in buf {
            encoded.push(HEX[(b >> 4) as usize] as char);
            encoded.push(HEX[(b & 15) as usize] as char);
        }
        result[format!("{key}_hex")] = Value::String(encoded);
    }
}

fn result(code: u8, buf: &[u8]) -> Value {
    let mut row = json!({"status":code});
    bytes(&mut row, "out", buf);
    row
}

struct Session {
    trusted_mcp: bool,
    index: index::Index,
    git: Option<session_git::Git>,
    jobs: usize,
}

impl Session {
    fn new(jobs: Option<usize>, git: Option<session_git::Git>) -> Self {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        Self {
            trusted_mcp: false,
            index: index::Index::default(),
            git,
            jobs: jobs.unwrap_or_else(|| (cores / 2).clamp(1, 4)).min(cores),
        }
    }
    fn request(&self, req: &Value, scratch: &mut Buffer) -> Value {
        if !valid_id(&req["id"]) {
            return failure("expected a string, 64-bit integer or null id");
        }
        let mut reply = match self.reads(&req["reads"], scratch) {
            Ok(rows) => {
                let mut object = json!({});
                object["results"] = Value::Array(rows);
                object
            }
            Err(msg) => failure(msg),
        };
        reply["id"] = req["id"].clone();
        reply
    }
    fn one(&self, command: &[&str], out: &mut Buffer) -> Value {
        let Some((&tool, args)) = command.split_first() else {
            return failure("empty read");
        };
        out.0.clear();
        let read = match tool {
            "understand" => return self.context_row(args, false).unwrap_or_else(failure),
            "git" if self.trusted_mcp => return failure("use a dedicated MCP tool"),
            "git" if args.first() == Some(&"impact") => {
                return self.context_row(&args[1..], true).unwrap_or_else(failure);
            }
            "git" => {
                return match &self.git {
                    Some(git) => git.read(args).unwrap_or_else(failure),
                    None => failure("Git disabled for this session"),
                };
            }
            "index" => Some(self.index.run(args, out)),
            "preview" => match args {
                [end @ ("head" | "tail"), lines, bytes, path]
                    if !lines.starts_with('0') && !bytes.starts_with('0') =>
                {
                    files::number(bytes).and_then(|width| {
                        files::preview(*end == "tail", &["-n", lines, path], width, true, out)
                    })
                }
                #[cfg(target_os = "macos")]
                ["rg", bytes, flag, count @ .., needle, path]
                    if !bytes.starts_with('0')
                        && tree::rg_path(path)
                        && env::var_os("RIPGREP_CONFIG_PATH").is_none() =>
                {
                    use records::RgHits::{First, Last};
                    let hits = match count {
                        [] => Some(First(usize::MAX)),
                        ["-m", n] if !n.starts_with('0') => files::number(n).map(First),
                        ["tail", n] if !n.starts_with('0') => files::number(n).map(Last),
                        _ => None,
                    };
                    files::number(bytes).zip(hits).and_then(|(width, hits)| {
                        let cut = records::RgCut {
                            width,
                            bytes: true,
                            check_rest: false,
                        };
                        records::rg_preview(&[flag, needle], path, hits, Some(cut), out)
                    })
                }
                _ => None,
            },
            "wc" if args == ["-l"] => None, // stdin belongs exclusively to the protocol
            "grep" | "rg" | "head" | "tail" | "sed" | "cut" | "cat" | "awk" | "nl" | "diff"
            | "rev" | "comm" | "ls" | "shasum" | "wc" | "sort" | "uniq" | "basename"
            | "dirname" => {
                let read = files::run(tool, args, true, out);
                #[cfg(target_os = "macos")]
                let read = if tool == "sed" {
                    sed::or_ranges(read, args, true, out)
                } else {
                    read
                };
                read.or_else(|| native_read::run(tool, args, out))
            }
            _ => None,
        };
        match read {
            Some(Ok(code)) => result(code, &out.0),
            Some(Err(err)) => failure(err),
            None => failure("unsupported read or inaccessible input, run separately"),
        }
    }

    // Validate each explicit read set before sharing work.
    fn reads(&self, input: &Value, scratch: &mut Buffer) -> Result<Vec<Value>, &'static str> {
        let list = input
            .as_array()
            .filter(|v| (1..=MAX_READS).contains(&v.len()))
            .ok_or("expected 1..128 reads")?;
        let mut commands = Vec::with_capacity(list.len());
        for row in list {
            let words = row
                .as_array()
                .filter(|a| {
                    (1..=64).contains(&a.len())
                        || (a.len() <= 515
                            && a.first().and_then(Value::as_str) == Some("index")
                            && a.get(1).and_then(Value::as_str) == Some("many"))
                })
                .ok_or("expected argv arrays with 1..64 words")?;
            let argv = words
                .iter()
                .map(|s| {
                    s.as_str()
                        .filter(|w| !w.contains('\0'))
                        .ok_or("expected string arguments without NUL")
                })
                .collect::<Result<Vec<_>, _>>()?;
            commands.push(argv);
        }
        self.execute_reads(&commands, scratch)
    }

    fn execute_reads(
        &self,
        commands: &[Vec<&str>],
        scratch: &mut Buffer,
    ) -> Result<Vec<Value>, &'static str> {
        if commands.len() == 1 {
            return Ok(vec![self.one(&commands[0], scratch)]);
        }
        if commands.iter().any(|args| args == &["git", "changes"]) {
            return Err("send git changes alone so its acknowledgement is unambiguous");
        }

        let mut ids = HashMap::new();
        let mut unique = Vec::new();
        let mut positions = Vec::with_capacity(commands.len());
        for argv in commands {
            positions.push(*ids.entry(argv).or_insert_with(|| {
                unique.push(argv.as_slice());
                unique.len() - 1
            }));
        }
        let mut rows = vec![Value::Null; unique.len()];
        let mut groups = HashMap::<_, Vec<usize>>::new();
        let mut normal = vec![];
        let mut files = HashMap::<_, Vec<usize>>::new();
        for (i, cmd) in unique.iter().enumerate() {
            let key = match *cmd {
                ["understand", root, text] | ["understand", root, text, "full"]
                    if text.len() <= 4096 && !text.trim().is_empty() =>
                {
                    Some(("understand", *root, None))
                }
                ["index", "files", root, ..] if cmd.len() <= 4 => Some(("files", *root, None)),
                ["index", "lines", root, _, ..] if cmd.len() <= 5 => {
                    Some(("lines", *root, cmd.get(4)))
                }
                _ => None,
            };
            if let Some(key) = key {
                groups.entry(key).or_default().push(i);
            } else if let Some(p) = excerpts::path(cmd) {
                files.entry(p).or_default().push(i);
            } else {
                normal.push(i);
            }
        }
        for (path, group) in files {
            if let &[a, b] = group.as_slice()
                && let Some((first, second)) = excerpts::ends(unique[a], unique[b], scratch)
            {
                rows[a] = first;
                rows[b] = second;
            } else if group.len() >= 2
                && let Some(file) = excerpts::Snapshot::load(path)
            {
                for i in group {
                    match file.read(unique[i], scratch) {
                        Some(row) => rows[i] = row,
                        None => normal.push(i),
                    }
                }
            } else {
                normal.extend(group);
            }
        }
        for (&(mode, root, _), group) in &groups {
            if mode == "understand" {
                self.context_group(root, group, &unique, &mut rows);
                continue;
            }
            let queries: Vec<_> = group.iter().map(|&i| &unique[i][1..]).collect();
            let mut buffers: Vec<_> = group.iter().map(|_| Buffer::default()).collect();
            match self.index.run_many(&queries, &mut buffers) {
                Ok(codes) => {
                    for ((&i, out), code) in group.iter().zip(buffers).zip(codes) {
                        rows[i] = result(code, &out.0);
                    }
                }
                // Preserve independent failures, even when one selection exceeded its limit.
                Err(_) => normal.extend(group),
            }
        }

        // Small reads cost less than spawning a thread. Dynamically distribute larger sets.
        let git = normal.iter().filter(|&&i| unique[i][0] == "git").count();
        let width = normal.len().div_ceil(8).max(git.min(2)).min(self.jobs);
        if width <= 1 {
            for i in normal {
                rows[i] = self.one(unique[i], scratch);
            }
        } else {
            let next = AtomicUsize::new(0);
            let run = || {
                let mut buf = Buffer::default();
                let mut local = Vec::new();
                while let Some(&i) = normal.get(next.fetch_add(1, Ordering::Relaxed)) {
                    local.push((i, self.one(unique[i], &mut buf)));
                }
                local
            };
            thread::scope(|scope| {
                let handles: Vec<_> = (1..width)
                    .filter_map(|_| thread::Builder::new().spawn_scoped(scope, run).ok())
                    .collect();
                for (i, row) in run()
                    .into_iter()
                    .chain(handles.into_iter().flat_map(|h| h.join().unwrap()))
                {
                    rows[i] = row;
                }
            });
        }
        // Enforce a total response budget before expanding repeated large reads.
        let mut left = 2usize << 20;
        for &i in &positions {
            let size: usize = rows[i]
                .as_object()
                .unwrap()
                .values()
                .filter_map(Value::as_str)
                .map(str::len)
                .sum();
            let size = size + rows[i].get("context").map_or(0, |v| v.to_string().len());
            left = left
                .checked_sub(size)
                .ok_or("combined output exceeds 2 MiB, split the read set")?;
        }
        if unique.len() == commands.len() {
            return Ok(rows);
        }
        Ok(positions.into_iter().map(|i| rows[i].clone()).collect())
    }
}

// Only borrow complete frames already in the input buffer. A partial frame, control
// message, explicit batch or operation with its own state ends the group.
fn single_read(req: &Value, protocol: bool) -> Option<Vec<&str>> {
    if !valid_id(req.get("id")?) {
        return None;
    }
    let reads = if protocol {
        let params = &req["params"];
        if req["jsonrpc"] != "2.0"
            || req["method"] != "tools/call"
            || params["name"] != "jutils_read"
            || params["arguments"].as_object()?.len() != 1
        {
            return None;
        }
        &params["arguments"]["reads"]
    } else {
        if req.as_object()?.len() != 2 {
            return None;
        }
        &req["reads"]
    };
    let [cmd] = reads.as_array()?.as_slice() else {
        return None;
    };
    let args = cmd
        .as_array()?
        .iter()
        .map(|s| s.as_str().filter(|w| !w.contains('\0')))
        .collect::<Option<Vec<_>>>()?;
    excerpts::path(&args)?;
    Some(args)
}

fn ready_reads(first: &Value, pending: &[u8], protocol: bool) -> (Vec<Value>, usize) {
    if !pending.contains(&b'\n') || single_read(first, protocol).is_none() {
        return (Vec::new(), 0);
    }
    let mut extra = Vec::new();
    let mut consumed = 0;
    // Four binary results still fit the 2 MiB budget after hex encoding.
    for line in pending.split_inclusive(|b| *b == b'\n').take(3) {
        if !line.ends_with(b"\n") {
            break;
        }
        let Ok(req) = serde_json::from_slice(line) else {
            break;
        };
        if single_read(&req, protocol).is_none() {
            break;
        }
        extra.push(req);
        consumed += line.len();
    }
    (extra, consumed)
}

fn serve(session: &Session, protocol: bool) -> io::Result<()> {
    let mut input = io::BufReader::new(io::stdin().lock());
    // Escaping control bytes can expand a 2 MiB read set sixfold.
    let mut output = io::BufWriter::with_capacity(FRAME, io::stdout().lock());
    let mut line = Vec::with_capacity(4096);
    let mut scratch = Buffer::default();
    let mut server = mcp::Server::default();
    loop {
        line.clear();
        let n = input
            .by_ref()
            .take(FRAME as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        let request = if n > FRAME {
            if !line.ends_with(b"\n") {
                input.skip_until(b'\n')?;
            }
            None
        } else {
            serde_json::from_slice::<Value>(&line).ok()
        };
        if let Some(first) = &request
            && (!protocol || server.ready)
        {
            let (extra, consumed) = ready_reads(first, input.buffer(), protocol);
            if !extra.is_empty() {
                let requests = std::iter::once(first).chain(&extra);
                let commands: Vec<_> = requests
                    .clone()
                    .map(|r| single_read(r, protocol).unwrap())
                    .collect();
                if let Ok(rows) = session.execute_reads(&commands, &mut scratch) {
                    input.consume(consumed);
                    for (req, row) in requests.zip(rows) {
                        let reply = if protocol {
                            json!({"jsonrpc":"2.0","id":req["id"],"result":mcp::rows_result(vec![row])})
                        } else {
                            json!({"id":req["id"],"results":[row]})
                        };
                        serde_json::to_writer(&mut output, &reply)?;
                        output.write_all(b"\n")?;
                    }
                    output.flush()?;
                    continue;
                }
            }
        }
        let response = match request {
            None if protocol => mcp::error(&Value::Null, -32700, "malformed or oversized request"),
            None => failure("invalid JSON or frame larger than 64 KiB"),
            Some(req) if protocol => {
                let Some(response) = server.handle(&req, session, &mut scratch) else {
                    continue;
                };
                response
            }
            Some(req) => session.request(&req, &mut scratch),
        };
        serde_json::to_writer(&mut output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

fn start() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let mut mcp = false;
    let mut trusted = false;
    let mut git = None;
    let mut root = None;
    let mut jobs = None;
    let invalid = || {
        io::Error::other(
            "usage: jutils-agent [--root DIR] [--jobs 1..4] [--mcp [--trusted-git] | --git /absolute/path/to/git]",
        )
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                let _ = writeln!(io::stdout(), "{}", invalid());
                return Ok(());
            }
            Some("--version") => {
                let _ = writeln!(io::stdout(), "jutils-agent {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--mcp") if !mcp && git.is_none() => mcp = true,
            Some("--trusted-git") if mcp && !trusted => trusted = true,
            Some("--root") if root.is_none() => root = Some(args.next().ok_or_else(invalid)?),
            Some("--git") if !mcp && git.is_none() => {
                let path = PathBuf::from(args.next().ok_or_else(invalid)?);
                if !path.is_absolute() || !path.is_file() {
                    return Err(invalid());
                }
                git = Some(session_git::Git::new(path));
            }
            Some("--jobs") if jobs.is_none() => {
                jobs = Some(
                    args.next()
                        .and_then(|n| n.to_str()?.parse::<usize>().ok())
                        .filter(|n| (1..=4).contains(n))
                        .ok_or_else(invalid)?,
                );
            }
            _ => return Err(invalid()),
        }
    }
    if trusted {
        git = Some(session_git::Git::new("/usr/bin/git".into()));
    }
    if let Some(path) = root {
        if files::privacy::private(&path.to_string_lossy()) {
            return Err(io::Error::other("private path"));
        }
        env::set_current_dir(path)?;
    }
    if !files::standard_mode() {
        return Err(io::Error::other("COMMAND_MODE must be unset or unix2003"));
    }
    let mut session = Session::new(jobs, git);
    session.trusted_mcp = trusted;
    serve(&session, mcp)
}

pub fn worker() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jutils-agent: {e}");
            ExitCode::from(2)
        }
    }
}

#[test]
fn automatic_batches_stop_at_barriers_and_partial_frames() {
    for protocol in [false, true] {
        let frame = |id: u32, cmd: Value| {
            if protocol {
                json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"jutils_read","arguments":{"reads":[cmd]}}})
            } else {
                json!({"id":id,"reads":[cmd]})
            }
        };
        let short = frame(1, json!(["tail", "-5", "file"]));
        let other = frame(2, json!(["head", "-3", "file"]));
        let pair = format!("{other}\n");
        assert_eq!(
            ready_reads(&short, pair.as_bytes(), protocol),
            (vec![other], pair.len())
        );
        let first = frame(1, json!(["head", "file"]));
        let next = frame(2, json!(["wc", "-l", "file"]));
        let valid = format!("{next}\n");
        for barrier in [
            frame(3, json!(["git", "changes"])),
            frame(3, json!(["cat", "f\u{0}"])),
            json!({"id":4,"method":"ping"}),
            frame(3, json!(["understand", ".", "name"])),
        ] {
            let pending = format!("{valid}{barrier}\n{valid}");
            assert_eq!(
                ready_reads(&first, pending.as_bytes(), protocol),
                (vec![next.clone()], valid.len())
            );
        }
        assert_eq!(
            ready_reads(&first, next.to_string().as_bytes(), protocol).1,
            0
        );
        assert_eq!(
            ready_reads(&first, valid.repeat(10).as_bytes(), protocol)
                .0
                .len(),
            3
        );
    }
}
