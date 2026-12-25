"""Opt-in macOS integration check with three trusted local builds."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess as sp
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("jterm_app", type=Path)
parser.add_argument("jbash", type=Path)
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
binary = Path(os.environ.get("JUTILS", root / "dist/jutils")).resolve(strict=True)
shell = args.jbash.resolve(strict=True)
assert sp.check_output([shell, "--version"]).startswith(b"JBash ")

# Isolate the test's startup files, preferences and session restoration.
with tempfile.TemporaryDirectory(dir=root / "target") as directory:
    work = Path(directory)
    app = work / "JTerm.app"
    shutil.copytree(args.jterm_app, app)
    sp.run(
        [
            "/usr/bin/plutil", "-replace", "CFBundleIdentifier", "-string",
            "local.judemurphy.JTermSuiteChecks", app / "Contents/Info.plist",
        ],
        check=True,
    )
    sp.run(["/usr/bin/codesign", "-f", "-s", "-", app], check=True)
    (work / "data").write_bytes(b"p:foo\np:bar\np:foo\n")
    (work / ".zshrc").write_text('unset HISTFILE\nexec "$JBASH" "$ZDOTDIR/test.sh"\n')
    (work / "test.sh").write_text("""set -e
test -t 0
test -t 1
test "$TERM_PROGRAM" = JTerm
cd "$ZDOTDIR"
test -f data
path=src/example.rs
case "$path" in src/*.rs) echo "$path" > matched ;; *) exit 1 ;; esac
LC_ALL=C "$JUTILS" batch grep -vn foo data ::: cut -c 3- data ::: \\
    head -c 2 data ::: tail -c 4 data ::: sed -n 2p data > result
cat result
""")
    env = dict(PATH="/usr/bin:/bin", HOME=directory, ZDOTDIR=directory,
               JBASH=str(shell), JUTILS=str(binary))
    sp.run([app / "Contents/MacOS/JTerm", "-Restore", "NO", "-SaveText", "NO"],
           check=True, timeout=20, env=env)
    assert (work / "matched").read_bytes() == b"src/example.rs\n"
    assert (work / "result").read_bytes() == b"2:p:bar\nfoo\nbar\nfoo\np:foo\np:bar\n"
    print("JTerm PTY, JBash case filter and JUtils five-stage batch passed")
