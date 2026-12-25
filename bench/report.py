"""Render the M4 chart and tables from the checked-in data. Run after refreshing the CSVs."""

import csv
from pathlib import Path
from shlex import join

from run import COUNTERS, EXTRA, FILTERS, RECORDS, SCANS, SLICES, WORDS

HERE = Path(__file__).resolve().parent


def load(filename):
    with (HERE / filename).open() as f:
        return list(csv.DictReader(f))


rows = load("m4.csv") + load("m4-large.csv") + load("m4-records.csv")
scan_rows = load("m4-filters.csv") + load("m4-slices.csv") + load("m4-fields-large.csv")
for suite in ("scans", "words"):
    scan_rows += load(f"m4-{suite}.csv") + load(f"m4-{suite}-parallel.csv")
data = {
    (r["case"], r["variant"], int(r["jobs"])): r
    for r in rows + scan_rows + load("m4-extra.csv") + load("m4-parallel.csv")
    + load("m4-counts.csv") + load("m4-dense.csv")
}


def rate(name, label, jobs=1):
    return float(data[name, label, jobs]["per_sec"])


def factor(name, base, jobs=1, key="JUtils"):
    return f"{rate(name, key, jobs) / rate(name, base, jobs):.2f}×"


def best_rival(name, jobs):
    candidates = ("BSD", "GNU", "uutils", "rg", "fd")
    measured = [label for label in candidates if (name, label, jobs) in data]
    return max(measured, key=lambda label: rate(name, label, jobs))


def best_factor(name, jobs=1):
    return factor(name, best_rival(name, jobs), jobs)


def value(name, label):
    return f"{rate(name, label):,.1f}" if (name, label, 1) in data else "—"


def render_chart(name, title, filename):
    # Use one zero-based scale for both series and all concurrency levels.
    jobs = (1, 8, 16, 30)
    peak = max(rate(name, key, n) for n in jobs for key in ("JUtils", best_rival(name, n)))
    limit = 500 * (int(peak / 500) + 1)
    svg = [
        f"""<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="474" viewBox="0 0 1000 474" role="img" aria-labelledby="title desc">
<title id="title">{title}</title>
<desc id="desc">Files per second on Apple M4. Paired bars compare JUtils with the fastest rival at 1, 8, 16 and 30 concurrent jobs.</desc>
<rect width="1000" height="474" rx="18" fill="#090e1b"/>
<g font-family="Inter, -apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif" fill="#f5f8ff">
<text x="34" y="48" font-size="28" font-weight="700">{title}</text>
<text x="34" y="79" font-size="18" fill="#becadc">Files per second · Higher is better</text>
<rect x="578" y="35" width="15" height="15" rx="3" fill="#b9a4ff"/>
<rect x="578" y="64" width="15" height="15" rx="3" fill="#8596b1"/>
<g font-size="18"><text x="605" y="49">JUtils on Apple M4</text>
<text x="605" y="78">Fastest rival at each job count</text></g>
<path d="M34 107H966" stroke="#2b384d"/>
<g font-size="15" font-weight="600" letter-spacing="1.4" fill="#aabace">
<text x="34" y="139">JOBS</text><text x="966" y="139" text-anchor="end">SPEEDUP</text></g>"""
    ]
    for i in range(6):
        x = 124 + 137 * i
        svg.append(
            f'<path d="M{x} 155V440" stroke="#273246"/><text x="{x}" y="139" text-anchor="middle" font-size="16" fill="#b8c8dc">{i * limit // 5}</text>'
        )
    for i, n in enumerate(jobs):
        y = 163 + 74 * i
        svg.append(
            f'<text x="57" y="{y + 29}" text-anchor="middle" font-size="24" font-weight="600">{n}</text>'
        )
        series = (("JUtils", "#b9a4ff"), (best_rival(name, n), "#8596b1"))
        for j, (key, color) in enumerate(series):
            value = rate(name, key, n)
            width = 685 * value / limit
            top = y + 26 * j
            svg.append(
                f'<rect x="124" y="{top}" width="{width:.2f}" height="18" rx="4" fill="{color}"/>'
                f'<text x="{134 + width:.2f}" y="{top + 16}" font-size="18" fill="{color}">{value:.2f}</text>'
            )
        gain = best_factor(name, n)
        svg.append(
            f'<text x="966" y="{y + 30}" text-anchor="end" fill="#b9a4ff" font-size="25" font-weight="700">{gain}</text>'
        )
    svg.append("</g></svg>")
    (HERE / filename).write_text("\n".join(svg) + "\n")


render_chart("awk-code", "awk · Count source records", "counts.svg")
render_chart("byte-range", "cut -b · Extract bytes 8 to 19", "slices.svg")
render_chart("strip-cr", "tr -d · Remove carriage returns", "filters.svg")

lines = []


