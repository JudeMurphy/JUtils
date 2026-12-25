//! Opt-in integration check for trusted local macOS builds.
use std::{env, fs, path::PathBuf, process::Command, time::Duration};
use wait_timeout::ChildExt;

#[test]
#[ignore = "requires a logged-in Mac, JTERM_APP and JBASH"]
fn mac_suite() {
    let binary = env::var_os("JUTILS")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_jutils").into())
        .canonicalize()
        .unwrap();
    let shell = PathBuf::from(env::var_os("JBASH").expect("set JBASH"))
        .canonicalize()
        .unwrap();
    let source = PathBuf::from(env::var_os("JTERM_APP").expect("set JTERM_APP"))
        .canonicalize()
        .unwrap();
    let version = Command::new(&shell).arg("--version").output().unwrap();
    assert!(version.status.success() && version.stdout.starts_with(b"JBash "));
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path();
    let app = work.join("JTerm.app");
    assert!(
        Command::new("/usr/bin/ditto")
            .arg(source)
            .arg(&app)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("/usr/bin/plutil")
            .args([
                "-replace",
                "CFBundleIdentifier",
                "-string",
                "local.judemurphy.JTermSuiteChecks"
            ])
            .arg(app.join("Contents/Info.plist"))
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("/usr/bin/codesign")
            .args(["-f", "-s", "-"])
            .arg(&app)
            .status()
            .unwrap()
            .success()
    );
    fs::create_dir_all(work.join("packages/app/src")).unwrap();
    fs::write(work.join("packages/app/src/lib.rs"), b"pub fn run() {}\n").unwrap();
    fs::write(work.join("data"), b"p:foo\np:bar\np:foo\n").unwrap();
    fs::write(
        work.join(".zshrc"),
        "unset HISTFILE\nexec \"$JBASH\" \"$ZDOTDIR/test.sh\"\n",
    )
    .unwrap();
    fs::write(
        work.join("test.sh"),
        r#"set -e
test -t 0
test -t 1
test "$TERM_PROGRAM" = JTerm
cd "$ZDOTDIR"
test -f data
set -- packages/*/src/*.rs
[[ $# == 1 && $1 == packages/app/src/lib.rs ]] || exit 1
source_path=$1
path=src/example.rs
case "$path" in src/*.rs) echo "$path" > matched ;; *) exit 1 ;; esac
report=""
for part in src/ example.rs; do report="$report$part"; done
[[ "$report" == "$path" ]] || exit 1
offset=4
[[ ${#report} -eq 14 && ${report:offset:7} == example ]] || exit 1
status="BEGIN:$report:ENDok"
[[ ${status#BEGIN*END} == ok ]] || exit 1
rows=(foo bar foo)
[[ ${#rows[@]} == 3 ]] || exit 1
set -- "${rows[@]:1:2}"
[[ $# == 2 && $1 == bar && $2 == foo ]] || exit 1
LC_ALL=C "$JUTILS" batch grep -vn foo data ::: cut -c 3- data ::: \
    head -c 2 data ::: tail -c 4 data ::: sed -n 2p data ::: grep -cv '^$' data ::: \
    awk '!seen[$0]++' data ::: awk -F: 'NR==2 {print $2}' data ::: \
    awk -F: '$2 == "foo" {print NR}' data ::: awk 'length($0)>4 {print NR}' data ::: \
    dirname "$path" ::: basename -s .rs "$path" ::: stat -f %z data ::: \
    pipe nl -ba data :: sed -n 2p ::: find packages -name '*.rs' -type f ::: \
    rg -nF 'fn run' "$source_path" > result
cat result
"#,
    )
    .unwrap();
    let mut child = Command::new(app.join("Contents/MacOS/JTerm"))
        .args(["-Restore", "NO", "-SaveText", "NO"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", work)
        .env("ZDOTDIR", work)
        .env("JBASH", shell)
        .env("JUTILS", binary)
        .spawn()
        .unwrap();
    match child.wait_timeout(Duration::from_secs(20)).unwrap() {
        Some(status) => assert!(status.success()),
        None => {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("JTerm timeout");
        }
    }
    assert_eq!(fs::read(work.join("matched")).unwrap(), b"src/example.rs\n");
    assert_eq!(
        fs::read(work.join("result")).unwrap(),
        b"2:p:bar\nfoo\nbar\nfoo\np:foo\np:bar\n3\np:foo\np:bar\nbar\n1\n3\n1\n2\n3\nsrc\nexample\n18\n     2\tp:bar\npackages/app/src/lib.rs\n1:pub fn run() {}\n"
    );
}
