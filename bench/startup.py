"""First wave on a new executable inode, followed by a warm wave on the same file."""

import csv
import fcntl
import math
import os
import statistics
import sys
import tempfile
from pathlib import Path

from run import ROOT, J, measure

writer = csv.writer(sys.stdout, lineterminator="\n")
writer.writerow(
    [
        "variant",
        "jobs",
        "wave",
        "samples",
        "per_sec",
        "p50_ms",
        "p95_ms",
        "mean_cpu_ms",
        "max_rss_bytes",
    ]
)
with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
    empty = Path(tmp) / "empty"
    empty.touch()
    for jobs in [1, 8, 16, 30]:
        samples = {}
        for i in range(20):
            dest = Path(tmp) / f"JUtils-{jobs}-{i}"
            with dest.open("xb") as f:
                fcntl.fcntl(f, fcntl.F_NOCACHE, 1)
                f.write(Path(J).read_bytes())
                f.flush()
                os.fsync(f.fileno())
            dest.chmod(0o700)
            for wave in ["fresh", "warm"]:
                samples.setdefault(wave, []).append(
                    measure(jobs, 1, "/dev/null", [dest, "cat", empty])
                )
            dest.unlink()
        for wave, runs in samples.items():
            ms, cpu, rss = zip(*(r for _, rows in runs for r in rows))
            writer.writerow(
                [
                    "JUtils",
                    jobs,
                    wave,
                    len(ms),
                    round(len(ms) / sum(t for t, _ in runs), 3),
                    round(statistics.median(ms), 4),
                    round(sorted(ms)[math.ceil(0.95 * len(ms)) - 1], 4),
                    round(statistics.mean(cpu), 4),
                    int(max(rss)),
                ]
            )
