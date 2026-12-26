//! Explicit multicall entry point. Never parse a shell command or install shims.
const SESSION: bool = false;
const EMBEDDED: bool = false;

// Identify a compatible read dispatcher without launching it or loading any code.
#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__TEXT,__jutils_read2")]
static READ_ABI: u8 = 1;
mod alternatives;
mod diff;
mod files;
mod mutations;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
mod records;
#[cfg(target_os = "macos")]
mod replace;
#[cfg(target_os = "macos")]
mod sha256;
mod stdio;
mod streams;

use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, IsTerminal, Seek, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const HELP: &str = "Usage: jutils [--gnu] TOOL [ARG ...]
       jutils understand [--root DIR] [--full] [--git /path/to/git] QUERY
       jutils impact --git /path/to/git [--root DIR] [--full] [QUERY]
       jutils search-many [--root DIR] TEXT ...
       jutils git [ARG ...] | jutils apple-git [ARG ...]
       jutils replace FILE [--all] [--files OLD NEW ...]
       jutils batch TOOL [ARG ...] ::: TOOL [ARG ...] ...
       jutils pipe grep -aF TEXT FILE :: wc -l
       jutils pipe cat FILE :: grep -aF TEXT [:: wc -l]
       jutils pipe {nl -ba|cat -n} FILE :: sed -n START,ENDp
Tools: grep cut head tail cat sed ls find wc sort uniq tr awk nl
       pwd basename dirname realpath readlink stat rg diff shasum date comm rev cp mkdir rm ps
See README.md for supported fast paths and delegated operations.";

fn exec(program: &OsStr, args: &[OsString]) -> ExitCode {
    execute(
        Command::new(program)
            .arg0(std::path::Path::new(program).file_name().unwrap_or(program))
            .args(args),
    )
}

fn execute(command: &mut Command) -> ExitCode {
    // Keep Rust's reserved descriptors valid up to exec, then restore the caller's closures.
    for fd in 0..=2 {
        if stdio::inherited_closed(fd) {
            // SAFETY: this only marks a runtime placeholder for closure on exec.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
    }
    let err = command.exec();
    let program = command.get_program();
    eprintln!("jutils: {}: {err}", program.to_string_lossy());
    ExitCode::from(if err.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    })
}

fn grep_or_native(
    args: &[&str],
    c: bool,
    out: &mut impl Write,
) -> Result<io::Result<u8>, Box<Command>> {
    let mut original = None;
    if let Some(result) =
        records::run_retaining_grep("grep", args, out, None, c, Some(&mut original))
    {
        return Ok(result);
    }
    let mut cmd = Command::new("/usr/bin/grep");
    cmd.arg0("grep");
    if let (Some(mut file), Some((path, options))) = (original, args.split_last()) {
        if let Err(e) = file.rewind() {
            return Ok(Err(e));
        }
        cmd.arg(format!("--label={path}"))
            .args(options)
            .arg("-")
            .stdin(file);
    } else {
        cmd.args(args);
    }
    Err(Box::new(cmd))
}

#[test]
fn grep_fallback_keeps_the_file_open_across_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("label with spaces");
    let other = dir.path().join("other");
    let args = ["-n", "-F", "hit", path.to_str().unwrap()];
    for data in [b"hit first\0\n".as_slice(), b"hit first\nhit last\0\n"] {
        std::fs::write(&path, data).unwrap();
        let expected = Command::new("/usr/bin/grep").args(args).output().unwrap();
        let mut out = Vec::new();
        let mut fallback = grep_or_native(&args, true, &mut out).unwrap_err();
        assert!(out.is_empty());
        // Interpose exactly between the failed scan and the native launch.
        std::fs::write(&other, "hit replacement\n").unwrap();
        if data.starts_with(b"hit first\n") {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::rename(&other, &path).unwrap();
        }
        assert_eq!(fallback.output().unwrap(), expected);
    }
}

