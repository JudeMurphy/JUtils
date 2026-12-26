//! Compare standalone mutations in two isolated trees under the local build directory.
#![cfg(target_os = "macos")]

use std::{
    env, fs,
    os::unix::{
        fs::{MetadataExt, PermissionsExt, symlink},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

fn fixture() -> TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&target).unwrap();
    tempfile::tempdir_in(target).unwrap()
}

fn jutils() -> Command {
    let exe = env::var_os("JUTILS").unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into());
    Command::new(fs::canonicalize(exe).unwrap())
}

fn run(root: &Path, cmd: &mut Command) -> Output {
    cmd.current_dir(root)
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin");
    // SAFETY: set the mask only in the child, using an async-signal-safe system call.
    unsafe {
        cmd.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
    cmd.output().unwrap()
}

fn compare(args: &[&str], prepare: impl Fn(&Path)) -> TempDir {
    let tmp = fixture();
    let a = tmp.path().join("actual");
    let b = tmp.path().join("native");
    for root in [&a, &b] {
        fs::create_dir(root).unwrap();
        prepare(root);
    }
    let got = run(&a, jutils().args(args));
    let want = run(
        &b,
        Command::new(format!("/bin/{}", args[0]))
            .arg0(args[0])
            .args(&args[1..]),
    );
    assert_eq!(got, want, "{args:?}");
    assert_eq!(tree(&a), tree(&b), "{args:?}");
    tmp
}

fn tree(root: &Path) -> Vec<(PathBuf, u32, Vec<u8>)> {
    let mut files = vec![];
    let mut stack = vec![PathBuf::new()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(root.join(&dir)).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            let path = dir.join(entry.file_name());
            let bytes = if meta.is_dir() {
                stack.push(path.clone());
                vec![]
            } else if meta.is_symlink() {
                fs::read_link(entry.path())
                    .unwrap()
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec()
            } else {
                fs::read(entry.path()).unwrap()
            };
            files.push((path, meta.mode(), bytes));
        }
    }
    files.sort();
    files
}

#[test]
fn multiple_operands_and_native_errors() {
    let names: Vec<_> = (0..512).map(|i| format!("path {i}")).collect();
    let files: Vec<_> = names.iter().map(String::as_str).collect();
    compare(&[&["mkdir"][..], &files].concat(), |_| {});
    compare(&[&["rm", "-f", "absent"][..], &files].concat(), |root| {
        for name in &files {
            fs::write(root.join(name), []).unwrap();
        }
    });
    for args in [
        &[
            "mkdir",
            "first",
            "first",
            "first/inner",
            "gone/child",
            "data/file",
            "last",
        ][..],
        &["mkdir", "-p", "alpha/beta", "gamma"],
        &["mkdir", "東京", "name\nwith newline", "東京"],
        &["mkdir", "early", "late/"],
        &["mkdir", "-m", "755", "target"],
        &["rm", "link", "file", "dir", "missing", "dangling"],
        &[
            "rm",
            "-f",
            "missing",
            "data/file",
            "dir",
            "link",
            "dangling",
            "file",
        ],
        &["rm", "file", "dir/."],
        &["rm", "--", "-f"],
        &["rm", "-v", "file"],
        &["rm", "-i", "file"],
    ] {
        compare(args, |root| {
            fs::create_dir(root.join("dir")).unwrap();
            for file in ["file", "-f", "data"] {
                fs::write(root.join(file), b"content").unwrap();
            }
            symlink("data", root.join("link")).unwrap();
            symlink("missing", root.join("dangling")).unwrap();
        });
    }
}

#[test]
fn copy_preserves_native_overwrite_and_link_rules() {
    for args in [
        &["cp", "-c", "file", "existing"][..],
        &["cp", "-c", "file", "file"],
        &["cp", "-c", "file", "dir"],
        &["cp", "-c", "link", "new"],
        &["cp", "-c", "file", "link"],
        &["cp", "-c", "file", "dangling"],
        &["cp", "-c", "absent", "new"],
        &["cp", "-c", "file", "absent/new"],
        &["cp", "-c", "file", "existing/new"],
        &["cp", "-n", "file", "existing"],
        &["cp", "file", "new"],
    ] {
        compare(args, |root| {
            fs::create_dir(root.join("dir")).unwrap();
            fs::write(root.join("file"), b"new\0bytes").unwrap();
            fs::write(root.join("existing"), b"old").unwrap();
            symlink("existing", root.join("link")).unwrap();
            symlink("absent-target", root.join("dangling")).unwrap();
        });
    }
}

