//! Remember inherited closures before Rust reserves missing standard fds with /dev/null.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "start.rs"]
mod start;

#[cfg(target_os = "macos")]
use std::ffi::c_char;
use std::sync::atomic::{AtomicU8, Ordering};

static CLOSED: AtomicU8 = AtomicU8::new(0);

#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static CAPTURE: extern "C" fn(i32, *const *const c_char, *const *const c_char) = {
    extern "C" fn capture(_: i32, _: *const *const c_char, _env: *const *const c_char) {
        // SAFETY: the loader gives the environment to every initializer.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            start::find_functions(_env)
        };
        let mut mask = 0;
        for fd in 0..=2 {
            // SAFETY: F_GETFD probes an integer descriptor without changing it.
            if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
                mask |= 1 << fd;
            }
        }
        CLOSED.store(mask, Ordering::Relaxed);
    }
    capture
};

/// The host must propagate each closure when launching external programs.
pub fn inherited_closed(fd: i32) -> bool {
    (0..=2).contains(&fd) && CLOSED.load(Ordering::Relaxed) & (1 << fd) != 0
}

/// Delegate nonblocking or inaccessible output so the utility reports its own errors.
pub fn writable(fd: i32) -> bool {
    // SAFETY: F_GETFL only reads the file status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    flags >= 0 && flags & libc::O_ACCMODE != libc::O_RDONLY && flags & libc::O_NONBLOCK == 0
}
