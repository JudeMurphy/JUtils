//! Exercise the real shell installer without touching an account, network or toolchain.
#![cfg(target_os = "macos")]

use std::{
    fs,
    os::unix::{ffi::OsStringExt, fs::PermissionsExt, fs::symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn program(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// An account whose toolchain only pretends to build. Nothing leaves the folder.
struct Account {
    _tmp: tempfile::TempDir,
    home: PathBuf,
}

impl Account {
    fn run(&self, args: &[&str]) -> Output {
        Command::new("/bin/sh")
            .arg("scripts/install-agent-tools.sh")
            .args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}/tools:/usr/bin:/bin:/usr/sbin", self.home.display()),
            )
            .env("HOME", &self.home)
            .env("CLAUDE_CONFIG_DIR", self.home.join("custom claude"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// The output of a call that has to end with this code.
    fn says(&self, args: &[&str], code: i32) -> String {
        let result = self.run(args);
        let text = [result.stdout, result.stderr].concat();
        let text = String::from_utf8(text).unwrap();
        assert_eq!(result.status.code(), Some(code), "{args:?}: {text}");
        text
    }

    /// Every file and link with its content, to prove that nothing changed.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.home.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_symlink() {
                    found.push((
                        path.clone(),
                        fs::read_link(path).unwrap().into_os_string().into_vec(),
                    ));
                } else if path.is_dir() {
                    folders.push(path);
                } else {
                    found.push((path.clone(), fs::read(path).unwrap()));
                }
            }
        }
        found.sort();
        found
    }
}

type Files = Vec<(PathBuf, Vec<u8>)>;

fn same(before: &Files, after: &Files, what: &str) {
    let other: Vec<_> = before.iter().filter(|f| !after.contains(f)).collect();
    let fresh: Vec<_> = after.iter().filter(|f| !before.contains(f)).collect();
    let names = |l: Vec<&(PathBuf, Vec<u8>)>| l.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
    assert!(
        before == after,
        "{what}: gone {:?}, new {:?}",
        names(other),
        names(fresh)
    );
}

fn account() -> Account {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap().join("Test User");
    let base = home.join(".local/share/jude-tools");
    let tools = home.join("tools");
    for name in ["cargo", "rustup", "make", "xcode-select"] {
        program(&tools.join(name), "exit 0");
    }
    program(&tools.join("sw_vers"), "echo 14.5");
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
    *"rev-parse HEAD") echo 1234 ;;
    *ls-files* | *"--git-common-dir") exit 1 ;;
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
cp target/release/jutils* dist/
cp dist/jutils* "$HOME/.local/bin/"
echo library > dist/libjcore.dylib
cp dist/libjcore.dylib "$HOME/.local/lib/""#,
    );
    fs::write(base.join("JUtils/scripts/check-agent-tools.py"), "").unwrap();
    Account { _tmp: tmp, home }
}

#[test]
fn agent_install_includes_jcore_and_preserves_existing_skills() {
    let account = account();
    let home = &account.home;
    let bin = home.join(".local/bin");
    let codex = home.join(".agents");
    let claude = home.join("custom claude");
    let run = || account.run(&[]);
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

/// A stranger's Mac: say everything that is missing at once, and do nothing.
#[test]
fn agent_install_names_all_that_is_missing_before_it_changes_anything() {
    for (name, body, expected) in [
        ("uname", "echo Linux", &["only work on macOS"][..]),
        ("xcode-select", "exit 2", &["xcode-select --install"]),
        (
            "sw_vers",
            "echo 10.15.7",
            &["macOS 11 or later. This Mac has 10.15.7"],
        ),
        ("python3", "exit 1", &["Python 3.9"]),
        ("df", "echo disk 9 9 1000 1", &["GB of free space"]),
        ("id", "echo 0", &["without sudo"]),
    ] {
        let account = account();
        program(&account.home.join("tools").join(name), body);
        // The stubs of a Mac without the tools open a window. They must not run.
        if name == "xcode-select" {
            for stub in ["git", "python3"] {
                program(
                    &account.home.join("tools").join(stub),
                    r#"echo x >> "$HOME/window""#,
                );
            }
        }
        let before = account.files();
        for args in [&["--plan"][..], &["--yes"]] {
            let text = account.says(args, 1);
            assert!(expected.iter().all(|e| text.contains(e)), "{name}: {text}");
            assert!(text.contains("Nothing was changed"), "{name}: {text}");
        }
        same(&before, &account.files(), name);
    }
    let account = account();
    program(&account.home.join("tools/sw_vers"), "echo 10.15.7");
    program(&account.home.join("tools/xcode-select"), "exit 2");
    let text = account.says(&[], 1);
    assert!(
        text.contains("10.15.7") && text.contains("xcode-select --install"),
        "{text}"
    );
}

#[test]
fn agent_settings_change_only_after_a_yes_and_come_back() {
    let account = account();
    let home = &account.home;
    let rule = home.join("custom claude/CLAUDE.md");
    let codex = home.join(".codex/AGENTS.md");
    let project = home.join("my project");
    fs::create_dir_all(home.join("custom claude")).unwrap();
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::create_dir(&project).unwrap();
    // A file of dotfiles behind a link, with the rights of its owner.
    fs::write(home.join("dotfile"), "Mine: café\n").unwrap();
    fs::set_permissions(home.join("dotfile"), fs::Permissions::from_mode(0o640)).unwrap();
    symlink(home.join("dotfile"), &rule).unwrap();
    fs::write(&codex, "My own rules\n").unwrap();
    // One server for each folder, as Claude Code keeps them. Asking it can start the servers that a
    // project from a stranger brings along, so nothing but these two changes may call it.
    program(
        &home.join("tools/claude"),
        r#"
case "$2" in
    add) echo "$*" > "$PWD/.server"
        printf '{"projects":{"%s":{"mcpServers":{"jutils":{"command":"%s","args":["%s","%s","%s"]}}}}}' \
            "$PWD" "$9" "${10}" "${11}" "${12}" > "$CLAUDE_CONFIG_DIR/.claude.json" ;;
    remove) rm "$PWD/.server" "$CLAUDE_CONFIG_DIR/.claude.json" ;;
    *) echo "$*" >> "$HOME/asked" ;;
