//! Explicit multicall entry point. Never parse a shell command or install shims.
const SESSION: bool = false;
const EMBEDDED: bool = false;

// Identify a compatible read dispatcher without launching it or loading any code.
#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__TEXT,__jutils_read2")]
static READ_ABI: u8 = 1;
mod alternatives;
mod caller;
mod collate;
#[cfg(target_os = "macos")]
mod crowd;
mod diff;
mod files;
#[cfg(target_os = "macos")]
mod filters;
#[cfg(target_os = "macos")]
mod folders;
mod git_config;
#[cfg(target_os = "macos")]
mod held;
#[cfg(target_os = "macos")]
mod history;
#[cfg(target_os = "macos")]
mod lines;
#[cfg(target_os = "macos")]
mod ls;
mod mutations;
#[cfg(target_os = "macos")]
mod named;
mod native_read;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
mod records;
#[cfg(target_os = "macos")]
mod recursive;
mod regions;
#[cfg(target_os = "macos")]
mod replace;
#[cfg(target_os = "macos")]
mod rules;
#[cfg(target_os = "macos")]
mod run;
#[cfg(target_os = "macos")]
mod sed;
#[cfg(target_os = "macos")]
mod sha256;
mod sorted;
#[cfg(target_os = "macos")]
mod stages;
#[cfg(target_os = "macos")]
mod stamp;
mod stdio;
mod streams;
#[cfg(target_os = "macos")]
mod tree;
#[cfg(target_os = "macos")]
mod wait;

use caller::command;
#[cfg(target_os = "macos")]
use caller::written;
#[cfg(target_os = "macos")]
use history::search::Form;
#[cfg(target_os = "macos")]
use recursive::is_dev_null;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, IsTerminal, Seek, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const HELP: &str = "Usage: jutils [--gnu] TOOL [ARG ...]
       jutils understand [--root DIR] [--full] [--git /path/to/git] QUERY
       jutils impact [--git /path/to/git] [--root DIR] [--full] [QUERY]
       jutils search-many [--root DIR] TEXT ...
       jutils wait [--timeout MS] [--tail N] file PATH | text PATH TEXT | pid PID
       jutils grep [-nFEiw] --block TEXT FILE ...  (each hit with its function, 400 lines at most)
       jutils run [--log NEW_FILE] COMMAND [ARG ...]  (whole output in a log; answers with
       failures, last lines, exit code and time, and returns the exit code of COMMAND)
       jutils failures LOG  (Jest, Playwright, pytest, cargo, Gradle)
       jutils changes  (branch, HEAD, recent commits, status, staged and unstaged diffs)
       jutils git [ARG ...] | jutils apple-git [ARG ...]
       jutils edit [--show] < blocks  (path, <<<<<<< SEARCH or TEXT, old lines or text, =======, new, >>>>>>> REPLACE)
       jutils replace < edits.json  (array of {path, edits: [{old, new}]})
       jutils replace FILE [--all] [--show] [--files OLD_FILE NEW_FILE ...]
       jutils batch TOOL [ARG ...] ::: TOOL [ARG ...] ...
       Batch supports multiple files for head tail grep wc ls cat and sed -n ranges,
       rg, git [-C DIR] status|diff|log|show|rev-parse|grep, and filters after :: such as
       jutils batch git log -9 --oneline :: cut -c1-80 ::: cat LOG :: rg '^FAIL' :: tail -n 8
       jutils pipe grep -aF TEXT FILE :: wc -l
       jutils pipe cat FILE :: grep -aF TEXT [:: wc -l]
       jutils pipe {nl -ba|cat -n} FILE :: sed -n START,ENDp
Tools: grep cut head tail cat sed ls find wc sort uniq tr awk nl
       pwd basename dirname realpath readlink stat rg diff shasum date comm rev cp mkdir rm ps
See README.md for supported fast paths and delegated operations.";

/// How many lines the reader of a search takes. JBash says so in the name of this process, where no
/// program that starts here finds it.
fn enough() -> Option<usize> {
    let name = env::args_os().next()?;
    name.to_str()?.strip_prefix("jutils:")?.parse().ok()
}

/// Reads of commits, names and files that need no Git. None starts it.
fn own_git(raw: &[OsString], apple: bool) -> Option<ExitCode> {
    #[cfg(target_os = "macos")]
    if !stdio::inherited_closed(1) && stdio::writable(1) && !io::stdout().is_terminal() {
        let args: Vec<_> = raw.iter().map(|arg| arg.to_str()).collect::<Option<_>>()?;
        if let Some(form) = history::search::form(&args) {
            return search(&form, &args, apple);
        }
        let mut selected = None;
        let answer = if apple {
            None
        } else if history::grep::form(&args).is_some() {
            history::grep::read(&args, enough())
        } else if history::difference::form(&args).is_some() {
            history::difference::read(&args, &mut selected)
        } else {
            history::status::read(&args, &mut selected).map(|answer| (0, answer))
        };
        let (code, answer) = match (answer, selected) {
            (Some(answer), _) => answer,
            (None, Some(program)) => return Some(exec(OsStr::new(program), raw)),
            (None, None) => (0, history::answer(&args, apple)?),
        };
        return Some(ExitCode::from(if written(&answer) { code } else { 128 }));
    }
    None
}

