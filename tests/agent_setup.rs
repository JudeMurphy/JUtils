//! Exercise the real shell installer without touching an account, network or toolchain.
#![cfg(target_os = "macos")]

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn program(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn agent_install_includes_jcore_and_preserves_existing_skills() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap().join("Test User");
    let bin = home.join(".local/bin");
    let base = home.join(".local/share/jude-tools");
    let tools = home.join("tools");
    for name in ["cargo", "rustup", "make", "xcode-select"] {
        program(&tools.join(name), "exit 0");
    }
    program(&tools.join("codesign"), r#"echo "$*" >> "$HOME/signed""#);
    program(
        &tools.join("id"),
        r#"case "$1" in
    -u) echo 501 ;;
    -P) echo "user:*:501:20::0:0:Test:$HOME:/bin/sh" ;;
esac"#,
    );
    program(
        &tools.join("git"),
        r#"
case "$*" in
    *"remote get-url origin") echo "https://github.com/JudeMurphy/${2##*/}.git" ;;
    *"branch --show-current") echo main ;;
    *status*) : ;;
    *) echo "$*" >> "$HOME/git-writes" ;;
esac"#,
    );
    for repo in ["JBash", "JUtils", "JTerm"] {
        fs::create_dir_all(base.join(repo).join(".git")).unwrap();
        let skill = base.join(format!("{repo}/.agents/skills/{}", repo.to_lowercase()));
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), repo).unwrap();
    }
    for path in [
        "JBash/target/release/jbash",
        "JTerm/.build/jterm-jobs",
        "JTerm/.build/jterm-exec",
        "JUtils/target/release/jutils",
        "JUtils/target/release/jutils-agent",
        "JUtils/scripts/release.sh",
    ] {
        program(&base.join(path), "printf ok");
    }
    // Stand in for the separately tested, digest-pinned package installer.
    program(
        &base.join("JUtils/dist/install"),
        r#"
mkdir -p "$HOME/.local/lib"
cp target/release/jutils* "$HOME/.local/bin/"
echo library > "$HOME/.local/lib/libjcore.dylib""#,
    );
    fs::write(base.join("JUtils/scripts/check-agent-tools.py"), "").unwrap();
    let codex = home.join(".agents");
    let claude = home.join("custom claude");
    let run = || {
        Command::new("/bin/sh")
            .arg("scripts/install-agent-tools.sh")
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", tools.display()))
            .env("HOME", &home)
            .env("CLAUDE_CONFIG_DIR", &claude)
            .output()
            .unwrap()
    };
    for _ in 0..2 {
        let result = run();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            home.join(".local/lib/libjcore.dylib").is_file(),
            "JCore missing"
        );
        assert!(!home.join("git-writes").exists(), "unexpected Git update");
        let signed = fs::read_to_string(home.join("signed")).unwrap();
        assert!(
            signed.contains("--entitlements scripts/dyld-ro.plist target/jbash"),
            "JBash without read-only loader memory: {signed}"
        );
        for name in [
            "jbash",
            "jutils",
            "jutils-agent",
            "jterm-jobs",
            "jterm-exec",
        ] {
            assert!(bin.join(name).is_file(), "{name}");
        }
        for dir in [&codex, &claude] {
            for name in ["jbash", "jutils", "jterm"] {
                assert!(dir.join(format!("skills/{name}/SKILL.md")).is_file());
            }
        }
    }
    let skill = codex.join("skills/jutils");
    fs::remove_file(&skill).unwrap();
    fs::create_dir(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "custom").unwrap();
    assert!(!run().status.success());
    assert_eq!(
        fs::read_to_string(skill.join("SKILL.md")).unwrap(),
        "custom"
    );
    assert_eq!(fs::read_dir(skill).unwrap().count(), 1);
}