esac"#,
    );
    let name = project.to_str().unwrap();
    let args = ["--project", name];
    let before = account.files();
    let plan = account.says(&["--plan", "--project", name], 0);
    for part in [
        "custom claude/CLAUDE.md",
        ".codex/AGENTS.md",
        "config.toml",
        "Instead of",
    ] {
        assert!(plan.contains(part), "{part}: {plan}");
    }
    same(&before, &account.files(), "a plan changes nothing");

    let text = account.says(&args, 0);
    assert!(text.contains("wait for a yes"), "{text}");
    assert_eq!(fs::read_to_string(&codex).unwrap(), "My own rules\n");
    assert!(!project.join(".codex").exists() && !project.join(".server").exists());

    fs::remove_file(home.join("signed")).unwrap();
    let installed = account.files();
    account.says(&["--yes", "--project", name], 0);
    assert!(!home.join("signed").exists(), "built again for settings");
    assert!(rule.is_symlink(), "the link of the dotfiles is gone");
    let text = fs::read_to_string(&rule).unwrap();
    assert!(
        text.starts_with("Mine: café\n") && text.contains("jutils batch"),
        "{text}"
    );
    assert_eq!(
        home.join("dotfile")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o640
    );
    let server = fs::read_to_string(project.join(".server")).unwrap();
    assert!(server.contains("--scope local") && server.contains(&format!("--mcp --root {name}")));
    let toml = fs::read_to_string(project.join(".codex/config.toml")).unwrap();
    assert!(toml.contains(&format!("\"--root\", \"{name}\"")) && !toml.contains("trusted-git"));

    let once = account.files();
    assert!(
        account
            .says(&["--yes", "--project", name], 0)
            .contains("need no change")
    );
    same(&once, &account.files(), "a second run changes nothing");

    assert!(account.says(&["--undo"], 0).contains("wait for a yes"));
    same(
        &once,
        &account.files(),
        "an undo without a yes changes nothing",
    );
    account.says(&["--undo", "--yes", "--project", name], 0);
    assert!(!project.join(".server").exists() && !project.join(".codex/config.toml").exists());
    assert!(fs::read_to_string(&codex).unwrap().contains("jutils batch"));
    account.says(&["--yes", "--project", name], 0);
    account.says(&["--undo", "--yes"], 0);
    // Only the source stays. The programs, the links of the skills and every setting are as before.
    let mut left = installed;
    left.retain(|(path, _)| {
        let inside = |folder| path.starts_with(home.join(folder));
        !inside(".local/bin")
            && !inside(".local/lib")
            && !inside(".agents")
            && !inside("custom claude/skills")
            && !path.ends_with(".installed")
    });
    same(&left, &account.files(), "after the undo");

    assert!(!home.join("asked").exists(), "asked Claude Code");

    // Without the empty line before the block, the line end above it is the person's own.
    let note = "jude-tools: written by install-agent-tools.sh";
    let block = format!("Mine\n<!-- {note} -->\nrule\n<!-- jude-tools: end -->\nMore\n");
    fs::write(&codex, block).unwrap();
    account.says(&["--undo", "--yes"], 0);
    assert_eq!(fs::read_to_string(&codex).unwrap(), "Mine\nMore\n");
}

#[test]
fn agent_settings_of_others_stay_as_they_are() {
    let account = account();
    let home = &account.home;
    let project = home.join("project");
    let outside = home.join("outside");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(home.join(".codex/auth"), "").unwrap();
    for folder in [&project, &outside] {
        fs::create_dir(folder).unwrap();
    }
    let name = project.to_str().unwrap();
    // A project from a stranger must not lead a write out of its folder.
    symlink(&outside, project.join(".codex")).unwrap();
    assert!(
        account
            .says(&["--yes", "--project", name], 0)
            .contains("stays as it is")
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(project.join(".codex")).unwrap();
    fs::create_dir(project.join(".codex")).unwrap();
    let own = "[mcp_servers.jutils]\ncommand = \"mine\"\n";
    fs::write(project.join(".codex/config.toml"), own).unwrap();
    account.says(&["--yes", "--project", name], 0);
    assert_eq!(
        fs::read_to_string(project.join(".codex/config.toml")).unwrap(),
        own
    );
    // The whole home, or a folder above it, is no project.
    for wide in [home.to_str().unwrap(), "/"] {
        assert!(
            account
                .says(&["--yes", "--project", wide], 1)
                .contains("one project")
        );
    }
    // Damaged markers stop the run before it builds.
    let rule = home.join(".codex/AGENTS.md");
    let broken = fs::read_to_string(&rule)
        .unwrap()
        .replace("<!-- jude-tools: end -->", "");
    fs::write(&rule, &broken).unwrap();
    fs::remove_file(home.join(".local/share/jude-tools/.installed")).unwrap();
    fs::remove_file(home.join("signed")).unwrap();
    assert!(account.says(&["--yes"], 1).contains("damaged"));
    assert!(!home.join("signed").exists());
    assert_eq!(fs::read_to_string(&rule).unwrap(), broken);
}
