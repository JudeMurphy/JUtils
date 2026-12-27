fn main() {
    println!(
        "cargo:rustc-link-search=native={}/..",
        std::env::current_dir().unwrap().display()
    );
}
