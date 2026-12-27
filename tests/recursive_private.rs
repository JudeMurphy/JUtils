#![cfg(target_os = "macos")]
use std::{fs, process::Command};

#[test]
fn native_recursive_search_keeps_private_matches_out() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/public.txt"), "needle12\n").unwrap();
    // The fixture isolates the native path from the system grep fallback.
    let search = |flags: &str, pattern: &str, path: &str| {
        Command::new("/usr/bin/sandbox-exec")
            .args([
                "-p",
                r#"(version 1)(allow default)(deny process-exec (literal "/usr/bin/grep"))"#,
            ])
            .args([env!("CARGO_BIN_EXE_jutils"), "grep", flags, pattern, path])
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .output()
            .unwrap()
    };
    let queries = [("-rlF", "needle"), ("-rnE", "needle[0-9]+")];
    let public = queries.map(|(flags, pattern)| search(flags, pattern, "src"));
    for output in &public {
        assert!(output.status.success() && !output.stdout.is_empty());
    }
    for name in ["CrEdEnTiAlS.JsOn", ".EnV.test", "client.PeM"] {
        fs::write(root.join("src").join(name), "needle99\n").unwrap();
    }
    fs::create_dir(root.join("src/KeYs")).unwrap();
    fs::write(root.join("src/KeYs/marker.txt"), "needle17\n").unwrap();
    assert_eq!(
        queries.map(|(flags, pattern)| search(flags, pattern, "src")),
        public
    );
    for path in ["src/KeYs", "src/client.PeM"] {
        let named = search("-rlF", "needle", path);
        assert!(named.status.success() && !named.stdout.is_empty());
    }
}