#[test]
fn protected_directory_errors_match_native() {
    for args in [
        &["mkdir", "locked/new"][..],
        &["rm", "-f", "locked/file"],
        &["cp", "-c", "locked/file", "locked/copy"],
    ] {
        let tmp = compare(args, |root| {
            let dir = root.join("locked");
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("file"), b"cannot remove").unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
        });
        for side in ["actual", "native"] {
            fs::set_permissions(
                tmp.path().join(side).join("locked"),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
    }
}

#[test]
fn clone_preserves_metadata_and_inherited_acl() {
    let tmp = compare(&["cp", "-c", "file", "dir/copy"], |root| {
        fs::create_dir(root.join("dir")).unwrap();
        let file = root.join("file");
        fs::write(&file, b"before").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o751)).unwrap();
        for args in [
            &["/bin/chmod", "+a", "everyone allow execute", "file"][..],
            &[
                "/bin/chmod",
                "+a",
                "everyone allow read,file_inherit",
                "dir",
            ],
            &[
                "/usr/bin/xattr",
                "-w",
                "com.judemurphy.JUtils",
                "test",
                "file",
            ],
            &["/usr/bin/touch", "-t", "202501010101", "file"],
        ] {
            let result = run(root, Command::new(args[0]).args(&args[1..]));
            assert!(result.status.success(), "{args:?} {result:?}");
        }
    });
    let actual = tmp.path().join("actual");
    let native = tmp.path().join("native");
    for args in [
        &["/usr/bin/stat", "-f", "%u %g %p %m %B %f", "dir/copy"][..],
        &["/bin/ls", "-le@", "dir/copy"],
        &["/usr/bin/xattr", "-p", "com.judemurphy.JUtils", "dir/copy"],
    ] {
        let inspect = |root: &Path| run(root, Command::new(args[0]).args(&args[1..]));
        let expected = inspect(&native);
        assert!(expected.status.success(), "{expected:?}");
        assert_eq!(inspect(&actual), expected, "{args:?}");
    }
    fs::write(actual.join("file"), b"after").unwrap();
    assert_eq!(fs::read(actual.join("dir/copy")).unwrap(), b"before");
}

#[test]
fn competing_writers_report_every_failure() {
    let dir = fixture();
    let path = dir.path().join("shared");
    for tool in ["mkdir", "rm"] {
        if tool == "rm" {
            fs::remove_dir(&path).unwrap();
            fs::write(&path, b"temporary").unwrap();
        }
        let gate = std::sync::Barrier::new(32);
        let winners = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..32)
                .map(|_| {
                    scope.spawn(|| {
                        let mut cmd = jutils();
                        gate.wait();
                        let result = run(dir.path(), cmd.args([tool, "shared"]));
                        assert!(result.stdout.is_empty());
                        assert_eq!(result.status.success(), result.stderr.is_empty());
                        result.status.code().unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .filter(|&code| code == 0)
                .count()
        });
        // macOS can report success to several processes that remove one file at once.
        assert!(
            winners == 1 || tool == "rm" && winners > 1,
            "{tool} {winners}"
        );
        assert_eq!(path.try_exists().unwrap(), tool == "mkdir");
    }
}

#[test]
fn no_mutation_in_compound_commands() {
    let tmp = fixture();
    fs::write(tmp.path().join("file"), b"keep").unwrap();
    for group in ["batch", "pipe"] {
        for args in [
            &["mkdir", "dir"][..],
            &["rm", "-f", "file"],
            &["cp", "-c", "file", "copy"],
        ] {
            let result = run(tmp.path(), jutils().arg(group).args(args));
            assert_eq!(result.status.code(), Some(2), "{args:?}");
            assert!(!result.stderr.is_empty());
        }
    }
    assert_eq!(fs::read(tmp.path().join("file")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}
