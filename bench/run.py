"""macOS process benchmark. Run from the checkout after building the release and measure example."""

import argparse
import csv
import math
import os
import random
import shutil
import statistics
import subprocess as sp
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
J = str(Path(os.getenv("JUTILS", ROOT / "target/release/jutils")).resolve())
MEASURE = ROOT / "target/release/examples/measure"
APPLE = "/usr/bin/git"
XCODE = "/Applications/Xcode.app/Contents/Developer/usr/bin/git"
GIT = shutil.which("git")
ENV = {
    "PATH": os.environ["PATH"],
    "LC_ALL": "C",
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_PAGER": "cat",
    "GIT_OPTIONAL_LOCKS": "0",
    "GIT_AUTHOR_DATE": "2025-01-01T00:00:00Z",
    "GIT_COMMITTER_DATE": "2025-01-01T00:00:00Z",
}
COMMANDS = {
    "grep": ["-aF", "needle", "code"],
    "cut": ["-d", ":", "-f", "2", "code"],
    "head": ["-n", "100", "code"],
    "tail": ["-n", "100", "code"],
    "cat": ["code"],
    "sed": ["-n", "30,100p", "code"],
    "ls": ["-1", "tree"],
    "find": ["tree", "-maxdepth", "1", "-type", "f", "-print"],
    "wc": ["-l", "lines"],
    "sort": ["code"],
    "uniq": ["code"],
    "tr": [":", ","],
    "awk": ["{print $1}", "code"],
}
READS = dict(
    status=["--porcelain"],
    diff=["--", "code"],
    log=["-1", "--format=%s"],
    show=["HEAD:code"],
    grep=["-F", "needle", "--", "code"],
    **{"cat-file": ["-p", "HEAD:code"]},
)

# Keep newly accelerated forms separate from the established workloads.
RECORDS = {
    "substitute": ["sed", "s/needle/ready/g", "code"],
    "column": ["awk", "-F:", "{print $2}", "code"],
    "unique": ["sort", "-u", "code"],
}

EXTRA = {
    "grep-count": ["grep", "-Fc", "needle", "large"],
    "cut-attached": ["cut", "-d:", "-f2", "code"],
    "head-deep": ["head", "-n", "450000", "large"],
    "tail-deep": ["tail", "-n", "450000", "large"],
    "cat-number": ["cat", "-n", "code"],
    "sed-deep": ["sed", "-n", "450000,450001p", "large"],
    "ls-all": ["ls", "-1A", "wide"],
    "find-default": ["find", "wide", "-maxdepth", "1", "-type", "f"],
    "wc-words": ["wc", "-w", "code"],
    "wc-default": ["wc", "code"],
    "sort-large": ["sort", "large"],
    "uniq-large": ["uniq", "large"],
    "tr-upper": ["tr", "a-z", "A-Z"],
    "awk-large": ["awk", "{print $1}", "large"],
    "head-dense": ["head", "-n", "9000000", "lines"],
    "tail-dense": ["tail", "-n", "9000000", "lines"],
    "sed-dense": ["sed", "-n", "9000000,9000100p", "lines"],
}
COUNTERS = {
    f"{tool}-{file}": [tool, *args, file]
    for file in ("code", "lines")
    for tool, args in (("awk", ["END {print NR}"]), ("sed", ["-n", "$="]), ("grep", ["-c", "^"]))
}
COUNTERS.update({
    "fold-code": ["grep", "-i", "NeEDLe", "code"],
    "fold-large": ["grep", "-ic", "NeEDLe", "large"],
})
SLICES = {
    "invert": ["grep", "-v", "needle", "code"],
    "invert-count": ["grep", "-vc", "needle", "code"],
    "invert-number": ["grep", "-vn", "needle", "code"],
    "byte-range": ["cut", "-b", "8-19", "code"],
    "char-suffix": ["cut", "-c", "8-", "code"],
    "field": ["cut", "-d:", "-f2", "code"],
    "byte-head": ["head", "-c", "4096", "code"],
    "byte-tail": ["tail", "-c", "4096", "code"],
    "one-line": ["sed", "-n", "16000p", "code"],
    "field-awk": ["awk", "-F:", "{print $2}", "code"],
    "field-big": ["cut", "-d:", "-f2", "large"],
    "field-awk-big": ["awk", "-F:", "{print $2}", "large"],
}
FILTERS = {
    "fold": ["grep", "-i", "NeEDLe", "code"],
    "fold-count": ["grep", "-ic", "NeEDLe", "code"],
    "fold-number": ["grep", "-in", "NeEDLe", "code"],
    "number-all": ["grep", "-n", "module", "code"],
    "number-cat": ["cat", "-n", "code"],
    "count-uniq": ["uniq", "-c", "code"],
    "delete": ["tr", "-d", ":"],
    "strip-cr": ["tr", "-d", r"\r"],
}
SCANS = {
    "plain": ["needle", "code"],
    "number": ["-n", "needle", "code"],
    "count": ["-c", "needle", "code"],
    "fixed-count": ["-Fc", "needle", "large"],
    "fixed-number": ["-Fn", "needle", "large"],
    "stream": ["-aF", "needle", "large"],
}
WORDS = {
    f"{name}-{file}": [*flags, file]
    for name, flags in (("words", ["-w"]), ("counts", []))
    for file in ("code", "large", "logs")
}


