//! Explicit multicall entry point. Never parse a shell command or install shims.
mod files;
mod records;

use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const HELP: &str = "Usage: jutils [--gnu] TOOL [ARG ...]
       jutils git [ARG ...] | jutils apple-git [ARG ...]
       jutils pipe grep -aF TEXT FILE :: wc -l
       jutils pipe cat FILE :: grep -aF TEXT [:: wc -l]
Tools: grep cut head tail cat sed ls find wc sort uniq tr awk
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
        "ls" | "cat" => format!("/bin/{tool}"),
        "grep" | "cut" | "head" | "tail" | "sed" | "find" | "wc" | "sort" | "uniq" | "tr"
        | "awk" => format!("/usr/bin/{tool}"),
        "git" if !gnu => return exec("git".as_ref(), &args),
        "apple-git" if !gnu => {
            // Explicitly pin the Xcode installation only for direct read commands.
            let git = match args.first().and_then(|s| s.to_str()) {
                Some("status" | "diff" | "log" | "show" | "grep" | "cat-file")
                    if env::var_os("DEVELOPER_DIR").is_none()
                        && std::path::Path::new(XCODE_GIT).is_file() =>
                {
                    XCODE_GIT
                }
                _ => "/usr/bin/git",
            };
            return exec(git.as_ref(), &args);
        }
        "pipe" if !gnu => String::new(),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    if gnu {
        return exec(format!("g{tool}").as_ref(), &args);
    }

    // Rust ignores SIGPIPE by default. Match the Unix command line convention.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let mut out = BufWriter::with_capacity(128 * 1024, io::stdout().lock());
    let c = matches!(env::var("LC_ALL").as_deref(), Ok("C" | "POSIX"));
    let parsed: Option<Vec<_>> = args.iter().map(|s| s.to_str()).collect();
    let result = if let Some(a) = parsed.as_deref() {
        if tool == "pipe" {
            records::pipeline(a, c, &mut out)
        } else if !io::stdout().is_terminal() && env::var_os("COMMAND_MODE").is_none() {
            files::run(tool, a, c, &mut out)
        } else {
            None
        }
    } else {
        None
    };
    match result {
        Some(r) => match r.and_then(|status| out.flush().map(|_| status)) {
            Ok(n) => ExitCode::from(n),
            Err(e) => {
                eprintln!("{tool}: {e}");
                ExitCode::from(if tool == "grep" { 2 } else { 1 })
            }
        },
        None if tool == "pipe" => {
            eprintln!("jutils: unsupported pipeline (see jutils --help)");
            ExitCode::from(2)
        }
        None => exec(native.as_ref(), &args),
    }
}

const XCODE_GIT: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/git";
