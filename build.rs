use std::{env, fmt::Write, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed={}", file!());
    let known = Path::new(&env::var_os("OUT_DIR").unwrap()).join("known.rs");
    fs::write(known, known_functions()).unwrap();
    // The crate in reads/ shares this script and has no programs.
    if env::var("CARGO_PKG_NAME").as_deref() == Ok("jutils")
        && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,-dead_strip_dylibs");
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libjcore.dylib");
    }
}

/// For src/start.rs: the id of the shared cache of this macOS, and how far each function is from
/// its start. The same id means the same bytes, so the distance holds on every Mac with it.
fn known_functions() -> String {
    let start = ["src/start.rs", "../src/start.rs"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .unwrap();
    println!("cargo:rerun-if-changed={start}");
    // An update of macOS brings another cache.
    println!("cargo:rerun-if-changed=/System/Library/CoreServices/SystemVersion.plist");
    let text = fs::read_to_string(start).unwrap();
    let list = text.split_once("\njumps! {\n").unwrap().1;
    let list = list.split_once("\n}\n").unwrap().0;
    let (id, places) = shared_cache();
    let mut out = format!("const CACHE: u128 = {id};\nglobal_asm!(\"");
    for name in list.split('"').skip(1).step_by(2) {
        if !name.starts_with('/') {
            write!(out, ".set Lknown.{name}, {}\\n", places(name)).unwrap();
        }
    }
    out + "\");\n"
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn shared_cache() -> (u128, impl Fn(&str) -> usize) {
    use std::ffi::{CString, c_char, c_void};
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn _dyld_get_shared_cache_uuid(id: *mut u128) -> bool;
        fn _dyld_get_shared_cache_range(size: *mut usize) -> usize;
    }
    let (mut id, mut size) = (0, 0);
    // SAFETY: both only write to the variable that they get.
    let start = unsafe {
        if !_dyld_get_shared_cache_uuid(&mut id) {
            id = 0;
        }
        _dyld_get_shared_cache_range(&mut size)
    };
    let place = move |name: &str| {
        let name = CString::new(name).unwrap();
        // SAFETY: -2 is RTLD_DEFAULT, and the name ends in NUL.
        let at = unsafe { dlsym(-2_isize as *mut c_void, name.as_ptr()) } as usize;
        // Zero for a function that is somewhere else or missing: the program asks the loader.
        at.checked_sub(start).filter(|&n| n < size).unwrap_or(0)
    };
    (id, place)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn shared_cache() -> (u128, impl Fn(&str) -> usize) {
    (0, |_: &str| 0)
}
