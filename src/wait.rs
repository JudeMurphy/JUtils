//! Register before checking the predicate. Recheck on vnode events, including rotation.
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

struct Queue(OwnedFd);
impl Queue {
    fn new() -> io::Result<Self> {
        // SAFETY: kqueue returns a fresh descriptor on success.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
    fn watch(&self, id: usize, filter: i16, fflags: u32) -> io::Result<()> {
        let change = libc::kevent {
            ident: id,
            filter,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one initialized change and no returned events.
        if unsafe {
            libc::kevent(
                self.0.as_raw_fd(),
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn file(&self, f: &File) -> io::Result<()> {
        self.watch(
            f.as_raw_fd() as usize,
            libc::EVFILT_VNODE,
            libc::NOTE_WRITE
                | libc::NOTE_EXTEND
                | libc::NOTE_RENAME
                | libc::NOTE_DELETE
                | libc::NOTE_REVOKE
                | libc::NOTE_ATTRIB,
        )
    }
    fn event(&self, deadline: Instant) -> io::Result<bool> {
        loop {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Ok(false);
            };
            let timeout = libc::timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            };
            let mut ev = std::mem::MaybeUninit::uninit();
            // SAFETY: one writable event slot and a valid timeout.
            let n = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    ev.as_mut_ptr(),
                    1,
                    &timeout,
                )
            };
            if n >= 0 {
                return Ok(n == 1);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }
}
fn existing_parent(path: &Path) -> io::Result<File> {
    for p in path.ancestors().skip(1) {
        match File::open(if p.as_os_str().is_empty() {
            Path::new(".")
        } else {
            p
        }) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            r => return r,
        }
    }
    Err(io::Error::other("missing parent"))
}
fn watch_file(path: &Path, needle: Option<&[u8]>, deadline: Instant) -> io::Result<bool> {
    loop {
        let q = Queue::new()?;
        let dir = existing_parent(path)?;
        q.file(&dir)?;
        let parent = existing_parent(path)?.metadata()?;
        let watched = dir.metadata()?;
        if (parent.dev(), parent.ino()) != (watched.dev(), watched.ino()) {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            continue;
        }
        if needle.is_none() {
            match path.metadata() {
                Ok(_) => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
            if !q.event(deadline)? {
                return Ok(false);
            }
            continue;
        }
        let mut f = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY)
            .open(path)
        {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !q.event(deadline)? {
                    return Ok(false);
                }
                continue;
            }
            res => res?,
        };
        if !f.metadata()?.is_file() {
            return Err(io::Error::other("expected regular text file"));
        }
        q.file(&f)?;
        let m = f.metadata()?;
        // Vnode events give no write offset, even when the file grew.
        let term = needle.unwrap();
        let mut offset = 0;
        let finder = memchr::memmem::Finder::new(term);
        let mut buffer = vec![0u8; 65536 + term.len()];
        let mut kept = 0;
        while offset < m.len() {
            let len = (m.len() - offset).min(65536) as usize;
            let n = f.read(&mut buffer[kept..kept + len])?;
            if n == 0 {
                break;
            }
            offset += n as u64;
            let size = kept + n;
            if finder.find(&buffer[..size]).is_some() {
                return Ok(true);
            }
            kept = size.min(term.len() - 1);
            buffer.copy_within(size - kept..size, 0);
            if Instant::now() >= deadline && offset < m.len() {
                return Ok(false);
            }
        }
        if !q.event(deadline)? {
            return Ok(false);
        }
    }
}
const HELP: &str = "jutils wait [--timeout MS] [--tail N] file PATH | text PATH TEXT | pid PID (default 30000 ms, exit 0 ready, 124 timeout, 2 error; --tail prints the last N lines of PATH in both cases)";
fn run(args: &[OsString]) -> io::Result<bool> {
    let usage = || io::Error::other(HELP);
    let (mut ms, mut tail, mut args) = (30000u64, 0u64, args);
    while let [opt, n, rest @ ..] = args
        && (opt == "--timeout" || opt == "--tail")
    {
        let n = n.to_str().and_then(|s| s.parse().ok()).ok_or_else(usage)?;
        if opt == "--timeout" {
            ms = n
        } else if (1..=1000).contains(&n) {
            tail = n
        } else {
            return Err(usage());
        }
        args = rest;
    }
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(ms))
        .ok_or_else(usage)?;
    if tail > 0 && !matches!(args, [m, ..] if m == "file" || m == "text") {
        return Err(usage());
    }
    let ready = match args {
        [m] if m == "--help" => {
            let _ = writeln!(io::stdout(), "{HELP}");
            Ok(true)
        }
        [m, p] if m == "file" => watch_file(Path::new(p), None, deadline),
        [m, p, t] if m == "text" && !t.is_empty() => {
            watch_file(Path::new(p), Some(t.as_encoded_bytes()), deadline)
        }
        [m, p] if m == "pid" => {
            let pid = p
                .to_str()
                .and_then(|s| s.parse::<i32>().ok())
                .filter(|n| *n > 0)
                .ok_or_else(usage)?;
            let q = Queue::new()?;
            match q.watch(pid as usize, libc::EVFILT_PROC, libc::NOTE_EXIT) {
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(true),
                Err(e) => Err(e),
                Ok(()) => q.event(deadline),
            }
        }
        _ => Err(usage()),
    }?;
    // On a timeout the end of the log says how far the job got.
    if tail > 0 && Path::new(&args[1]).metadata().is_ok_and(|m| m.is_file()) {
        let status = std::process::Command::new("/usr/bin/tail")
            .args(["-n", &tail.to_string(), "--"])
            .arg(&args[1])
            .stdin(std::process::Stdio::null())
            .status()?;
        // A reader that left early does not change what the wait found.
        use std::os::unix::process::ExitStatusExt;
        if !status.success() && status.signal() != Some(libc::SIGPIPE) {
            return Err(io::Error::other(format!("tail {status}")));
        }
    }
    Ok(ready)
}
pub fn command(args: &[OsString]) -> ExitCode {
    match run(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(124),
        Err(e) => {
            eprintln!("jutils wait: {e}");
            ExitCode::from(2)
        }
    }
}
