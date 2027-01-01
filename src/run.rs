//! Run one command, keep its whole output in a log and answer with what matters.
use jcore::failures;
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::ExitStatusExt,
    },
    path::PathBuf,
    process::{Command, ExitCode},
    sync::atomic::{AtomicI32, Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "expected run [--log NEW_FILE] COMMAND [ARG ...]";
/// Output up to this size is shown whole.
const SHORT: u64 = 6000;
/// Lines of the failure report and of the end of the log.
const REPORT: usize = 200;
const TAIL: usize = 20;
const WIDTH: usize = 400;

static CHILD: AtomicI32 = AtomicI32::new(0);
static CAUGHT: AtomicI32 = AtomicI32::new(0);

/// A stopped run also stops its command, which this process started and still holds.
/// A terminal sends Ctrl-C to the command itself, a second one would cut off its cleanup.
extern "C" fn forward(signal: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    if !info.is_null() && unsafe { (*info).si_pid } == 0 {
        return;
    }
    CAUGHT.store(signal, Ordering::SeqCst);
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 {
        unsafe { libc::kill(pid, signal) };
    }
}

fn log(path: Option<&OsString>) -> io::Result<(PathBuf, File)> {
    let path = match path {
        Some(p) => std::path::absolute(p)?,
        None => {
            let dir = env::temp_dir().join("jutils-run");
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            dir.join(format!("{}-{}.log", now.as_millis(), std::process::id()))
        }
    };
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    Ok((path, file))
}

/// The last lines, each cut to a readable width.
fn tail(file: &mut File, size: u64) -> io::Result<String> {
    file.seek(SeekFrom::Start(size.saturating_sub(64 * 1024)))?;
    let mut data = Vec::new();
    file.take(64 * 1024).read_to_end(&mut data)?;
    let text = String::from_utf8_lossy(&data);
    let lines: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out = String::new();
    for line in &lines[lines.len().saturating_sub(TAIL)..] {
        out.extend(line.chars().take(WIDTH));
        out.push('\n');
    }
    Ok(out)
}

fn run(args: &[OsString], out: &mut impl Write) -> io::Result<u8> {
    let (path, args) = match args {
        [flag, path, rest @ ..] if flag == "--log" => (Some(path), rest),
        _ => (None, args),
    };
    let args = match args {
        [dashes, rest @ ..] if dashes == "--" => rest,
        _ => args,
    };
    let [program, rest @ ..] = args else {
        return Err(io::Error::other(USAGE));
    };
    if program.as_encoded_bytes().starts_with(b"-") {
        return Err(io::Error::other(USAGE));
    }
    let (path, mut file) = log(path)?;
    // Shown first, so a run that moves to the background can be followed.
    let _ = writeln!(out, "log {}", path.display()).and_then(|()| out.flush());
    let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
    action.sa_sigaction = forward as *const () as libc::sighandler_t;
    action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // A caller such as nohup that ignores a signal keeps it ignored.
        unsafe {
            let mut old = std::mem::zeroed::<libc::sigaction>();
            libc::sigaction(signal, &action, &mut old);
            if old.sa_sigaction == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
    let start = Instant::now();
    let mut command = Command::new(program);
    command
        .args(rest)
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?);
    let (code, why) = match command.spawn() {
        Err(e) => {
            let _ = writeln!(file, "{}: {e}", program.display());
            let missing = e.kind() == io::ErrorKind::NotFound;
            (if missing { 127 } else { 126 }, String::new())
        }
        Ok(mut child) => {
            CHILD.store(child.id() as i32, Ordering::SeqCst);
            // The signal can have come before the number was stored.
            let early = CAUGHT.load(Ordering::SeqCst);
            if early != 0 {
                unsafe { libc::kill(child.id() as i32, early) };
            }
            // Forget the number while it still belongs to the child, then collect it.
            let flags = libc::WEXITED | libc::WNOWAIT;
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            while unsafe { libc::waitid(libc::P_PID, child.id(), &mut info, flags) } == -1
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
            CHILD.store(0, Ordering::SeqCst);
            let status = child.wait()?;
            match (status.code(), status.signal()) {
                (Some(code), _) => (code as u8, String::new()),
                (None, signal) => {
                    let n = signal.unwrap_or(0);
                    (128 + n as u8, format!(" (signal {n})"))
                }
            }
        }
    };
    let took = start.elapsed().as_secs_f64();
    // From here on nothing may hide the exit code, not even a full disk.
    let size = file.metadata().map_or(0, |m| m.len());
    let mut text =
        answer(&path, &mut file, size).unwrap_or_else(|e| format!("log unreadable: {e}\n"));
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    // The end mark lets `jutils wait text LOG` see that the run is over.
    if let Err(e) = writeln!(file, "\njutils run: exit {code}{why}") {
        text.push_str(&format!("log incomplete: {e}\n"));
    }
    // The command has finished. A reader that left early must not change its status.
    let _ = writeln!(
        out,
        "{text}exit {code}{why}, {took:.1} s, {size} bytes in log"
    )
    .and_then(|()| out.flush());
    Ok(code)
}

fn answer(path: &std::path::Path, file: &mut File, size: u64) -> io::Result<String> {
    let mut text = String::new();
    if size <= SHORT {
        file.rewind()?;
        let mut data = Vec::new();
        file.take(SHORT).read_to_end(&mut data)?;
        text = String::from_utf8_lossy(&data).into_owned();
    } else {
        if let Some(report) = path.to_str().and_then(|p| failures::command(p).ok()) {
            for line in report.lines().take(REPORT) {
                text.extend(line.chars().take(WIDTH));
                text.push('\n');
            }
            let more = report.lines().count().saturating_sub(REPORT);
            if more > 0 {
                text.push_str(&format!(
                    "... {more} more report lines: jutils failures LOG\n"
                ));
            }
        }
        // Always shown: the report can miss a runner that was stopped.
        text.push_str("last lines:\n");
        text.push_str(&tail(file, size)?);
    }
    Ok(text)
}

pub fn command(args: &[OsString]) -> ExitCode {
    match run(args, &mut io::stdout().lock()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("jutils run: {e}");
            ExitCode::from(2)
        }
    }
}
