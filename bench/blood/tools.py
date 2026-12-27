"""Whole-command comparisons against the unpatched Rust executable."""
import os
import random
import statistics
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryFile

rng = random.Random(25)


def measure(tool, *args):
    samples = [[], []]
    commands = [["./b" + tool, *args], [sys.argv[1], tool, *args]]
    reference = None
    for i in range(-1, 30):
        order = rng.sample([0, 1], 2) if i < 1 or i % 2 == 0 else order[::-1]
        for j in order:
            env = dict(os.environ, LANG="C")
            if j and tool != "sort":
                env["LC_ALL"] = "C"
            with TemporaryFile() as out, TemporaryFile() as err:
                start = time.perf_counter_ns()
                p = subprocess.run(commands[j], stdout=out, stderr=err, env=env)
                ms = (time.perf_counter_ns() - start) / 1e6
                out.seek(0)
                err.seek(0)
                result = p.returncode, out.read(), err.read()
            if reference is None:
                reference = result
            if result != reference or result[0] != int(tool == "diff") or result[2]:
                raise ValueError(commands[j])
            if i >= 0:
                samples[j].append(ms)
    print(tool, *args, "Blood/Rust ms", *(round(statistics.median(s), 3) for s in samples))


if __name__ == "__main__":
    for size in (1, 17, 100):
        n = size << 20
        name = f"log{size}"
        line = b"item=42 ok processed order xyz0123456789 abcdef\n"
        data = (line * (n // 40))[:n - 8] + b"\nNEEDLE\n"
        Path(name).write_bytes(data)
        measure("grep", "-nF", "NEEDLE", name)
        if size == 1:
            measure("sort", name)
            measure("sed", "-n", "2,12p", name)
        if size == 17:
            measure("wc", "-lc", name)
        Path("changed").write_bytes(data[:-7] + b"needle\n")
        measure("diff", name, "changed")
