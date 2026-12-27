//! Git settings that keep it from starting programs which a repository names.
use std::{
    path::Path,
    process::{Command, Stdio},
};

/// The Git behind `/usr/bin/git`. That one only looks up the selected developer folder,
/// which takes longer than most reads.
pub(crate) fn apple_git() -> &'static str {
    const GIT: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/git";
    // Without the link, Xcode is the default.
    let selected = std::fs::read_link("/var/db/xcode_select_link")
        .map_or(true, |dir| GIT.strip_suffix("/usr/bin/git") == dir.to_str());
    if selected && std::env::var_os("DEVELOPER_DIR").is_none() && Path::new(GIT).is_file() {
        GIT
    } else {
        "/usr/bin/git"
    }
}

/// The filters and hooks that the settings name.
pub(crate) fn program_keys(git: &Path, dirs: &[&str]) -> Option<Vec<String>> {
    let mut cmd = Command::new(git);
    for dir in dirs {
        cmd.args(["-C", dir]);
    }
    let out = cmd
        .args([
            "config",
            "-z",
            "--name-only",
            "--get-regexp",
            "^(filter|hook)\\.",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let mut keys = Vec::new();
    for key in out.stdout.split(|b| *b == 0).filter(|k| !k.is_empty()) {
        let (driver, _) = std::str::from_utf8(key).ok()?.rsplit_once('.')?;
        if !keys.iter().any(|k| k == driver) {
            keys.push(driver.to_owned());
        }
    }
    Some(keys)
}

/// Exact keys through the environment. `-c` would split a name at its first `=`.
pub(crate) fn override_config(cmd: &mut Command, programs: &[String]) -> Option<()> {
    let mut n: usize = match std::env::var("GIT_CONFIG_COUNT") {
        Ok(v) if !v.is_empty() => v.parse().ok()?,
        _ => 0,
    };
    let mut set = |key: &str, value: &str| {
        cmd.env(format!("GIT_CONFIG_KEY_{n}"), key)
            .env(format!("GIT_CONFIG_VALUE_{n}"), value);
        n += 1;
    };
    for (key, value) in [
        ("core.fsmonitor", "false"),
        ("core.hooksPath", "/dev/null"),
        ("log.showSignature", "false"),
        ("log.diffMerges", "separate"),
        ("format.pretty", "medium"),
        ("diff.submodule", "short"),
        ("status.submoduleSummary", "false"),
        ("gpg.program", "/usr/bin/false"),
        ("gpg.openpgp.program", "/usr/bin/false"),
        ("gpg.x509.program", "/usr/bin/false"),
        ("gpg.ssh.program", "/usr/bin/false"),
    ] {
        set(key, value);
    }
    for driver in programs {
        if driver.starts_with("hook") {
            set(&format!("{driver}.enabled"), "false");
            continue;
        }
        // Clean filters run on changed files. Blank and required, Git stops with an error
        // for a file that needs one, and never starts it or shows a false change.
        for (name, value) in [
            ("clean", ""),
            ("smudge", ""),
            ("process", ""),
            ("required", "true"),
        ] {
            set(&format!("{driver}.{name}"), value);
        }
    }
    cmd.env("GIT_CONFIG_COUNT", n.to_string());
    Some(())
}
