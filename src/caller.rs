//! What a program does for the one who called it: it writes there and starts others in its place.
use std::ffi::OsStr;
#[cfg(target_os = "macos")]
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Writes like Git. False after an error. A closed pipe ends the program from now on as it ends
/// Git, which lifts a block of the signal too.
#[cfg(target_os = "macos")]
pub(crate) fn written(answer: &[u8]) -> bool {
    // SAFETY: any thread may call both, and there is no handler.
    unsafe {
        let pipe = 1 << (libc::SIGPIPE - 1);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &pipe, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_DFL)
    };
    let mut out = io::stdout();
    let done = out.write_all(answer).and_then(|()| out.flush());
    if let Err(failed) = &done {
        let closed = failed.kind() == io::ErrorKind::BrokenPipe;
        // Beside other threads the signal can come later than the error, unless there is none.
        // SAFETY: fcntl reads a flag of the pipe, and raise has no conditions.
        unsafe {
            if closed && libc::fcntl(1, libc::F_GETNOSIGPIPE) == 0 {
                libc::raise(libc::SIGPIPE);
            }
        }
        eprintln!("fatal: write failure on standard output: {failed}");
    }
    done.is_ok()
}

/// Whether nobody reads the answer any more.
#[cfg(target_os = "macos")]
pub(crate) fn unread() -> bool {
    let mut out = libc::pollfd {
        fd: 1,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: poll gets one valid entry.
    unsafe { libc::poll(&mut out, 1, 0) > 0 && out.revents & libc::POLLHUP != 0 }
}

pub(crate) fn command(program: &OsStr, args: &[impl AsRef<OsStr>]) -> Command {
    let mut command = Command::new(program);
    command
        .arg0(std::path::Path::new(program).file_name().unwrap_or(program))
        .args(args);
    command
}