def table(headers, body):
    lines.append("| " + " | ".join(headers) + " |")
    lines.append("| --- |" + " ---: |" * (len(headers) - 1))
    for row in body:
        lines.append("| " + " | ".join(row) + " |")
    lines.append("")


def command_table(cases):
    table(
        ["Command", "BSD", "GNU", "uutils", "rg", "Previous", "JUtils", "vs best", "1 job", "8 jobs", "16 jobs", "30 jobs"],
        [
            [
                "`" + join(argv) + "`",
                *(value(name, v) for v in ("BSD", "GNU", "uutils", "rg", "previous", "JUtils")),
                best_factor(name),
                *(factor(name, "previous", n) for n in (1, 8, 16, 30)),
            ]
            for name, argv in cases.items()
        ],
    )


table(
    ["Command", "BSD", "GNU", "rg", "Previous", "JUtils", "vs best", "1 job", "8 jobs", "16 jobs", "30 jobs"],
    [
        [
            "`" + join(argv) + "`",
            *(value(name, v) for v in ("BSD", "GNU", "rg", "previous", "JUtils")),
            best_factor(name),
            *(factor(name, "previous", n) if (name, "previous", n) in data else "—"
              for n in (1, 8, 16, 30)),
        ]
        for name, argv in COUNTERS.items()
    ],
)
lines.extend([
    "## Earlier measurements at d76c37b",
    "",
    "These [byte ranges and filters](https://github.com/JudeMurphy/JUtils/blob/d76c37b/README.md#measurements) compare d76c37b with 99627ec. Timed output went to `/dev/null`. The ratios in the last four columns use 99627ec as the baseline.",
    "",
    "![Extracting bytes 8 to 19 at 1, 8, 16 and 30 jobs.](bench/slices.svg)",
    "",
    "[Source file data](bench/m4-slices.csv) · [Large file data](bench/m4-fields-large.csv)",
    "",
])
command_table(SLICES)
lines.extend([
    "## Earlier measurements at 99627ec",
    "",
    "The next table compares [99627ec](https://github.com/JudeMurphy/JUtils/commit/99627ec) with 9a52469. The final four columns are relative to 9a52469. Both tr tests use regular files on stdin, including a 1.78 MiB CRLF copy. GNU and uutils uniq use different count padding and were excluded.",
    "",
    "[Filter results](bench/m4-filters.csv) · [Carriage return chart](bench/filters.svg)",
    "",
])
command_table(FILTERS)
lines.extend(
    [
        "## Earlier measurements at 9a52469",
        "",
        "The next table compares [9a52469](https://github.com/JudeMurphy/JUtils/commit/9a52469) with 06f9721. The last four columns report throughput relative to 06f9721. The 112 MiB log ran at one job only. Only BSD wc matched the output padding.",
        "",
        "[Search](bench/m4-scans.csv) · [Parallel search](bench/m4-scans-parallel.csv) · [Word counts](bench/m4-words.csv) · [Parallel word counts](bench/m4-words-parallel.csv) · [Chart](bench/search.svg)",
        "",
    ]
)
scans = []
for tool, cases in (("grep", SCANS), ("wc", WORDS)):
    for name, argv in cases.items():
        scans.append(
            [
                "`" + join([tool, *argv]) + "`",
                *(value(name, v) for v in ("BSD", "GNU", "rg", "previous", "JUtils")),
                best_factor(name),
                *(factor(name, "previous", n) if (name, "previous", n) in data else "—"
                  for n in (1, 8, 16, 30)),
            ]
        )
table(
    ["Command", "BSD", "GNU", "rg", "Previous", "JUtils", "vs best", "1 job", "8 jobs", "16 jobs", "30 jobs"],
    scans,
)
lines.extend(
    [
        "## Earlier measurements at 06f9721",
        "",
        "The chart and tables below compare [06f9721](https://github.com/JudeMurphy/JUtils/commit/06f9721) with 39e70c5 and the tools available on the same M4. They predate the search and word counting changes above.",
        "",
        "![JUtils batch throughput versus BSD tools and Apple Git at 1, 8, 16 and 30 jobs.](bench/throughput.svg)",
        "",
        "[Full matrix](bench/m4.csv) · [Additional forms](bench/m4-extra.csv) · [Parallel runs](bench/m4-parallel.csv) · [Large files](bench/m4-large.csv) · [Records](bench/m4-records.csv) · [Startup](bench/m4-startup.csv)",
        "",
    ]
)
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
                for v in ("BSD", "direct", "previous-batch", "JUtils", "batch")
            ),
            factor("sequence", "BSD", jobs, "batch"),
            factor("sequence", "previous-batch", jobs, "batch"),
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
        "Previous batch",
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
        "### Seven file operations without Git",
        "",
        "The same workflow with both Git reads removed. One batch contains grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. Rates count complete workflows per second. The comparison uses the stock macOS utilities.",
        "",
    ]
)
table(
    ["Jobs", "BSD", "Separate", "Batch", "Batch vs BSD", "Batch vs previous"],
    [
        [
            str(n),
            *(f"{rate('files', v, n):,.2f}" for v in ("BSD", "JUtils", "batch")),
            factor("files", "BSD", n, "batch"),
            factor("files", "previous-batch", n, "batch"),
        ]
        for n in (1, 8, 16, 30)
    ],
)

