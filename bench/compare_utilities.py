"""Time cold processes on warm synthetic inputs. Run from a scratch directory."""
import argparse
import csv
import hashlib
import json
import os
import platform
import random
import resource
import shlex
import shutil
import statistics
import subprocess as sp
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path


def cases(root):
    # 524,288 complete records, each exactly 64 ASCII bytes.
    block = b"ok   " + b"." * 58 + b"\n"
    chunk = b"fail " + block[5:] + block * 1023
    (root / "log").write_bytes(chunk * 512)
    lines = range(480001, 480022)
    number = b"".join(f"{n:6}\t".encode() + block for n in lines)
    sed = "-n 480001,480021p"
    window = "uu-head -n 480021 log | uu-tail -n 21"
    yield "number", number, {
        "JUtils": f"jutils pipe cat -n log :: sed {sed}",
        "macOS": f"cat -n log | sed {sed}",
        "GNU": f"gcat -n log | gsed {sed}",
        "uutils": window + " | uu-nl -b a -v 480001",
    }
    yield "excerpt", block * len(lines), {
        "JUtils": f"jutils sed {sed} log", "macOS": f"sed {sed} log",
        "GNU": f"gsed {sed} log", "uutils": window,
    }
    paths = b"".join(f"src/module-{n:04}/file.rs\n".encode() for n in range(1024))
    (root / "paths").write_bytes(paths * 256)
    yield "unique", paths, {
        "JUtils": "jutils sort -u paths", "macOS": "sort -u paths",
        "GNU": "gsort -u paths", "uutils": "uu-sort -u paths",
    }
    # Match count bytes despite different wc padding conventions.
    yield "lines", b"524288\n", {
        label: wc + " -l log | awk '{print $1}'"
        for label, wc in [("JUtils", "jutils wc"), ("macOS", "wc"), ("GNU", "gwc"), ("uutils", "uu-wc")]
    }
    yield "first", chunk[:64], {
        "JUtils": "jutils head -n 1 log", "macOS": "head -n 1 log",
        "GNU": "ghead -n 1 log", "uutils": "uu-head -n 1 log",
    }
    yield "count", b"512\n", {
        "JUtils": "jutils grep -cF fail log", "macOS": "grep -cF fail log",
        "GNU": "ggrep -cF fail log", "rg": "rg -cF fail log",
    }
    hits = b"".join(f"{i * 1024 + 1}:".encode() + chunk[:64] for i in range(512))
    yield "numbered-hits", hits, {
        "JUtils": "jutils grep -nF fail log", "macOS": "grep -nF fail log",
        "GNU": "ggrep -nF fail log", "rg": "rg -nF fail log",
    }
    names = []
    matches = []
    for d in range(32):
        folder = root / "tree" / str(d)
        folder.mkdir(parents=True)
        for n in range(128):
            name = "main.rs" if n == 0 else f"{n}.{'txt' if n % 4 else 'rs'}"
            file = folder / name
            relative = str(file.relative_to(root))
            data = block * 16
            if n % 16 == 0:
                data += b"fail here\n"
                matches.append(f"{relative}:17:fail here\n")
            file.write_bytes(data)
            if file.suffix == ".rs":
                names.append(relative + "\n")
    yield "folder", "".join(sorted(matches)).encode(), {
        "JUtils": "jutils search-many --root tree fail | sort",
        # An extra line, not in the table: the same search without ignore rules.
        "JUtils grep": "jutils grep -rnF fail tree | sort",
        "macOS": "grep -rnF fail tree | sort",
        "GNU": "ggrep -rnF fail tree | sort",
        "rg": "rg --hidden --no-ignore -nF fail tree | sort",
    }
    yield "discover", "".join(sorted(names)).encode(), {
        "JUtils": "jutils find tree -name '*.rs' -type f | sort",
        "macOS": "find tree -name '*.rs' -type f | sort",
        "GNU": "gfind tree -name '*.rs' -type f | sort",
        "fd": "fd --hidden --no-ignore -t f -e rs . tree | sort",
        "rg": "rg --files --hidden --no-ignore -g '*.rs' tree | sort",
    }
    yield "by-name", b"      32\n", {
        "JUtils": "jutils find tree -name main.rs -type f | wc -l",
        "macOS": "find tree -name main.rs -type f | wc -l",
        "GNU": "gfind tree -name main.rs -type f | wc -l",
        "fd": "fd --hidden --no-ignore -t f -g main.rs tree | wc -l",
        "rg": "rg --files --hidden --no-ignore -g main.rs tree | wc -l",
    }


