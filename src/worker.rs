// Resolve imports before Rust starts, only in the executable. JCore can load in a running host.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod start;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static INIT: extern "C" fn() = {
    extern "C" fn init() {
        start::find_functions();
    }
    init
};

fn main() -> std::process::ExitCode {
    jcore::worker()
}
