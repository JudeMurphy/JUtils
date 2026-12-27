"""JUtils against ripgrep in every kind of search. A different answer is shown as WRONG.

python3 bench/ripgrep.py JUTILS [RG] [ROUNDS] prints a Markdown table.
Won: 5 percent better median and ahead in 22 of 31 rounds. The order of the tools is random."""

import os
import random
import resource
import statistics
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

JUTILS = os.path.abspath(sys.argv[1])
RG = sys.argv[2] if len(sys.argv) > 2 else "rg"
ROUNDS = int(sys.argv[3]) if len(sys.argv) > 3 else 31
WORDS = (
    "let value return order total user request response config state index buffer parse render "
    "update create delete filter merge split queue token cache line table field string number "
    "result error match async await retry close open read write"
).split()


def fixtures():
    pick = random.Random(7)

    def text(count):
        return " ".join(pick.choice(WORDS) for _ in range(count))

    def code(count):
        ends = ["", ";", " {", "()"]
        return "".join(
            "    " * pick.randrange(4) + text(pick.randrange(1, 9)) + pick.choice(ends) + "\n"
            for _ in range(count)
        )

    row = b"ok   " + b"." * 58 + b"\n"
    for name, folders in (("small", 32), ("many", 160)):
        for i in range(folders):
            folder = Path(name, str(i // 16), str(i))
            folder.mkdir(parents=True)
            for k in range(128):
                hit = b"fail here\n" if k % 32 == 0 else b""
                (folder / f"{k}.{'ts' if k % 2 else 'rs'}").write_bytes(row * 8 + hit)
    # Source files of real sizes with ignore rules at two depths.
    for i in range(60):
        folder = Path("project", f"part{i % 6}", f"mod{i}")
        folder.mkdir(parents=True)
        for k in range(50):
            body = code(int(min(1500, pick.lognormvariate(4.6, 0.9))))
            if k == 7:
                body += "// caf\u00e9 needleHere\n"
            (folder / f"f{k}.{'rs' if k % 3 else 'ts'}").write_text(body)
        if i % 6 == 0:
            (folder / ".gitignore").write_text("*.tmp\n/f1.rs\n!f2.rs\n")
        out = Path("project", "build", f"out{i}")
        out.mkdir(parents=True)
        for k in range(25):
            (out / f"g{k}.js").write_text("needleHere\n" * 40)
    Path("project/.git").mkdir()
    Path("project/.gitignore").write_text("build/\n*.log\nnode_modules\n")
    with open("large", "w") as large:
        for i in range(300_000):
            accent = " caf\u00e9" if i % 3 == 0 else ""
            large.write(text(8) + accent + (" needleHere\n" if i % 5000 == 0 else "\n"))


def once(command, given):
    source = open(given) if given else sp.DEVNULL
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    start = time.perf_counter()
    done = sp.run(command, stdin=source, capture_output=True)
    wall = time.perf_counter() - start
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return wall * 1e3, cpu * 1e3, (done.returncode, sorted(done.stdout.splitlines()))


SMALL = "small/0/3"
CASES = [
    ("128 files, rare word", ["fail here", SMALL]),
    ("4,096 files, rare word", ["fail here", "small"]),
    ("4,096 files, no hit", ["zebra", "small"]),
    ("4,096 files, pattern", ["-n", "fail +h[a-z]+", "small"]),
    ("4,096 files, hidden and ignored too", ["--hidden", "--no-ignore", "-nF", "fail", "small"]),
    ("20,480 files, rare word", ["fail here", "many"]),
    ("20,480 files, `-g '*.ts' -l`", ["-g", "*.ts", "-l", "ok", "many"]),
    ("project, rare word", ["-n", "needleHere", "project"]),
    ("project, common word", ["-n", "order", "project"]),
    ("project, `-i`", ["-in", "NEEDLEhere", "project"]),
    ("project, `-w`", ["-nw", "order", "project"]),
    ("project, `-l`", ["-l", "return", "project"]),
    ("project, `-c`", ["-c", "return", "project"]),
    ("project, `-C2`", ["-n", "-C2", "needleHere", "project"]),
    ("project, pattern", ["-n", "async \\w+\\(", "project"]),
    ("project, three words", ["-n", "-e", "needleHere", "-e", "zebra", "-e", "KISS", "project"]),
    ("project, accented letter", ["-n", "caf\u00e9", "project"]),
    ("project, two globs", ["-n", "-g", "*.ts", "-g", "!**/mod7/**", "order", "project"]),
    ("project, no hit", ["zebraZebra", "project"]),
    ("project, `--files`", ["--files", "project"]),
    ("one small file", ["-n", "fail", SMALL + "/0.rs"]),
    ("18 MB file, rare word", ["needleHere", "large"]),
    ("18 MB file, `-c`", ["-c", "order", "large"]),
    ("18 MB file, `-i`", ["-in", "NEEDLEhere", "large"]),
    ("18 MB file, pattern", ["-n", "caf. need[a-z]+", "large"]),
    ("small file as input", ["fail"], SMALL + "/0.rs"),
    ("18 MB file as input", ["needleHere"], "large"),
]


def main():
    print(f"Load at the start {os.getloadavg()[0]:.0f}, {ROUNDS} rounds.\n")
    print("| Search | JUtils ms (CPU) | ripgrep ms (CPU) | JUtils ahead | |")
    print("|---|---:|---:|---:|---|")
    for name, options, *given in CASES:
        tools = [[JUTILS, "rg", *options], [RG, "--no-config", *options]]
        took = [[], []]
        same = True
        for _ in range(ROUNDS):
            answers = [None, None]
            for k in random.sample([0, 1], 2):
                *times, answers[k] = once(tools[k], given[0] if given else None)
                took[k].append(times)
            same &= answers[0] == answers[1]
        ours, theirs = [[statistics.median(column) for column in zip(*rows)] for rows in took]
        ahead = sum(a[0] < b[0] for a, b in zip(*took))
        behind = sum(a[0] > b[0] for a, b in zip(*took))
        clear = 22 * ROUNDS / 31
        verdict = "tie"
        if ours[0] < theirs[0] * 0.95 and ahead >= clear:
            verdict = "won"
        if theirs[0] < ours[0] * 0.95 and behind >= clear:
            verdict = "lost"
        verdict = verdict if same else "WRONG"
        times = " | ".join(f"{wall:.1f} ({cpu:.0f})" for wall, cpu in (ours, theirs))
        print(f"| {name} | {times} | {ahead} of {ROUNDS} | {verdict} |", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        os.chdir(folder)
        fixtures()
        main()
        os.chdir("/")
