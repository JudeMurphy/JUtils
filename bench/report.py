"""Render the M4 chart and tables from the checked-in data. Run after refreshing the CSVs."""

import csv
from pathlib import Path
from shlex import join

from run import COMMANDS, COUNTERS, READS

HERE = Path(__file__).resolve().parent


def load(filename):
    with (HERE / filename).open() as f:
        return list(csv.DictReader(f))


JOBS = (1, 8, 16, 30)
# Use one set of current results. Paired benchmark files can also contain controls.
data = {
    (r["case"], r["variant"], int(r["jobs"])): r
    for filename in ("m4-tools.csv", "m4-counts.csv", "m4-dense.csv")
    for r in load(filename)
    if not r["variant"].startswith("previous")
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
    peak = max(rate(name, key, n) for n in JOBS for key in ("JUtils", best_rival(name, n)))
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
    for i, n in enumerate(JOBS):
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

lines = []


def table(headers, body):
    lines.append("| " + " | ".join(headers) + " |")
    lines.append("| --- |" + " ---: |" * (len(headers) - 1))
    for row in body:
        lines.append("| " + " | ".join(row) + " |")
    lines.append("")


def section(title, description):
    lines.extend([f"### {title}", "", description, ""])


section(
    "Agent workflows",
    "Completed workflows per second. One file batch runs grep, head, sed, cut, tail, "
    "find and a cat/grep/wc pipeline. The nine-command workflow adds Git status and diff. "
    "JUtils calls `apple-git` for those reads. The ratio compares the full JUtils workflow with BSD and Apple Git. "
    "The p95 column shows JUtils latency for all nine commands.",
)
table(
    ["Jobs", "BSD files", "JUtils batch", "BSD + Apple Git", "BSD + Xcode Git",
     "JUtils + Git", "vs stock macOS", "p95"],
    [
        [
            str(n),
            *(f"{rate('files', v, n):,.1f}" for v in ("BSD", "batch")),
            *(f"{rate('sequence', v, n):,.1f}" for v in ("BSD", "direct", "batch")),
            factor("sequence", "BSD", n, "batch"),
            f"{float(data['sequence', 'batch', n]['p95_ms']):.1f} ms",
        ]
        for n in JOBS
    ],
)

section(
    "Utility throughput",
    "Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), "
    "a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured "
    "competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep "
    "for grep and fd for find. A dash means no equivalent measurement.",
)


def command_table(cases, rivals):
    rows = []
    for name, argv in cases.items():
        search = "fd" if name == "find" else "rg"
        command = join(argv) + (" < code" if name == "tr" else "")
        rows.append([
            f"`{command}`",
            value(name, "JUtils"),
            *(value(name, search if v == "Search" else v) for v in rivals),
            best_factor(name),
        ])
    table(["Command", "JUtils", *rivals, "vs best"], rows)


command_table(
    {name: [name, *args] for name, args in COMMANDS.items()},
    ["BSD", "GNU", "uutils", "Search"],
)

section(
    "Record counts and case-insensitive search",
    "Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. "
    "The `large` file contains 28 MiB. The `lines` stress test contains ten million empty lines.",
)
command_table(COUNTERS, ["BSD", "GNU", "rg"])

section(
    "Git throughput",
    "Reads per second at one job. `apple-git` calls Xcode Git directly. "
    "The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac.",
)
table(
    ["Read", "Apple Git", "Xcode Git", "`apple-git`", "Homebrew Git", "`git`"],
    [
        [
            f"`{join([name, *argv])}`",
            *(value("git-" + name, v) for v in ("Apple", "Xcode", "JUtils", "PATH", "pass")),
        ]
        for name, argv in READS.items()
    ],
)

section(
    "Startup and short reads",
    "The first four timings are median launch and empty-file copy times in milliseconds. "
    "A fresh executable and its immediate repeat share a path. Installed binaries are warm. "
    "The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.",
)
startup = {
    (r["variant"], int(r["jobs"]), r["wave"]): float(r["p50_ms"])
    for r in load("m4-counts-startup.csv")
}
table(
    [
        "Jobs",
        "JUtils fresh",
        "JUtils repeat",
        "BSD installed warm",
        "JUtils installed warm",
        "Head batches/s",
        "Tail batches/s",
    ],
    [
        [
            str(jobs),
            *(f"{startup['JUtils', jobs, w]:.3f}" for w in ("fresh", "warm")),
            *(
                f"{float(data['startup', v, jobs]['p50_ms']):.3f}"
                for v in ("BSD", "JUtils")
            ),
            *(f"{rate(name, 'JUtils', jobs):,.1f}" for name in ("head-batch", "tail-batch")),
        ]
        for jobs in JOBS
    ],
)

readme = HERE.parent / "README.md"
headline = (
    f"On an M4 MacBook Air, JUtils completed **{rate('sequence', 'batch'):.1f} nine-command workflows per second** "
    f"at one job and **{rate('sequence', 'batch', 30):.1f}** at 30 concurrent jobs. "
    "[See the workloads](#agent-workflows) or [compare all 13 tools](#utility-throughput)."
)
text = readme.read_text()
for key, content in (("headline", headline), ("results", "\n".join(lines).rstrip())):
    start, end = f"<!-- {key} -->", f"<!-- end {key} -->"
    before, rest = text.split(start)
    _, after = rest.split(end)
    text = f"{before}{start}\n\n{content}\n\n{end}{after}"
readme.write_text(text)