/// A search in the history. None leaves it to Git.
#[cfg(target_os = "macos")]
fn search(form: &Form<'_>, args: &[&str], apple: bool) -> Option<ExitCode> {
    let program = if apple {
        git_config::apple_git()
    } else {
        "git"
    }
    .as_ref();
    let find = || history::search::narrow(form, program);
    if !form.own() {
        if !stdio::inherited_closed(0) && !stdio::inherited_closed(2) {
            history::race::race(command(program, args), find);
        }
        return None;
    }
    Some(match find()? {
        Some(mut git) => execute(&mut git),
        None => ExitCode::SUCCESS,
    })
}

fn exec(program: &OsStr, args: &[impl AsRef<OsStr>]) -> ExitCode {
    execute(&mut command(program, args))
}

#[cfg(target_os = "macos")]
fn rg(args: &[OsString]) -> ExitCode {
    let found = folders::ripgrep();
    let program = found.as_ref().map_or("rg".as_ref(), Command::get_program);
    exec(program, args)
}

fn execute(command: &mut Command) -> ExitCode {
    // Keep Rust's reserved descriptors valid up to exec, then restore the caller's closures.
    for fd in 0..=2 {
        if stdio::inherited_closed(fd) {
            // SAFETY: this only marks a runtime placeholder for closure on exec.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
    }
    if stdio::sigpipe_ignored() {
        let ignore = || {
            // SAFETY: this process has no handler for the signal.
            unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
            Ok(())
        };
        // SAFETY: signal may be called there. Rust sets the default before it.
        unsafe { command.pre_exec(ignore) };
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
    discard: bool,
    out: &mut impl Write,
) -> Result<io::Result<u8>, Box<Command>> {
    #[cfg(target_os = "macos")]
    if c {
        if let Some(result) = recursive::run(args, out, None, false) {
            return Ok(result);
        }
    } else if tree::recursive(args)
        && let Some(result) = recursive::run(args, out, None, true)
    {
        return Ok(result);
    }
    let mut original = None;
    if let Some(result) =
        records::run_retaining_grep("grep", args, out, None, c, Some(&mut original), discard)
    {
        return Ok(result);
    }
    #[cfg(target_os = "macos")]
    if (c || records::verified_utf8_locale())
        && let Some(result) = named::run(std::path::Path::new(""), args, !c, out)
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
        let mut fallback = grep_or_native(&args, true, false, &mut out).unwrap_err();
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
    let error = grep_or_native(&args, true, false, &mut Full)
        .unwrap()
        .unwrap_err();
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
        assert_eq!(
            grep_or_native(&args, true, false, &mut out)
                .unwrap()
                .unwrap(),
            0
        );
        assert_eq!(out, expected);
    }
    text.push(0);
    std::fs::write(&path, text).unwrap();
    let mut out = Vec::new();
    let args = ["-nF", "hit", path.to_str().unwrap()];
    assert!(grep_or_native(&args, true, false, &mut out).is_err());
    assert!(out.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn discarded_grep_stops_at_the_first_match_but_still_checks_what_precedes_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    let path = path.to_str().unwrap();
    let filler = "other line\n".repeat(500_000);
    let run = |args: &[&str], discard| {
        let args = [args, &[path]].concat();
        grep_or_native(&args, true, discard, &mut Vec::new())
            .ok()
            .map(Result::unwrap)
    };
    // The NUL far behind the match sends the complete search to BSD grep.
    std::fs::write(path, format!("hit \n{filler}\0\n")).unwrap();
    for args in [
        &["-nF", "hit"][..],
        &["-F", "hit"],
        &["-cF", "hit"],
        &["-vF", "other"],
        &["-n", "^hit"],
        &["-nE", "^hit[[:space:]]+"],
    ] {
        assert_eq!(run(args, true), Some(0), "{args:?}");
        assert_eq!(run(args, false), None, "{args:?}");
    }
    // The same byte in front of the match, or without one, still decides.
    std::fs::write(path, format!("\0\n{filler}hit\n")).unwrap();
    assert_eq!(run(&["-nF", "hit"], true), None);
    std::fs::write(path, format!("{filler}hit\n")).unwrap();
    assert_eq!(run(&["-nF", "hit"], true), Some(0));
    assert_eq!(run(&["-nF", "absent"], true), Some(1));
}

// Under contention macOS can report EBADF or the devfs device for /dev/fd/1.
fn stdout_metadata() -> io::Result<std::fs::Metadata> {
    use std::os::fd::AsFd;
    std::fs::File::from(io::stdout().as_fd().try_clone_to_owned()?).metadata()
}

#[cfg(target_os = "macos")]
#[test]
fn concurrent_output_checks_do_not_force_rg_to_delegate() {
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;

    let out = std::fs::File::from(io::stdout().as_fd().try_clone_to_owned().unwrap());
    let want = out.metadata().unwrap();
    let ready = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                ready.wait();
                for _ in 0..256 {
                    let got = stdout_metadata().unwrap();
                    assert_eq!((got.dev(), got.ino()), (want.dev(), want.ino()));
                }
            });
        }
    });
}

