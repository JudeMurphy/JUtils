//! Drain stdout and stderr on one thread. A descendant can inherit either pipe.
use std::{
    io::{self, Read},
    os::fd::AsRawFd,
    process::{Child, Output},
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

fn drain(child: &mut Child, deadline: Instant) -> io::Result<Output> {
    let timeout = || io::Error::new(io::ErrorKind::TimedOut, "child process timed out");
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(timeout)
    };
    let pipe = |fd: Option<i32>| libc::pollfd {
        fd: fd.unwrap_or(-1),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut pipes = [
        pipe(child.stdout.as_ref().map(AsRawFd::as_raw_fd)),
        pipe(child.stderr.as_ref().map(AsRawFd::as_raw_fd)),
    ];
    let mut stdout = vec![];
    let mut stderr = vec![];
    let mut buf = [0u8; 32768];
    while pipes.iter().any(|p| p.fd >= 0) {
        let ms = remaining()?.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: each live descriptor belongs to child and the two entries are writable.
        if unsafe { libc::poll(pipes.as_mut_ptr(), 2, ms) } < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        for (index, p) in pipes.iter_mut().enumerate() {
            if p.revents == 0 {
                continue;
            }
            let (read, bytes) = if index == 0 {
                (child.stdout.as_mut().unwrap().read(&mut buf), &mut stdout)
            } else {
                (child.stderr.as_mut().unwrap().read(&mut buf), &mut stderr)
            };
            match read {
                Ok(0) => p.fd = -1,
                Ok(n) => bytes.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
    let status = match child.try_wait()? {
        Some(status) => status,
        None => child.wait_timeout(remaining()?)?.ok_or_else(timeout)?,
    };
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

// Callers spawn each checked command with process_group(0).
pub fn capture(mut child: Child, seconds: u64) -> io::Result<Output> {
    let result = drain(&mut child, Instant::now() + Duration::from_secs(seconds));
    if result.is_err() {
        // SAFETY: this unreaped child's PID identifies only its private process group.
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        let _ = child.kill();
        child.wait()?;
    }
    result
}

#[test]
fn inherited_output_has_a_deadline() {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    let child = Command::new("/bin/sh")
        .args(["-c", "/bin/sleep 10 & exit 0"])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    assert_eq!(
        capture(child, 1).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(start.elapsed() < Duration::from_secs(5));
}