lines.extend(
    [
        "### Literal substitutions, delimited fields and unique sorting",
        "",
        "Rates are invocations per second at one job on the 1.75 MiB fixture. Ratios compare JUtils with the fastest available competitor at **each** job count. The previous JUtils release delegated all three forms to macOS.",
        "",
    ]
)
records = []
for name, argv in RECORDS.items():
    records.append(
        [
            "`" + join(argv) + "`",
            *(value(name, v) for v in ("BSD", "GNU", "uutils", "JUtils")),
            factor(name, "previous"),
            *(best_factor(name, jobs) for jobs in (1, 8, 16, 30)),
        ]
    )
table(
    ["Command", "BSD", "GNU", "uutils", "JUtils", "vs previous", "1 job", "8 jobs", "16 jobs", "30 jobs"],
    records,
)

lines.extend(
    [
        "### Changes since 39e70c5",
        "",
        "Each ratio divides current throughput by previous JUtils throughput for **identical arguments and invocation modes**. A ratio below 1.00× is a regression in this run. Small differences can reflect noise. The Git rows use the Xcode and PATH wrappers respectively.",
        "",
    ]
)
comparisons = []
for name in dict.fromkeys(r["case"] for r in rows):
    comparisons.append((name, name, "JUtils", "previous"))
    if name.startswith("git-"):
        comparisons.append((name + " (PATH)", name, "pass", "previous-pass"))
    if name in ("files", "sequence"):
        comparisons.append((name + " (batch)", name, "batch", "previous-batch"))
table(
    ["Workload", "1 job", "8 jobs", "16 jobs", "30 jobs"],
    [
        [
            label,
            *(
                factor(name, old, j, key) if (name, old, j) in data else "—"
                for j in (1, 8, 16, 30)
            ),
        ]
        for label, name, key, old in comparisons
    ],
)

# Keep the initial two outliers in the table and report the longer checks separately.
tr = {r["variant"]: float(r["per_sec"]) for r in load("m4-tr16-repeat.csv")}
seq = {r["variant"]: float(r["per_sec"]) for r in load("m4-sequence8-repeat.csv")}
lines.extend(
    [
        "Two measurements fell well below the previous release. In longer repeats, "
        f"[`tr` at 16 jobs](bench/m4-tr16-repeat.csv) reached {tr['JUtils']/tr['previous']:.2f}× "
        "the previous throughput over 1,120 invocations per variant. The "
        f"[unbatched sequence at 8 jobs](bench/m4-sequence8-repeat.csv) reached {seq['JUtils']/seq['previous']:.2f}× "
        "over 280 sequences per variant. The table retains the original runs.",
        "",
        "### Additional command forms",
        "",
        "The three rates and peak RSS use one job. The ratios compare current throughput with previous JUtils at each job count. The last three rows stress line counting with a newline-only file.",
        "",
    ]
)
table(
    [
        "Command",
        "BSD/s",
        "Previous/s",
        "JUtils/s",
        "1 job",
        "8 jobs",
        "16 jobs",
        "30 jobs",
        "Peak RSS",
    ],
    [
        [
            "`" + join(argv) + (" < code" if name == "tr-upper" else "") + "`",
            *(value(name, v) for v in ("BSD", "previous", "JUtils")),
            *(factor(name, "previous", j) for j in (1, 8, 16, 30)),
            f"{int(data[name, 'JUtils', 1]['max_rss_bytes']) / 2**20:.1f} MiB",
        ]
        for name, argv in EXTRA.items()
    ],
)

lines.extend(
    [
        "### Utility throughput",
        "",
        "The first five result columns are invocations per second at one job. The first ratio compares JUtils with the fastest listed rival at one job. The last four compare JUtils with BSD at each concurrency. The search column uses ripgrep for grep and fd for find. A dash means no comparable measurement.",
        "",
    ]
)
utility = []
for name in dict.fromkeys(r["case"] for r in rows):
    if (
        name.startswith(("git-", "large-"))
        or name in ("sequence", "files", "startup")
        or name in RECORDS
    ):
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
            best_factor(name),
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
        "vs best",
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
    ["Tool", "BSD", "JUtils", "GNU", "uutils", "ripgrep", "vs BSD", "vs best"],
    [
        [
            name[6:],
            *(value(name, v) for v in ("BSD", "JUtils", "GNU", "uutils", "rg")),
            factor(name, "BSD"),
            best_factor(name),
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