fn main() -> ExitCode {
    let mut argv = env::args_os().skip(1);
    let first = argv.next();
    let gnu = first.as_deref() == Some(OsStr::new("--gnu"));
    let name = if gnu { argv.next() } else { first };
    let tool = name.as_deref().and_then(OsStr::to_str).unwrap_or("");
    let args: Vec<_> = argv.collect();
    if tool == "grep"
        && !gnu
        && let Some(code) = jcore::block::command(&args)
    {
        return code;
    }
    let prefix = match tool {
        #[cfg(target_os = "macos")]
        "wait" if !gnu => return wait::command(&args),
        #[cfg(target_os = "macos")]
        "run" if !gnu => return run::command(&args),
        #[cfg(target_os = "macos")]
        "failures" | "changes" | "edit" | "replace"
            if !gnu && args.len() == 1 && args[0] == "--help" =>
        {
            let _ = writeln!(io::stdout(), "{HELP}");
            return ExitCode::SUCCESS;
        }
        #[cfg(target_os = "macos")]
        "failures" if !gnu && args.len() == 1 => {
            return match args[0]
                .to_str()
                .ok_or_else(|| io::Error::other("invalid log path"))
                .and_then(jcore::failures::command)
                .and_then(|s| io::stdout().write_all(s.as_bytes()))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("jutils failures: {e}");
                    ExitCode::from(2)
                }
            };
        }
        #[cfg(target_os = "macos")]
        "changes" if !gnu && args.is_empty() => {
            return match jcore::changes::summary(".")
                .and_then(|s| io::stdout().write_all(s.as_bytes()))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("jutils changes: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        #[cfg(target_os = "macos")]
        "edit" | "replace" if !gnu => {
            let run = if tool == "edit" {
                replace::edit
            } else {
                replace::run
            };
            return match run(&args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("jutils {tool}: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        "--version" => {
            let _ = writeln!(io::stdout(), "jutils {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" => {
            let _ = writeln!(io::stdout(), "{HELP}");
            return ExitCode::SUCCESS;
        }
        "ls" | "cat" | "pwd" | "realpath" | "cp" | "mkdir" | "rm" => "/bin/",
        "grep" | "cut" | "head" | "tail" | "sed" | "find" | "wc" | "sort" | "uniq" | "tr"
        | "awk" | "nl" | "basename" | "dirname" | "readlink" | "stat" => "/usr/bin/",
        "ps" if !gnu => "/bin/",
        "diff" => "/usr/bin/",
        "shasum" | "comm" | "rev" if !gnu => "/usr/bin/",
        "date" if !gnu => "/bin/",
        "rg" if !gnu => "",
        "git" if !gnu => {
            return own_git(&args, false).unwrap_or_else(|| exec("git".as_ref(), &args));
        }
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
                ) => git_config::apple_git(),
                _ => "/usr/bin/git",
            };
            return own_git(&args, true).unwrap_or_else(|| exec(git.as_ref(), &args));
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

    let native = || {
        #[cfg(target_os = "macos")]
        if tool == "rg"
            && let Some(threads) = folders::rg_threads()
        {
            let args: Vec<_> = std::iter::once(threads.into())
                .chain(args.iter().cloned())
                .collect();
            return rg(&args);
        }
        #[cfg(target_os = "macos")]
        if tool == "rg" {
            return rg(&args);
        }
        exec(format!("{prefix}{tool}").as_ref(), &args)
    };
    let parsed: Option<Vec<_>> = args.iter().map(|s| s.to_str()).collect();
    // Each tool has its own words and codes for a closed pipe. ripgrep has none, and macOS grep
    // would show what private files hold, which a search of folders leaves out.
    let off = tool != "rg" && stdio::sigpipe_off();
    let stays = || tool == "grep" && parsed.as_deref().is_some_and(tree::recursive);
    if off && !prefix.is_empty() && !stays() {
        return native();
    }
    let destination = match tool {
        "grep" | "rg" => stdout_metadata().ok(),
        _ => None,
    };
    if tool == "rg" {
        use std::os::unix::fs::FileTypeExt;
        let Some(dst) = &destination else {
            return native();
        };
        if !dst.is_file() && !dst.file_type().is_fifo() && !is_dev_null(dst) {
            return native();
        }
        // Keep Rust's ignored SIGPIPE. Like rg, a closed reader ends the search without a message.
    } else if !off {
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    let c = match env::var_os("LC_ALL").filter(|v| !v.is_empty()) {
        Some(locale) => locale == "C" || locale == "POSIX",
        None => ["LC_CTYPE", "LC_COLLATE", "LC_NUMERIC", "LANG"]
            .iter()
            .all(|key| env::var_os(key).is_none_or(|v| v.is_empty() || v == "C" || v == "POSIX")),
    };
    let standard = files::standard_mode();
    // Keep file mutations out of read-only batches, including all fallback routes.
    if matches!(tool, "cp" | "mkdir" | "rm") {
        if (c || records::english_utf8())
            && standard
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
    #[cfg(target_os = "macos")]
    if let ("grep", Some(a)) = (tool, parsed.as_deref())
        && tree::recursive(a)
    {
        use std::os::fd::AsFd;
        if !fast || (!c && !records::verified_utf8_locale()) {
            return native();
        }
        let Some(dst) = &destination else {
            return native();
        };
        if dst.is_file() || (!c && is_dev_null(dst)) {
            return match recursive::redirected(a, !c, io::stdout().as_fd(), &mut out) {
                Some(result) => finish(tool, result, &mut out),
                None => native(),
            };
        }
    }
    // The first match settles the exit status when nobody can see the lines.
    let discard = fast && destination.as_ref().is_some_and(is_dev_null);
    let result = match (tool, parsed.as_deref()) {
        ("rg", Some(a)) if discard => {
            let one = records::run_retaining_grep(tool, a, &mut out, None, c, None, true);
            #[cfg(target_os = "macos")]
            let one = one.or_else(|| folders::run(a, folders::quiet(0), None, &mut out));
            one
        }
        ("grep", Some(a)) if fast => match grep_or_native(a, c, discard, &mut out) {
            Ok(result) => Some(result),
            Err(mut cmd) => return execute(&mut cmd),
        },
        #[cfg(target_os = "macos")]
        ("sed" | "cut" | "awk" | "sort" | "uniq" | "wc" | "comm", Some(a)) if fast && !c => {
            let done =
                files::run(tool, a, c, &mut out).or_else(|| records::batch_text(tool, a, &mut out));
            if tool == "sed" {
                sed::or_ranges(done, a, c, &mut out)
            } else {
                done
            }
        }
        #[cfg(target_os = "macos")]
        ("sed", Some(a)) if fast => {
            sed::or_ranges(files::run(tool, a, c, &mut out), a, true, &mut out)
        }
        ("batch", Some(a)) if fast => return batch(a, c, &mut out),
        ("pipe", Some(a)) if writable => records::pipeline(a, c, &mut out),
        #[cfg(target_os = "macos")]
        ("rg", Some(a)) if fast => files::run(tool, a, c, &mut out)
            .map(|done| {
                let status = done?;
                let text = out.buffer().to_vec();
                let cut = folders::last_piece(&text);
                if cut > 0 {
                    let empty = BufWriter::with_capacity(folders::PRINTED + 1, io::stdout().lock());
                    let (mut stdout, _) = std::mem::replace(&mut out, empty).into_parts();
                    stdout.write_all(&text[..cut])?;
                    out.write_all(&text[cut..])?;
                }
                Ok(status)
            })
            .or_else(|| folders::run(a, folders::quiet(0), None, &mut out)),
        (_, Some(a)) if fast => files::run(tool, a, c, &mut out),
        _ => None,
    };
    match result {
        Some(r) => finish(tool, r, &mut out),
        None if tool == "batch" => {
            eprintln!(
                "jutils: batch requires UTF-8 arguments, non-terminal output and COMMAND_MODE unset or unix2003"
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

fn finish(tool: &str, result: io::Result<u8>, out: &mut impl Write) -> ExitCode {
    let gone = |e: &io::Error| tool == "rg" && e.kind() == io::ErrorKind::BrokenPipe;
    let done = result.and_then(|status| match out.flush() {
        Err(e) if gone(&e) => Ok(status),
        done => done.map(|()| status),
    });
    match done {
        Ok(n) => ExitCode::from(n),
        // ripgrep only counts the files before the one whose lines nobody read.
        Err(e) if gone(&e) => ExitCode::FAILURE,
        Err(e) => {
            if e.kind() == io::ErrorKind::BrokenPipe {
                eprintln!("{tool}: stdout: Broken pipe");
            } else {
                eprintln!("{tool}: {e}");
            }
            ExitCode::from(if matches!(tool, "grep" | "rg") { 2 } else { 1 })
        }
    }
}

#[cfg(target_os = "macos")]
fn descriptor_grep(opts: &[&str]) -> bool {
    if env::var_os("GREP_OPTIONS").is_some() {
        return false;
    }
    let anchored = |s: &str| {
        let s = s.strip_prefix('^').unwrap_or(s);
        let s = s.strip_suffix('$').unwrap_or(s);
        !s.is_empty() && records::literal(s)
    };
    match opts {
        ["-c", "^" | "$"] | ["-c" | "-cv" | "-vc", "^$" | "." | "^."] => true,
        ["-E" | "-nE" | "-En", expr] if !expr.starts_with('-') => {
            expr.len() <= 8192 && expr.split('|').count() <= 128 && expr.split('|').all(anchored)
        }
        ["-F", "-e", ..] => {
            let (pairs, rest) = opts[1..].as_chunks::<2>();
            rest.is_empty()
                && pairs.len() <= 128
                && pairs
                    .iter()
                    .all(|[flag, s]| *flag == "-e" && !s.is_empty() && !s.contains('\n'))
                && pairs.iter().map(|pair| pair[1].len()).sum::<usize>() <= 8192
        }
        [flags @ .., needle] if !needle.starts_with('-') => {
            records::grep_flag(flags).is_some_and(|flag| {
                flag.contains('F')
                    || records::literal(needle)
                    || (!flag.contains(['i', 'v']) && anchored(needle))
            })
        }
        _ => false,
    }
}

// Only inherited descriptors can delegate a batch stage. Never forward arbitrary
// scripts or options (e.g. sed w, sort -o or a second filename for uniq).
#[cfg(target_os = "macos")]
fn descriptor_stage(tool: &str, args: &[&str]) -> files::Outcome {
    use std::os::unix::fs::FileTypeExt;
    use std::os::unix::process::ExitStatusExt;
    let (&path, opts) = args.split_last()?;
    let mut paths = std::slice::from_ref(&path);
    match (tool, opts) {
        ("cat", [] | ["-n"])
        | ("wc", [] | ["-c" | "-lc" | "-cl" | "-w"])
        | ("sort", [] | ["-r" | "-u"])
        | ("uniq", [] | ["-c"])
        | ("nl", [] | ["-ba"] | ["-b", "a"])
        | ("rev" | "head" | "tail", [])
        | ("sed", ["-n", "$p" | "$="]) => (),
        ("wc", ["-l", ..]) => paths = &args[1..],
        ("grep", _) if descriptor_grep(opts) => {}
        ("awk", ["END {print NR}" | "END { print NR }" | "END{print NR}"])
            if !path.contains('=') => {}
        ("sed", ["-n", scripts @ ..]) if !scripts.is_empty() => {
            let mut budget = 128usize;
            let mut rest = scripts;
            while !rest.is_empty() {
                if scripts.len() > 1 {
                    rest = rest.strip_prefix(&["-e"])?;
                }
                let (script, tail) = rest.split_first()?;
                for range in script.split(';') {
                    budget = budget.checked_sub(1)?;
                    files::sed_range(range)?;
                }
                rest = tail;
            }
        }
        ("sed", [script]) => {
            records::substitution(script)?;
        }
        ("head" | "tail", [short]) => {
            files::number(short.strip_prefix('-')?)?;
        }
        ("head" | "tail", ["-c" | "-n", count]) => {
            files::number(count)?;
        }
        ("cut", flags) => {
            records::cut_input(flags, io::empty(), &mut io::sink())?.ok()?;
        }
        _ => return None,
    }
    let mut descriptor = false;
    for name in paths {
        if name.starts_with(['-', '+']) {
            return None;
        }
        let meta = std::fs::metadata(name).ok()?;
        let devfs = files::on_devfs(&meta)?;
        if !(meta.is_file() || devfs && meta.file_type().is_fifo()) {
            return None;
        }
        descriptor |= devfs;
    }
    if !descriptor {
        return None;
    }
    let dir = if tool == "cat" { "/bin" } else { "/usr/bin" };
    let program = format!("{dir}/{tool}");
    Some(Command::new(program).args(args).status().map(|status| {
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8
    }))
}

/// The fast search of a tree. None leaves the stage to macOS grep.
#[cfg(target_os = "macos")]
fn recursive_stage(tool: &str, args: &[&str], c: bool, out: &mut impl Write) -> files::Outcome {
    use std::os::fd::AsFd;
    if tool != "grep"
        || !tree::recursive(args)
        || !files::standard_mode()
        || (!c && !records::verified_utf8_locale())
    {
        return None;
    }
    let dst = stdout_metadata().ok()?;
    if dst.is_file() || (!c && is_dev_null(&dst)) {
        // The check for free space counts only what this search writes.
        if let Err(e) = out.flush() {
            return Some(Err(e));
        }
        return recursive::redirected(args, !c, io::stdout().as_fd(), out);
    }
    recursive::run(args, out, None, !c)
}

// Each stage answers from its inputs as they are then. Never pass a batch operand to a shell.
fn batch(args: &[&str], c: bool, out: &mut impl Write) -> ExitCode {
    #[cfg(target_os = "macos")]
    let mut later = folders::later(args.split(|s| *s == ":::")).into_iter();
    let mut first = None;
    for (i, stage) in args.split(|s| *s == ":::").enumerate() {
        let Some((tool, argv)) = stage.split_first() else {
            eprintln!("jutils: empty batch stage {}", i + 1);
            return ExitCode::from(2);
        };
        #[cfg(target_os = "macos")]
        if let Some(later) = later.next() {
            held::share(later);
        }
        #[cfg(target_os = "macos")]
        let filtered = *tool != "pipe" && stages::has_filter(stage);
        #[cfg(not(target_os = "macos"))]
        let filtered = false;
        let result = if *tool == "pipe" {
            records::pipeline(argv, c, out)
        } else if filtered {
            None
        } else {
            files::run(tool, argv, c, out)
        };
        #[cfg(target_os = "macos")]
        let result = if filtered {
            stages::run(stage, c, out)
        } else {
            result
                .or_else(|| records::batch_text(tool, argv, out))
                .or_else(|| descriptor_stage(tool, argv))
                .or_else(|| recursive_stage(tool, argv, c, out))
                .or_else(|| {
                    (*tool == "grep" && (c || records::verified_utf8_locale()))
                        .then(|| named::run(std::path::Path::new(""), argv, !c, out))
                        .flatten()
                })
                .or_else(|| match *tool {
                    "rg" => folders::run(argv, true, None, out),
                    "sed" => sed::or_ranges(None, argv, c, out),
                    _ => None,
                })
                .or_else(|| native_read::run(tool, argv, out))
                .or_else(|| stages::run(stage, c, out))
        };
        let Some(status) = result else {
            #[cfg(target_os = "macos")]
            let why = stages::refusal(stage);
            #[cfg(not(target_os = "macos"))]
            let why = "run this command separately";
            eprintln!("jutils: batch stage {} ({tool}) unavailable: {why}", i + 1);
            first.get_or_insert(ExitCode::from(2));
            continue;
        };
        let code = finish(tool, status, out);
        if code != ExitCode::SUCCESS {
            // The output itself is broken, more stages cannot help.
            if out.flush().is_err() {
                return code;
            }
            // A single stage keeps the exact stderr of its tool.
            if args.contains(&":::") {
                eprintln!("jutils: batch stage {} ({tool}) returned non-zero", i + 1);
            }
            first.get_or_insert(code);
        }
    }
    first.unwrap_or(ExitCode::SUCCESS)
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_grep_orders_slices_and_matches_bsd_binary_rules() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    use std::{fs, os::unix::fs::symlink};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let sub = root.join("sub");
    fs::create_dir(&sub).unwrap();
    // Cross the reader threshold and put matches on both sides of directory boundaries.
    for i in 0..65 {
        fs::write(sub.join(format!("{i}.ts")), b"miss\nhit\xff\nhit").unwrap();
    }
    fs::write(root.join("binary"), b"hit\0").unwrap();
    let mut late = vec![b'x'; 32768];
    late.extend_from_slice(b"\0hit\r\n");
    fs::write(root.join("late.ts"), late).unwrap();
    symlink("sub", root.join("alias")).unwrap();
    let file = root.join("late.ts");
    for (target, mut args) in [
        (&file, vec!["-rnF", "hit"]),
        (&root, vec!["-rnF", "hit"]),
        (&root, vec!["-rn", "--include=*.ts", "hit"]),
        (&root, vec!["-rlF", "hit"]),
        (&root, vec!["-r", "absent"]),
    ] {
        args.push(target.to_str().unwrap());
        let expected = Command::new("/usr/bin/grep")
            .args(&args)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let mut out = Vec::new();
        let status = grep_or_native(&args, true, false, &mut out)
            .unwrap()
            .unwrap();
        assert_eq!(Some(i32::from(status)), expected.status.code());
        assert!(expected.stderr.is_empty());
        assert_eq!(out, expected.stdout);
    }
}

/// Without that each search of a batch opens all files of the folder once more.
#[cfg(target_os = "macos")]
#[test]
fn a_batch_keeps_the_files_of_a_folder_that_it_searches_twice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let files = ["a", "b", "c"].map(|name| root.join(name));
    for file in &files {
        std::fs::write(file, "one\n").unwrap();
    }
    let path = root.to_str().unwrap();
    let kept = |args: &[&str]| {
        assert_eq!(batch(args, true, &mut Vec::new()), ExitCode::SUCCESS);
        let held = held::held();
        let known = |file: &&std::path::PathBuf| {
            let held = held.as_ref()?;
            held.file(file.as_os_str().as_encoded_bytes())
        };
        files.iter().filter(|file| known(file).is_some()).count()
    };
    let twice = ["rg", "one", path, ":::", "rg", "-c", "one", path];
    assert_eq!((kept(&twice[..3]), kept(&twice)), (0, 3));
    // Nobody reads after the last search, and names alone need no file.
    let names = ["rg", "--files", path, ":::", "rg", "one", path];
    held::forget();
    assert_eq!(kept(&names), 0);
}

/// Each recursive grep of a batch opened all files of its folders once more.
#[cfg(target_os = "macos")]
#[test]
fn a_batch_greps_again_only_what_has_changed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in ["a", "b", "changes"] {
        std::fs::write(root.join(name), "disk 1\n").unwrap();
    }
    // rg reads only the start of this one.
    let long = ["\0\n", &"x\n".repeat(40_000), "disk 1\n"].concat();
    std::fs::write(root.join("long"), long).unwrap();
    let path = root.to_str().unwrap();
    let args = ["-e", "disk", "-e", "memory", path];
    let rows = |tool: &str| {
        let mut out = Vec::new();
        let code = match tool {
            "rg" => folders::run(&args, true, None, &mut out),
            _ => recursive::run(&[&["-r"][..], &args].concat(), &mut out, None, false),
        };
        assert_eq!(code.unwrap().unwrap(), 0);
        let text = String::from_utf8(out)
            .unwrap()
            .replace(&format!("{path}/"), "");
        let mut rows: Vec<_> = text.lines().map(str::to_owned).collect();
        rows.sort();
        rows.join(", ")
    };
    held::fresh();
    assert_eq!(rows("rg"), "a:disk 1, b:disk 1, changes:disk 1");
    let want = "Binary file long matches, a:disk 1, b:disk 1, changes:disk 9";
    assert_eq!(rows("grep"), want);
    std::fs::remove_file(root.join("long")).unwrap();
    held::mark();
    std::fs::write(root.join("b"), "disk 2\n").unwrap();
    let want = "a:memory, b:disk 2, changes:disk 9";
    assert_eq!([rows("grep"), rows("rg")], [want, want]);
    held::fresh();
    assert_eq!(rows("grep"), "a:disk 1, b:disk 2, changes:disk 9");
    std::fs::write(root.join("changes"), "disk 1\n").unwrap();
    assert_eq!(rows("grep"), "a:disk 1, b:disk 2, changes:disk 1");
    assert_eq!(rows("grep"), "a:disk 1, b:disk 2, changes:disk 9");
}

#[cfg(all(test, target_os = "macos"))]
static RECURSIVE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(target_os = "macos")]
#[test]
fn recursive_prefix_skips_midline_hits_without_losing_line_numbers() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("a");
    std::fs::write(&file, "πhit\nhit1\nno hit\n^hit\nhit2").unwrap();
    for utf8 in [false, true] {
        let mut out = Vec::new();
        let args = ["-rn", "^hit", root.to_str().unwrap()];
        let result = recursive::run(&args, &mut out, None, utf8)
            .unwrap()
            .unwrap();
        assert_eq!(result, 0);
        let path = file.display();
        assert_eq!(out, format!("{path}:2:hit1\n{path}:5:hit2\n").as_bytes());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_contention_leaves_one_reader_without_waiting() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    for i in 0..200 {
        std::fs::write(dir.path().join(i.to_string()), "hit\n").unwrap();
    }
    let args = ["-rnF", "hit", dir.path().to_str().unwrap()];
    let search = || {
        let mut out = Vec::new();
        let code = grep_or_native(&args, true, false, &mut out)
            .unwrap()
            .unwrap();
        (code, out)
    };
    let lock = std::fs::File::open(env::current_exe().unwrap()).unwrap();
    lock.lock().unwrap();
    let busy = search();
    // Closing is not enough while another test forks with a copy of the descriptor.
    lock.unlock().unwrap();
    assert_eq!(busy.1.len(), search().1.len());
    assert_eq!(busy, search());
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_patterns_and_filters_run_here_like_bsd_grep() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // Over the size up to which a file comes with one read.
    let large = "line \u{e9} with enough words for few lines in a big file\n".repeat(1200);
    let hit = format!("{large}foo at the end\n");
    for (name, data) in [
        (
            "src/main.ts",
            b"import \"./main.css\"\nfoo(1)\n\nend".as_slice(),
        ),
        ("src/a.test.ts", b"Foo bar\nfoo_bar\n  foo\n"),
        ("src/node_modules/x.ts", b"foo(2)\nmain.css\n"),
        ("lib/b.py", b"def foo():\n\tx = 9$\nmainXcss\n"),
        ("lib/image", b"\0foo end\n"),
        ("lib/latin", b"caf\xe9 foo\nfoo caf\xe9\n\xe9\n"),
        (
            "lib/word",
            "caf\u{e9}\n\u{e9}foo\nfo\u{e9}o\n\u{20ac}\nfoo \u{212a}\n".as_bytes(),
        ),
        ("lib/large", large.as_bytes()),
        ("lib/hit", hit.as_bytes()),
        ("one.md", b"foo\nbar|foo\n"),
        // A NUL behind the first 32 KiB does not make a file binary.
        (
            "lib/late",
            &[&b"a b\n".repeat(9000)[..], b"foo\0foo\n"].concat(),
        ),
    ] {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    // Compiled files, such as those of Python, must not start a program each.
    let dir2 = tempfile::tempdir().unwrap();
    let caches = dir2.path().canonicalize().unwrap();
    let (cache, linked) = (caches.join("real/pyc"), caches.join("link/pyc"));
    std::fs::create_dir_all(&cache).unwrap();
    std::os::unix::fs::symlink("real", caches.join("link")).unwrap();
    for i in 0..60_usize {
        let part = |n: usize| [&b"foo"[..], b" ", b"\xe9", b"\n", b"_", b"\xc3\xa9", b"FOO"][n % 7];
        let mut data = vec![0, b'\n'];
        data.extend((0..6).flat_map(|n| part(i * 31 / (n + 1) + n)));
        if i == 7 {
            data.extend(large.as_bytes());
            data.extend(b"\xe9foo\xe9\n");
        }
        std::fs::write(cache.join(format!("{i}.pyc")), data).unwrap();
    }
    let root = root.to_str().unwrap();
    let (src, lib, one) = (
        format!("{root}/src"),
        format!("{root}/lib"),
        format!("{root}/one.md"),
    );
    for (line, utf8) in [
        "-rnE main\\.css|base\\.css SRC LIB",
        "-rnE main.css --include=*.ts --include=*.py ROOT",
        "-rnE foo\\( SRC --exclude-dir=node_modules",
        "-rn foo\\|9\\$ ROOT",
        "-rnE \\bfoo\\b ROOT",
        "-rlE ^(import|def)[[:space:]] ROOT",
        "-rhE end$|^$ ROOT",
        "-rniF foo SRC LIB ONE",
        "-rnx foo ROOT",
        "-rInE foo ROOT",
        "-n foo -r --exclude=*.test.ts SRC ONE",
        "-rl foo --exclude=a.* --include=*.ts SRC",
        "-rnF -e foo( -e bar| ROOT",
        "-RnE zzz+ ROOT",
        "-rnE foo ONE --include=*.md",
        "-rn foo ROOT",
        "-rn import SRC LIB",
        "-rnE f.o|caf.$ ROOT",
        "-rnE ^.$ SRC ONE",
        "-rnE ^[^o]+$ SRC",
        "-rn foo[[:alpha:]] ROOT",
        "-rni foo ROOT",
        "-rn foo CACHE",
        "-rnE \\bfoo\\b CACHE",
        "-rnE ^.foo[^a]*$ CACHE",
        "-rlni FOO.$ CACHE",
        "-rnI foo CACHE",
        "-rn foo LINKED",
        "-rnF foo LINKED/3.pyc LINKED CACHE",
        "-rnE fo+|bar LINKED/",
        "-rn -A2 foo ROOT",
        "-rnE -B1 -A1 end|import ROOT",
        "-rC2 foo\\|bar SRC LIB ONE",
        "-rhn -C 1 foo ROOT",
        "-rA0 foo ROOT",
        "-rlA3 foo ROOT",
        "-rn -A1 foo CACHE",
        "-rnI -C1 -B0 foo ROOT CACHE",
        "-rniE -A3 -A1 foo ROOT",
        "-rn -A1 zzz ROOT",
        "-rn -B2 foo ONE LIB/large LIB/hit SRC",
    ]
    .iter()
    .flat_map(|line| [(line, false), (line, true)])
    {
        let words = line
            .replace("SRC", &src)
            .replace("LIB", &lib)
            .replace("ONE", &one)
            .replace("CACHE", cache.to_str().unwrap())
            .replace("LINKED", linked.to_str().unwrap())
            .replace("ROOT", root);
        let args: Vec<_> = words.split(' ').collect();
        let want = Command::new("/usr/bin/grep")
            .args(&args)
            .env("LC_ALL", if utf8 { "en_US.UTF-8" } else { "C" })
            .output()
            .unwrap();
        let mut out = Vec::new();
        let code = recursive::run(&args, &mut out, None, utf8)
            .unwrap_or_else(|| panic!("{line} {utf8} went to native grep"))
            .unwrap();
        assert_eq!(
            (Some(i32::from(code)), String::from_utf8_lossy(&out)),
            (want.status.code(), String::from_utf8_lossy(&want.stdout)),
            "{line} {utf8}"
        );
        assert!(want.stderr.is_empty(), "{line}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_output_precedes_the_end_of_the_read_window() {
    struct Observe {
        last: std::path::PathBuf,
        bytes: Vec<u8>,
    }
    impl Write for Observe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.bytes.is_empty() {
                std::fs::write(&self.last, b"hit late\n")?;
            }
            self.bytes.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for i in 0..crowd::WINDOW + 2 {
        std::fs::File::create(root.join(i.to_string())).unwrap();
    }
    let mut entries = std::fs::read_dir(&root).unwrap();
    let first = entries.next().unwrap().unwrap().path();
    let last = entries.last().unwrap().unwrap().path();
    // Like macOS grep it keeps less than one block.
    std::fs::write(&first, "hit first\n".repeat(500)).unwrap();
    let rows = (1..=500).map(|i| format!("{}:{i}:hit first\n", first.display()));
    let want = rows.collect::<String>() + &format!("{}:1:hit late\n", last.display());
    for c in [true, false] {
        std::fs::write(&last, b"").unwrap();
        let mut out = Observe {
            last: last.clone(),
            bytes: Vec::new(),
        };
        let args = ["-rnF", "hit", root.to_str().unwrap()];
        assert_eq!(
            grep_or_native(&args, c, false, &mut out).unwrap().unwrap(),
            0
        );
        assert!(out.bytes == want.as_bytes(), "C locale: {c}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_redirect_checks_the_open_file_before_emitting_a_prefix() {
    use std::{fs, os::fd::AsFd};
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    let first = tree.join("first");
    fs::write(&first, b"hit\n").unwrap();
    let dst = root.join("out");
    let file = fs::File::create(&dst).unwrap();
    let args = ["-rnF", "hit", tree.to_str().unwrap()];
    let mut bytes = Vec::new();
    let run = |out: &mut Vec<u8>| recursive::redirected(&args, false, file.as_fd(), out);
    assert_eq!(run(&mut bytes).unwrap().unwrap(), 0);
    assert_eq!(bytes, format!("{}:1:hit\n", first.display()).as_bytes());
    bytes.clear();
    let null = fs::File::options().write(true).open("/dev/null").unwrap();
    let status = recursive::redirected(&args, true, null.as_fd(), &mut bytes);
    assert_eq!(status.unwrap().unwrap(), 0);
    assert!(bytes.is_empty());
    fs::hard_link(&dst, tree.join("alias")).unwrap();
    assert!(run(&mut bytes).is_none());
    assert!(bytes.is_empty());
    fs::remove_file(tree.join("alias")).unwrap();
    fs::rename(&dst, tree.join("destination")).unwrap();
    assert!(run(&mut bytes).is_none());
    assert!(bytes.is_empty());
}
#[cfg(target_os = "macos")]
#[test]
fn recursive_search_keeps_large_results_and_binary_neighbors_fast() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // One file with far more than BUFSIZ of hits, and more paths than the read window.
    for i in 0..200 {
        std::fs::write(root.join(format!("f{i}")), "hit é\n").unwrap();
    }
    std::fs::write(root.join("a"), "hit é\n".repeat(400)).unwrap();
    std::fs::write(root.join("absent"), b"\0\xff").unwrap();
    std::fs::write(root.join("binary"), b"hit\0\n").unwrap();
    std::fs::write(root.join("large"), "x\n".repeat(2 << 20)).unwrap();
    let args = ["-rnF", "hit", root.to_str().unwrap()];
    let want = std::process::Command::new("/usr/bin/grep")
        .args(args)
        .env("LC_ALL", "en_US.UTF-8")
        .output()
        .unwrap();
    for c in [true, false] {
        let mut out = Vec::new();
        assert_eq!(
            grep_or_native(&args, c, false, &mut out).unwrap().unwrap(),
            0
        );
        assert!(out == want.stdout, "C locale: {c}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn recursive_fixed_text_validates_before_reporting_a_hit() {
    let _guard = RECURSIVE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("text");
    let file = path.to_str().unwrap();
    let mut out = Vec::new();
    std::fs::write(&path, "文\nhit café").unwrap();
    let args = ["-rnF", "hit", file];
    assert_eq!(
        grep_or_native(&args, false, false, &mut out)
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(out, format!("{file}:2:hit café\n").as_bytes());
    for text in [
        &b"hit\n\0"[..],
        b"hit\n\xff",
        b"hit \xff\n",
        b"\xc3hit\nhit\n",
        &[&b"y\n".repeat(20_000)[..], b"\0hit\nhit"].concat(),
    ] {
        std::fs::write(&path, text).unwrap();
        out.clear();
        let want = std::process::Command::new("/usr/bin/grep")
            .args(args)
            .env("LC_ALL", "en_US.UTF-8")
            .output()
            .unwrap();
        let code = grep_or_native(&args, false, false, &mut out)
            .unwrap()
            .unwrap();
        assert_eq!(
            (Some(i32::from(code)), &out),
            (want.status.code(), &want.stdout)
        );
    }
}