def fixture():
    Path("tree").mkdir()
    for i in range(512):
        Path(f"tree/file{i:03}.rs").touch()
    rng = random.Random(71)
    with open("code", "wb") as f:
        for i in range(16384):
            kind = "needle" if i % 127 == 0 else "source"
            line = f"{kind} module_{rng.randrange(20000):05}:pub fn read_{i:05}() -> usize {{ 42 }}\n"
            f.write(line.encode() * 2)
    Path("lines").write_bytes(b"\n" * 10000000)
    Path("empty").touch()
    with open("large", "wb") as f:
        f.writelines(Path("code").read_bytes() for _ in range(16))
    for args in (
        ["init", "-q"],
        ["add", "code", "tree"],
        [
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=test",
            "commit",
            "-qm",
            "fixture",
        ],
    ):
        sp.run([GIT, *args], check=True, env=ENV)
    with open("code", "ab") as f:
        f.write(b"changed module:end\n")


def which(name):
    local = list((ROOT / "target/competitors").glob(f"*/*/bin/{name}"))
    return str(local[0]) if len(local) == 1 else shutil.which(name)


def plans():
    yield "startup", {"BSD": ["/bin/cat", "empty"], "JUtils": [J, "cat", "empty"]}
    for cmd, args in COMMANDS.items():
        native = ("/bin/" if cmd in ("ls", "cat") else "/usr/bin/") + cmd
        variants = {"BSD": [native, *args], "JUtils": [J, cmd, *args]}
        for label, prefix in [("GNU", "g"), ("uutils", "uu-")]:
            other = which(prefix + cmd)
            if other and cmd != "wc":
                variants[label] = [other, *args]
        if cmd == "grep" and which("rg"):
            variants["rg"] = [
                which("rg"),
                "--no-config",
                "--no-heading",
                "--no-filename",
                "--color=never",
                "-aF",
                "needle",
                "code",
            ]
        if cmd == "find" and which("fd"):
            variants["fd"] = [
                which("fd"),
                "-j1",
                "--hidden",
                "--no-ignore",
                "--color",
                "never",
                "--max-depth",
                "1",
                "--type",
                "f",
                ".",
                "tree",
            ]
        yield cmd, variants
    yield (
        "pipeline",
        {
            "BSD": [
                "/bin/cat",
                "code",
                "|",
                "/usr/bin/grep",
                "-aF",
                "needle",
                "|",
                "/usr/bin/wc",
                "-l",
            ],
            "JUtils": [
                J,
                "pipe",
                "cat",
                "code",
                "::",
                "grep",
                "-aF",
                "needle",
                "::",
                "wc",
                "-l",
            ],
        },
    )
    for cmd, args in READS.items():
        variants = {
            "Apple": [APPLE, cmd, *args],
            "JUtils": [J, "apple-git", cmd, *args],
            "PATH": [GIT, cmd, *args],
            "pass": [J, "git", cmd, *args],
        }
        if Path(XCODE).is_file():
            variants["Xcode"] = [XCODE, cmd, *args]
        yield "git-" + cmd, variants