#[test]
fn parallel_retry_over_half_budget_keeps_grep_write_error() {
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(libc::EFBIG))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let half = 16 << 20;
    let mut text = vec![b'x'; 2 * half + 1];
    text[..3].copy_from_slice(b"hit");
    text[half] = b'\n';
    std::fs::write(file.path(), text).unwrap();
    let args = ["-nF", "hit", file.path().to_str().unwrap()];
    let error = grep_or_native(&args, true, &mut Full).unwrap().unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EFBIG));
}

#[test]
fn parallel_grep_numbers_across_the_split_and_defers_binary_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input");
    let mut text = b"other\n".repeat(350_000);
    text.extend_from_slice(b"hit:one\n");
    text.extend_from_slice(&b"blank\n".repeat(350_000));
    text.extend_from_slice(b"hit:\xff");
    std::fs::write(&path, &text).unwrap();
    for (flag, expected) in [
        ("-nF", b"350001:hit:one\n700002:hit:\xff\n".as_slice()),
        ("-cF", b"2\n"),
        ("-vc", b"700000\n"),
    ] {
        let mut out = Vec::new();
        let args = [flag, "hit", path.to_str().unwrap()];
        assert_eq!(grep_or_native(&args, true, &mut out).unwrap().unwrap(), 0);
        assert_eq!(out, expected);
    }
    text.push(0);
    std::fs::write(&path, text).unwrap();
    let mut out = Vec::new();
    let args = ["-nF", "hit", path.to_str().unwrap()];
    assert!(grep_or_native(&args, true, &mut out).is_err());
    assert!(out.is_empty());
}

