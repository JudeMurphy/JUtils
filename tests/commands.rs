use std::{fs, process::Command};
fn cli(root: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_jutils"));
    c.current_dir(root);
    c
}
#[test]
fn project_queries_keep_literal_sites_and_report_oversize() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join(".gitignore"), "ignored.rs\n").unwrap();
    for file in [
        "ignored.rs",
        ".env.rs",
        "key.pem",
        "main.min.js",
        "source.vue",
        "feature.kt",
        "source.swift",
        "file.rs",
    ] {
        fs::write(p.join(file), "alpha()\n").unwrap();
    }
    fs::File::create(p.join("huge.ts"))
        .unwrap()
        .set_len((2 << 20) + 1)
        .unwrap();
    let result = cli(p).args(["understand", "alpha"]).output().unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    let v: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        v["literal_lines"],
        serde_json::json!({"source.vue":[1],"feature.kt":[1],"source.swift":[1],"file.rs":[1]})
    );
    assert_eq!(v["index"]["skipped"], serde_json::json!(["huge.ts"]));
    let result = cli(p)
        .args(["search-many", "alpha", "beta"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "feature.kt:1:alpha()\nfile.rs:1:alpha()\nhuge.ts:0:skipped (>2 MiB)\nsource.swift:1:alpha()\nsource.vue:1:alpha()\n"
    );
}
