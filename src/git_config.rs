//! Git settings that keep it from starting programs which a repository names.
use std::{
    path::Path,
    process::{Command, Stdio},
};

/// The Git behind `/usr/bin/git`. That one only looks up the selected developer folder,
/// which takes longer than most reads.
pub(crate) fn apple_git() -> &'static str {
    if std::env::var_os("DEVELOPER_DIR").is_some() {
        return LOOKUP;
    }
    selected(&["/var/select/developer_dir", "/var/db/xcode_select_link"])
}

const LOOKUP: &str = "/usr/bin/git";

/// The first of these links that exists names the folder. Without one, Xcode is the default.
fn selected(links: &[&str]) -> &'static str {
    const XCODE: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/git";
    let dir = links.iter().find_map(|link| std::fs::read_link(link).ok());
    if dir.is_none_or(|dir| dir.join("usr/bin/git") == Path::new(XCODE))
        && Path::new(XCODE).is_file()
    {
        XCODE
    } else {
        LOOKUP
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

#[test]
fn another_selected_folder_keeps_the_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let link = |name: &str, to: &str| {
        let path = dir.path().join(name);
        std::os::unix::fs::symlink(to, &path).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let xcode = link("xcode", "/Applications/Xcode.app/Contents/Developer");
    let other = link("other", "/Library/Developer/CommandLineTools");
    let (xcode, other) = (xcode.as_str(), other.as_str());
    assert_eq!(selected(&[other]), LOOKUP);
    assert_eq!(selected(&[other, xcode]), LOOKUP);
    assert_eq!(selected(&["/no/link", other]), LOOKUP);
    for links in [&[xcode][..], &[xcode, other], &["/no/link"]] {
        assert_eq!(selected(links), selected(&[]), "{links:?}");
    }
}