fn main() -> ExitCode {
    let mut argv = env::args_os().skip(1);
    let first = argv.next();
    let gnu = first.as_deref() == Some(OsStr::new("--gnu"));
    let name = if gnu { argv.next() } else { first };
    let tool = name.as_deref().and_then(OsStr::to_str).unwrap_or("");
    let args: Vec<_> = argv.collect();
    let prefix = match tool {
        #[cfg(target_os = "macos")]
        "replace" if !gnu => {
            return match replace::run(&args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("jutils replace: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        "--version" => {
            println!("jutils {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        "ls" | "cat" | "pwd" | "realpath" | "cp" | "mkdir" | "rm" => "/bin/",
        "grep" | "cut" | "head" | "tail" | "sed" | "find" | "wc" | "sort" | "uniq" | "tr"
        | "awk" | "nl" | "basename" | "dirname" | "readlink" | "stat" => "/usr/bin/",
        "ps" if !gnu => "/bin/",
        "diff" => "/usr/bin/",
        "shasum" | "comm" | "rev" if !gnu => "/usr/bin/",
        "date"
            if !gnu
                && args.len() == 2
                && args[0] == "-u"
                && args[1].as_encoded_bytes().starts_with(b"+") =>
        {
            "/bin/"
        }
        "rg" if !gnu => "",
        "git" if !gnu => return exec("git".as_ref(), &args),
        "apple-git" if !gnu => {
            // Recognize only known global options, forwarding the original argv unchanged.
            let mut rest = args.as_slice();
            loop {
                match rest {
                    [opt, _, tail @ ..] if opt == "-C" => rest = tail,
                    [opt, tail @ ..] if opt == "--no-pager" => rest = tail,
                    _ => break,
                }
            }
            let git = match rest.first().and_then(|s| s.to_str()) {
                Some(
                    "status" | "diff" | "log" | "show" | "grep" | "cat-file" | "rev-parse"
                    | "ls-files" | "ls-tree" | "blame",
                ) if env::var_os("DEVELOPER_DIR").is_none()
                    && std::path::Path::new(XCODE_GIT).is_file() =>
                {
                    XCODE_GIT
                }
                _ => "/usr/bin/git",
            };
            return exec(git.as_ref(), &args);
        }
        "understand" | "impact" | "search-many" if !gnu => {
            return jcore::context::command(tool, &args);
        }
        "pipe" | "batch" if !gnu => "",
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    if gnu {
        return exec(format!("g{tool}").as_ref(), &args);
    }

    let native = || exec(format!("{prefix}{tool}").as_ref(), &args);
    // ripgrep treats a closed reader specially. Keep its pipe and terminal
    // behavior intact. Explicit batches use the same SIGPIPE for every stage.
    if tool == "rg" && !std::fs::metadata("/dev/fd/1").is_ok_and(|m| m.is_file()) {
        return native();
    }
    // Rust ignores SIGPIPE by default. Match the Unix command line convention.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let c = match env::var_os("LC_ALL").filter(|v| !v.is_empty()) {
        Some(locale) => locale == "C" || locale == "POSIX",
        None => ["LC_CTYPE", "LC_COLLATE", "LC_NUMERIC", "LANG"]
            .iter()
            .all(|key| env::var_os(key).is_none_or(|v| v.is_empty() || v == "C" || v == "POSIX")),
    };
    let parsed: Option<Vec<_>> = args.iter().map(|s| s.to_str()).collect();
    let standard = env::var_os("COMMAND_MODE").is_none();
    // Keep file mutations out of read-only batches, including all fallback routes.
    if matches!(tool, "cp" | "mkdir" | "rm") {
        if c && standard
            && let Some(a) = parsed.as_deref()
            && let Some(status) = mutations::run(tool, a)
        {
            return ExitCode::from(status);
        }
        return native();
    }
    let writable = !stdio::inherited_closed(1) && stdio::writable(1);
    if !matches!(tool, "batch" | "pipe") && (!writable || stdio::inherited_closed(0)) {
        return native();
    }
    let fast = writable && standard && !io::stdout().is_terminal();
    let mut out = BufWriter::with_capacity(128 * 1024, io::stdout().lock());
    let result = match (tool, parsed.as_deref()) {
        ("grep", Some(a)) if fast => match grep_or_native(a, c, &mut out) {
            Ok(result) => Some(result),
            Err(mut cmd) => return execute(&mut cmd),
        },
        ("batch", Some(a)) if fast => return batch(a, c, &mut out),
        ("pipe", Some(a)) if writable => records::pipeline(a, c, &mut out),
        (_, Some(a)) if fast => files::run(tool, a, c, &mut out),
        _ => None,
    };
    match result {
        Some(r) => finish(tool, r, &mut out),
        None if tool == "batch" => {
            eprintln!(
                "jutils: batch requires UTF-8 arguments, non-terminal output and unset COMMAND_MODE"
            );
            ExitCode::from(2)
        }
        None if tool == "pipe" => {
            eprintln!("jutils: unsupported pipeline (see jutils --help)");
            ExitCode::from(2)
        }
        None => native(),
    }
}

const XCODE_GIT: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/git";

fn finish(tool: &str, result: io::Result<u8>, out: &mut impl Write) -> ExitCode {
    match result.and_then(|status| out.flush().map(|_| status)) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            eprintln!("{tool}: {e}");
            ExitCode::from(if matches!(tool, "grep" | "rg") { 2 } else { 1 })
        }
    }
}

// Each stage opens its inputs afresh. Never pass a batch operand to a shell.
fn batch(args: &[&str], c: bool, out: &mut impl Write) -> ExitCode {
    for (i, stage) in args.split(|s| *s == ":::").enumerate() {
        let Some((tool, argv)) = stage.split_first() else {
            eprintln!("jutils: empty batch stage {}", i + 1);
            return ExitCode::from(2);
        };
        let result = if *tool == "pipe" {
            records::pipeline(argv, c, out)
        } else {
            files::run(tool, argv, c, out)
        };
        let Some(status) = result else {
            eprintln!(
                "jutils: batch stage {} unavailable, run this command separately",
                i + 1
            );
            return ExitCode::from(2);
        };
        let code = finish(tool, status, out);
        if code != ExitCode::SUCCESS {
            return code;
        }
    }
    ExitCode::SUCCESS
}