def run(pipeline, root, errors):
    children = []
    src = None
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    start = time.perf_counter_ns()
    for argv, child_env in pipeline:
        child = sp.Popen(argv, cwd=root, env=child_env, stdin=src or sp.DEVNULL,
                         stdout=sp.PIPE, stderr=errors)
        if src:
            src.close()
        src = child.stdout
        children.append(child)
    output = src.read()
    src.close()
    status = [child.wait() for child in children]
    wall = (time.perf_counter_ns() - start) // 1000
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
    if any(status) or errors.tell():
        raise SystemExit(f"Unexpected exit codes {status} or diagnostics ({errors.tell()} bytes)")
    return output, wall, round(cpu * 1e6)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=31)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--jutils", type=Path, default=Path.home() / ".local/bin/jutils")
    parser.add_argument("--before", type=Path, help="include a baseline JUtils executable")
    args = parser.parse_args()
    tools = {"jutils": str(args.jutils.resolve()), "cat": "/bin/cat"}
    for name in ("sort", "head", "sed", "grep", "find", "wc", "awk"):
        tools[name] = "/usr/bin/" + name
    for name in ("gcat", "gsort", "ghead", "gsed", "ggrep", "gwc", "gfind",
                 "uu-head", "uu-tail", "uu-nl", "uu-wc", "uu-sort", "rg", "fd"):
        tools[name] = shutil.which(name)
        if not tools[name]:
            raise SystemExit(f"Missing {name}")
    meta = {
        "utc": datetime.now(timezone.utc).isoformat(),
        "machine": sp.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
        "macOS": platform.mac_ver()[0], "python": platform.python_version(),
        "revision": args.revision, "rounds": args.rounds,
        "load_average": [round(n, 1) for n in os.getloadavg()], "versions": {},
        "sha256": {}, "tasks": {},
    }
    for name, path in tools.items():
        meta["sha256"][name] = hashlib.sha256(Path(path).read_bytes()).hexdigest()
        if name == "jutils":
            continue
        if path.startswith(("/usr/bin/", "/bin/")):
            version = sp.check_output(["what", path], text=True).split("PROJECT:")[1].split()[0]
        else:
            version = sp.check_output([path, "--version"], text=True).splitlines()[0].replace(path, name)
        meta["versions"][name] = version
    if args.before:
        meta["sha256"]["before"] = hashlib.sha256(args.before.read_bytes()).hexdigest()
    rng = random.Random(42)
    with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryFile() as errors:
        env = {"PATH": "/usr/bin:/bin", "HOME": folder, "TMPDIR": folder}
        root = Path(folder)
        with open("utility-rounds.csv", "w", newline="") as f:
            csvout = csv.writer(f, lineterminator="\n")
            csvout.writerow(["task", "round", "order", "tool", "wall_us", "cpu_us"])
            for task, expected, variants in cases(root):
                runs = {}
                for label, command in variants.items():
                    pipeline = []
                    for stage in command.split(" | "):
                        name, *argv = shlex.split(stage)
                        child_env = dict(env, LC_ALL="C") if name == "jutils" else env
                        pipeline.append(([tools[name], *argv], child_env))
                    runs[label] = pipeline
                if args.before:
                    # Use identical arguments, downstream stages and environment.
                    (argv, child_env), *tail = runs["JUtils"]
                    runs["Before"] = [([str(args.before.resolve()), *argv[1:]], child_env), *tail]
                values = {k: [] for k in runs}
                for i in range(args.rounds + 1):
                    order = list(runs)
                    rng.shuffle(order)
                    for position, label in enumerate(order):
                        output, wall, cpu = run(runs[label], root, errors)
                        if output != expected:
                            raise SystemExit(f"{task} {label} round {i}: mismatch at {output[:64]!r}")
                        if i:
                            values[label].append(wall)
                            csvout.writerow([task, i, position, label, wall, cpu])
                medians = {key: statistics.median(v) for key, v in values.items()}
                meta["tasks"][task] = {
                    "commands": variants, "stdout_sha256": hashlib.sha256(expected).hexdigest(),
                    "bytes": len(expected), "median_us": medians,
                }
                print(task, medians, flush=True)
    Path("utility-results.json").write_text(json.dumps(meta, indent=2) + "\n")


if __name__ == "__main__":
    main()
