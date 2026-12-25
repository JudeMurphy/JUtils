//! Explicit multicall entry point. Never parse a shell command or install shims.
const SESSION: bool = false;
mod diff;
mod files;
mod mutations;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
mod records;

use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const HELP: &str = "Usage: jutils [--gnu] TOOL [ARG ...]
       jutils understand [--root DIR] [--full] [--git /path/to/git] QUERY
       jutils impact --git /path/to/git [--root DIR] [--full] [QUERY]
       jutils search-many [--root DIR] TEXT ...
       jutils git [ARG ...] | jutils apple-git [ARG ...]
       jutils batch TOOL [ARG ...] ::: TOOL [ARG ...] ...
       jutils pipe grep -aF TEXT FILE :: wc -l
       jutils pipe cat FILE :: grep -aF TEXT [:: wc -l]
       jutils pipe {nl -ba|cat -n} FILE :: sed -n START,ENDp
Tools: grep cut head tail cat sed ls find wc sort uniq tr awk nl
       pwd basename dirname realpath readlink stat rg diff cp mkdir rm ps
See README.md for supported fast paths and delegated operations.";

fn exec(program: &OsStr, args: &[OsString]) -> ExitCode {
    let err = Command::new(program)
        .arg0(std::path::Path::new(program).file_name().unwrap_or(program))
        .args(args)
        .exec();
    eprintln!("jutils: {}: {err}", program.to_string_lossy());
    ExitCode::from(if err.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    })
}

fn main() -> ExitCode {
    let mut argv = env::args_os().skip(1);
    let first = argv.next();
    let gnu = first.as_deref() == Some(OsStr::new("--gnu"));
    let name = if gnu { argv.next() } else { first };
    let tool = name.as_deref().and_then(OsStr::to_str).unwrap_or("");
    let args: Vec<_> = argv.collect();
    let native = match tool {
        "--version" => {
            println!("jutils {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        "ls" | "cat" | "pwd" | "realpath" | "cp" | "mkdir" | "rm" => format!("/bin/{tool}"),
        "grep" | "cut" | "head" | "tail" | "sed" | "find" | "wc" | "sort" | "uniq" | "tr"
        | "awk" | "nl" | "basename" | "dirname" | "readlink" | "stat" => format!("/usr/bin/{tool}"),
        "ps" if !gnu => String::from("/bin/ps"),
        "diff" => String::from("/usr/bin/diff"),
        "rg" if !gnu => String::from("rg"),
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
        "pipe" | "batch" if !gnu => String::new(),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    if gnu {
        return exec(format!("g{tool}").as_ref(), &args);
    }

    // ripgrep treats a closed reader specially. Keep its pipe and terminal
    // behavior intact. Explicit batches use the same SIGPIPE for every stage.
    if tool == "rg" && !std::fs::metadata("/dev/fd/1").is_ok_and(|m| m.is_file()) {
        return exec(native.as_ref(), &args);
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
        return exec(native.as_ref(), &args);
    }
    let fast = standard && !io::stdout().is_terminal();
    let mut out = BufWriter::with_capacity(128 * 1024, io::stdout().lock());
    let result = match (tool, parsed.as_deref()) {
        ("batch", Some(a)) if fast => return batch(a, c, &mut out),
        ("pipe", Some(a)) => records::pipeline(a, c, &mut out),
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
        None => exec(native.as_ref(), &args),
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
