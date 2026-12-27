fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-dead_strip_dylibs,-fixup_chains");
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libjcore.dylib");
    }
}
