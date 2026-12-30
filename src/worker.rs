// Resolve imports before Rust starts, only in the executable. JCore can load in a running host.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod start;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::ffi::c_char;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static INIT: extern "C" fn(i32, *const *const c_char, *const *const c_char) = {
    extern "C" fn init(_: i32, _: *const *const c_char, env: *const *const c_char) {
        // SAFETY: the loader gives the environment to every initializer.
        unsafe { start::find_functions(env) };
    }
    init
};

fn main() -> std::process::ExitCode {
    jcore::worker()
}