def verify(plan, input_file):
    # Check all stage statuses and stderr outside timing. No shell expansion.
    if ";" in plan:
        end = plan.index(";")
        return verify(plan[:end], input_file) + verify(plan[end + 1 :], input_file)
    procs = []
    with open(input_file, "rb") as source:
        stdin = source
        while plan:
            end = plan.index("|") if "|" in plan else len(plan)
            proc = sp.Popen(
                plan[:end], env=ENV, stdin=stdin, stdout=sp.PIPE, stderr=sp.PIPE
            )
            if stdin != source:
                stdin.close()
            stdin = proc.stdout
            procs.append(proc)
            plan = plan[end + 1 :]
        data, err = proc.communicate(timeout=30)
        if proc.returncode or err:
            raise RuntimeError((proc.args, proc.returncode, err))
        for child in procs[:-1]:
            err = child.stderr.read()
            if child.wait(timeout=30) or err:
                raise RuntimeError((child.args, child.returncode, err))
    return data


def measure(jobs, rounds, input_file, plan, drain=False):
    flags = ["--drain"] if drain else []
    raw = sp.check_output(
        [MEASURE, str(jobs), str(rounds), input_file, *flags, *plan], env=ENV, text=True
    )
    elapsed, *rows = raw.splitlines()
    return float(elapsed), [tuple(map(float, r.split())) for r in rows]


