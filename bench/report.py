"""Render the M4 tables from the checked-in data. Run after refreshing the CSVs."""

import csv
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(filename):
    with (HERE / filename).open() as f:
        return list(csv.DictReader(f))


rows = load("m4.csv") + load("m4-large.csv")
data = {(r["case"], r["variant"], int(r["jobs"])): r for r in rows}


def rate(name, label, jobs=1):
    return float(data[name, label, jobs]["per_sec"])


def factor(name, base, jobs=1, key="JUtils"):
    return f"{rate(name, key, jobs) / rate(name, base, jobs):.2f}×"


def value(name, label):
    return f"{rate(name, label):,.1f}" if (name, label, 1) in data else "—"


lines = []


def table(headers, body):
    lines.append("| " + " | ".join(headers) + " |")
    lines.append("| --- |" + " ---: |" * (len(headers) - 1))
    for row in body:
        lines.append("| " + " | ".join(row) + " |")
    lines.append("")


lines.extend(
    [
        "### Nine-command sequence",
        "",
        "Rates are complete sequences per second. All JUtils variants use `apple-git`. The last three columns show p95 latency, mean CPU time and peak child RSS for the batched sequence.",
        "",
    ]
)
sequence = []
for jobs in (1, 8, 16, 30):
    r = data["sequence", "batch", jobs]
    sequence.append(
        [
            str(jobs),
            *(
                f"{rate('sequence', v, jobs):.2f}"
                for v in ("BSD", "direct", "previous", "JUtils", "batch")
            ),
            factor("sequence", "BSD", jobs, "batch"),
            factor("sequence", "previous", jobs, "batch"),
            f"{float(r['p95_ms']):.1f} ms",
            f"{float(r['mean_cpu_ms']):.1f} ms",
            f"{int(r['max_rss_bytes']) / 2**20:.1f} MiB",
        ]
    )
table(
    [
        "Jobs",
        "BSD + Apple Git",
        "BSD + Xcode Git",
        "Previous",
        "Separate",
        "Batch",
        "vs Apple",
        "vs previous",
        "p95",
        "CPU",
        "RSS",
    ],
    sequence,
)

lines.extend(
    [
        "### Changes since 59859f6",
        "",
        "Each ratio compares current throughput with the previous binary in the same benchmark run. The file rows isolate the seven commands that run after Git. The translation rows use the same `tr : ,` invocation on both versions.",
        "",
    ]
)
table(
    ["Workload", "1 job", "8 jobs", "16 jobs", "30 jobs"],
    [
        [
            label,
            *(
                factor(name, "previous", j, key)
                if (name, "previous", j) in data
                else "—"
                for j in (1, 8, 16, 30)
            ),
        ]
        for label, name, key in [
            ("File reads, separate", "files", "JUtils"),
            ("File reads, batch", "files", "batch"),
            ("Nine commands, separate", "sequence", "JUtils"),
            ("Nine commands, batch", "sequence", "batch"),
            ("tr, 1.75 MiB", "tr", "JUtils"),
            ("tr, 28 MiB", "large-tr", "JUtils"),
        ]
    ],
)

repeat = {r["variant"]: r for r in load("m4-tr-repeat.csv")}
ratio = float(repeat["JUtils"]["per_sec"]) / float(repeat["previous"]["per_sec"])
lines.extend(
    [
        f"The 16-job `tr` ratio above was an outlier. A [longer repeat](bench/m4-tr-repeat.csv) with {int(repeat['JUtils']['samples']):,} invocations per variant measured **{ratio:.2f}×**. Use the repeat for that case.",
        "",
    ]
)

lines.extend(
    [
        "### Utility throughput",
        "",
        "The first five result columns are invocations per second at one job. Ratios compare JUtils to BSD at each concurrency. The search column uses ripgrep for grep and fd for find. A dash means no comparable measurement.",
        "",
    ]
)
utility = []
for name in dict.fromkeys(r["case"] for r in rows):
    if name.startswith(("git-", "large-")) or name in ("sequence", "files", "startup"):
        continue
    utility.append(
        [
            name,
            *(
                value(name, v)
                for v in (
                    "BSD",
                    "JUtils",
                    "GNU",
                    "uutils",
                    "fd" if name == "find" else "rg",
                )
            ),
            *(factor(name, "BSD", j) for j in (1, 8, 16, 30)),
        ]
    )
table(
    [
        "Tool",
        "BSD",
        "JUtils",
        "GNU",
        "uutils",
        "Search",
        "1 job",
        "8 jobs",
        "16 jobs",
        "30 jobs",
    ],
    utility,
)

lines.extend(
    [
        "### Git throughput",
        "",
        "All five rates are invocations per second at one job. Apple is the system launcher. Xcode and Homebrew are direct invocations. The two JUtils modes run the corresponding native Git.",
        "",
    ]
)
git = []
for name in ("status", "diff", "log", "show", "grep", "cat-file"):
    key = "git-" + name
    git.append(
        [
            name,
            *(value(key, v) for v in ("Apple", "Xcode", "JUtils", "PATH", "pass")),
            factor(key, "Apple"),
            factor(key, "Xcode"),
            factor(key, "PATH", key="pass"),
        ]
    )
table(
    [
        "Read",
        "Apple",
        "Xcode",
        "apple-git",
        "Homebrew",
        "git",
        "vs Apple",
        "vs Xcode",
        "vs Homebrew",
    ],
    git,
)

lines.extend(
    [
        "### Large file",
        "",
        "The same operations on 28 MiB with one job, in invocations per second.",
        "",
    ]
)
table(
    ["Tool", "BSD", "JUtils", "GNU", "uutils", "ripgrep", "vs BSD"],
    [
        [
            name[6:],
            *(value(name, v) for v in ("BSD", "JUtils", "GNU", "uutils", "rg")),
            factor(name, "BSD"),
        ]
        for name in ("large-grep", "large-cut", "large-tr", "large-sed")
    ],
)

lines.extend(
    [
        "### Startup",
        "",
        "Median wall time in milliseconds for an empty-file copy. Fresh uses a newly written executable for each wave. Repeat immediately reuses that path. The installed columns use the main matrix.",
        "",
    ]
)
startup = {
    (r["variant"], int(r["jobs"]), r["wave"]): float(r["p50_ms"])
    for r in load("m4-startup.csv")
}
table(
    [
        "Jobs",
        "JUtils fresh",
        "JUtils repeat",
        "BSD installed warm",
        "JUtils installed warm",
    ],
    [
        [
            str(jobs),
            *(f"{startup['JUtils', jobs, w]:.3f}" for w in ("fresh", "warm")),
            *(
                f"{float(data['startup', v, jobs]['p50_ms']):.3f}"
                for v in ("BSD", "JUtils")
            ),
        ]
        for jobs in (1, 8, 16, 30)
    ],
)

readme = HERE.parent / "README.md"
before, rest = readme.read_text().split("<!-- results -->")
_, after = rest.split("<!-- end results -->")
readme.write_text(
    before
    + "<!-- results -->\n\n"
    + "\n".join(lines)
    + "\n<!-- end results -->"
    + after
)