def run(args, writer):
    matrix = dict(plans())
    if args.large:
        matrix = {
            "large-" + cmd: {
                key: ["large" if x == "code" else x for x in plan]
                for key, plan in matrix[cmd].items()
            }
            for cmd in ("grep", "cut", "tr", "sed")
        }
    elif args.scans or args.words:
        if args.words:
            with open("logs", "wb") as dest:
                for _ in range(4):
                    with open("large", "rb") as src:
                        shutil.copyfileobj(src, dest)
        tool, cases = ("wc", WORDS) if args.words else ("grep", SCANS)
        matrix = {
            name: {
                label: plan[: -len(COMMANDS[tool])] + argv
                for label, plan in matrix[tool].items()
            }
            for name, argv in cases.items()
        }
    elif args.records or args.filters or args.slices or args.counters:
        if args.filters:
            Path("crlf").write_bytes(Path("code").read_bytes().replace(b"\n", b"\r\n"))
        cases = COUNTERS if args.counters else SLICES if args.slices else FILTERS if args.filters else RECORDS
        matrix = {
            name: {
                label: plan[: -len(COMMANDS[tool])] + argv
                for label, plan in matrix[tool].items()
                # GNU and uutils uniq use a wider count column.
                if name != "count-uniq" or label in ("BSD", "JUtils")
            }
            for name, (tool, *argv) in cases.items()
        }
    elif args.extra:
        Path("wide").mkdir()
        for i in range(8192):
            Path(f"wide/module_{i}.rs").touch()
        matrix = {
            name: {"BSD": [matrix[tool]["BSD"][0], *argv], "JUtils": [J, tool, *argv]}
            for name, (tool, *argv) in EXTRA.items()
        }
    else:
        reads = ["grep", "head", "sed", "cut", "tail", "find", "pipeline"]

        def join(names, variant):
            plan = []
            for name in names:
                if plan:
                    plan.append(";")
                plan.extend(matrix[name][variant])
            return plan

        batch = [J, "batch"]
        for name in reads:
            if len(batch) > 2:
                batch.append(":::")
            batch.extend(matrix[name]["JUtils"][1:])
        matrix["files"] = {
            "BSD": join(reads, "BSD"),
            "JUtils": join(reads, "JUtils"),
            "batch": batch,
        }
        git = ["git-status", "git-diff"]
        matrix["sequence"] = {}
        for key, git_variant, file_variant in [
            ("BSD", "Apple", "BSD"),
            ("direct", "Xcode" if Path(XCODE).is_file() else "Apple", "BSD"),
            ("JUtils", "JUtils", "JUtils"),
            ("batch", "JUtils", "batch"),
        ]:
            matrix["sequence"][key] = (
                join(git, git_variant) + [";"] + matrix["files"][file_variant]
            )
    if args.counters and (not args.only or {"head-batch", "tail-batch"}.intersection(args.only)):
        # Independent excerpts from separate files. Keep native process creation
        # out of this test of the two batch implementations.
        paths = [f"part-{i}" for i in range(64)]
        sample = Path("code").read_bytes()
        for i, path in enumerate(paths):
            Path(path).write_bytes(sample[i * 112:i * 112 + 256 * 1024])
        for tool in ("head", "tail"):
            batch = [J, "batch"]
            expected = bytearray()
            for path in paths:
                if len(batch) > 2:
                    batch.append(":::")
                batch.extend([tool, path])
                expected.extend(verify([f"/usr/bin/{tool}", path], "/dev/null"))
            if verify(batch, "/dev/null") != expected:
                raise ValueError(f"{tool} batch differs from BSD")
            matrix[f"{tool}-batch"] = {"JUtils": batch}
    if args.baseline:
        for variants in matrix.values():
            for label, old in (
                ("JUtils", "previous"),
                ("batch", "previous-batch"),
                ("pass", "previous-pass"),
            ):
                if label in variants:
                    variants[old] = [
                        str(args.baseline) if x == J else x for x in variants[label]
                    ]

    rng = random.Random(431)
    for name, variants in matrix.items():
        input_file = {"tr": "code", "tr-upper": "code", "large-tr": "large", "delete": "code", "strip-cr": "crlf"}.get(
            name, "/dev/null"
        )
        if args.only and name not in args.only and "sequence" not in args.only:
            continue
        first = {}
        for label, plan in variants.items():
            # A first observation per plan, without claiming OS cache eviction.
            first[label] = measure(1, 1, input_file, plan, args.counters)[1][0][0]
            value = verify(plan, input_file)
            if name == "find":
                value = sorted(value.splitlines())
            if label == next(iter(variants)):
                expected = value
            elif value != expected:
                raise ValueError((name, label, str(value[:80]), str(expected[:80])))
        if args.only and name not in args.only:
            continue
        for jobs in args.jobs:
            batches = {k: [] for k in variants}
            order = list(variants)
            for _ in range(args.batches):
                rng.shuffle(order)
                for label in order:
                    rounds = max(args.rounds, math.ceil(10 / jobs))
                    batches[label].append(
                        measure(jobs, rounds, input_file, variants[label], args.counters)
                    )
            rates = {}
            for label, series in batches.items():
                samples = [x for _, rows in series for x in rows]
                latency, cpu, rss = zip(*samples)
                rates[label] = len(samples) / sum(t for t, _ in series)
                writer.writerow(
                    [
                        name,
                        label,
                        jobs,
                        len(samples),
                        round(first[label], 4),
                        round(rates[label], 3),
                        round(statistics.median(latency), 4),
                        round(sorted(latency)[math.ceil(0.95 * len(latency)) - 1], 4),
                        round(statistics.mean(cpu), 4),
                        int(max(rss)),
                    ]
                )
            print(
                name,
                jobs,
                " ".join(f"{k}={v:.1f}" for k, v in rates.items()),
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--jobs", nargs="+", type=int, default=[1, 8, 16, 30])
    parser.add_argument("--batches", type=int, default=3)
    parser.add_argument("--rounds", type=int, default=2)
    suite = parser.add_mutually_exclusive_group()
    suite.add_argument("--counters", action="store_true")
    suite.add_argument("--filters", action="store_true")
    suite.add_argument("--slices", action="store_true")
    suite.add_argument("--scans", action="store_true")
    suite.add_argument("--words", action="store_true")
    suite.add_argument("--records", action="store_true")
    suite.add_argument("--large", action="store_true")
    suite.add_argument(
        "--extra",
        action="store_true",
        help="Additional flags, large records and deep ranges",
    )
    parser.add_argument(
        "--baseline", type=Path, help="Previous JUtils binary for paired comparisons"
    )
    parser.add_argument("--only", nargs="+")
    parser.add_argument("--out", type=Path, default=ROOT / "target/bench.csv")
    args = parser.parse_args()
    if args.baseline:
        args.baseline = args.baseline.resolve(strict=True)
    with (
        args.out.open("w") as output,
        tempfile.TemporaryDirectory(dir=ROOT / "target") as folder,
    ):
        writer = csv.writer(output, lineterminator="\n")
        writer.writerow(
            [
                "case",
                "variant",
                "jobs",
                "samples",
                "first_ms",
                "per_sec",
                "p50_ms",
                "p95_ms",
                "mean_cpu_ms",
                "max_rss_bytes",
            ]
        )
        os.chdir(folder)
        fixture()
        run(args, writer)
