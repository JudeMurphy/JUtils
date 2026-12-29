"""Compare sed ranges with resident and nonresident input pages on macOS."""
import argparse
import ctypes as c
import mmap
import os
import random
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from release50 import wave


def spawn(command, env, count):
    children = []
    with open(os.devnull, "wb") as sink:
        actions = [(os.POSIX_SPAWN_DUP2, sink.fileno(), 1)]
        start = time.perf_counter_ns()
        try:
            for _ in range(count):
                children.append(os.posix_spawn(command[0], command, env, file_actions=actions))
        finally:
            statuses = [os.waitpid(pid, 0)[1] for pid in children]
    if any(statuses):
        raise RuntimeError(statuses)
    return (time.perf_counter_ns() - start) / 1e6


def measure(data, commands, rounds, rng, env, launch):
    # Mapped read/write only for this disposable, page-aligned file. No system cache flush.
    libc = c.CDLL(None, use_errno=True)
    addr = c.c_void_p(c.addressof(c.c_char.from_buffer(data)))
    size = c.c_size_t(len(data))
    pages = (c.c_ubyte * (len(data) // mmap.PAGESIZE))()
    for clients in (1, 10, 30):
        samples = {(state, name): [] for state in ("cold", "warm") for name in commands}
        for _ in range(rounds):
            for state, name in rng.sample(list(samples), len(samples)):
                # Darwin MS_SYNC | MS_INVALIDATE on this mapping only.
                if state == "cold" and libc.msync(addr, size, 0x10 | 0x02) < 0:
                    raise OSError(c.get_errno(), "msync")
                if libc.mincore(addr, size, pages) < 0:
                    raise OSError(c.get_errno(), "mincore")
                resident = sum(x & 1 for x in pages)
                if resident != (len(pages) if state == "warm" else 0):
                    raise RuntimeError(f"{state} precondition failed: {resident}/{len(pages)} pages")
                samples[state, name].append(launch(commands[name], env, clients))
        for state in ("cold", "warm"):
            wins = sum(a < b for a, b in zip(samples[state, "after"], samples[state, "before"]))
            print(clients, state, f"{wins}/{rounds}",
                  {k: round(statistics.median(samples[state, k]), 3) for k in commands}, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--mawk", type=Path)
    parser.add_argument("--mib", type=int, choices=(4, 48), default=4)
    parser.add_argument("--launch", choices=("spawn", "barrier"), default="spawn")
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--seed", type=int, default=291795)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("uses macOS page residency and invalidation flags")
    with tempfile.TemporaryDirectory() as tmp:
        log = Path(tmp) / "sample"
        env = dict(PATH="/usr/bin:/bin", HOME=tmp, LC_ALL="en_US.UTF-8")
        rows = args.mib * 16384
        mid = rows // 2
        raw = b"".join(b"%06d" % i + b"x" * 57 + b"\n" for i in range(rows))
        log.write_bytes(raw)
        expected = raw[:192] + raw[(mid - 1) * 64:(mid + 2) * 64] + raw[-192:]
        del raw
        sed = ["-n", f"1,3p;{mid},{mid+2}p;{rows-2},{rows}p", str(log)]
        commands = {"before": [str(args.before.resolve()), "sed", *sed],
                    "after": [str(args.after.resolve()), "sed", *sed],
                    "bsd": ["/usr/bin/sed", *sed]}
        if args.mawk:
            commands["mawk"] = [str(args.mawk.resolve()),
                                f"NR<=3 || (NR>={mid} && NR<={mid+2}) || NR>={rows-2}", str(log)]
        for cmd in commands.values():
            result = subprocess.run(cmd, env=env, capture_output=True, check=True)
            if result.stdout != expected or result.stderr:
                raise ValueError(f"unexpected output from {cmd[0]}")
        with log.open("r+b") as f, mmap.mmap(f.fileno(), 0) as data:
            launch = spawn if args.launch == "spawn" else wave
            measure(data, commands, args.rounds, random.Random(args.seed), env, launch)


if __name__ == "__main__":
    main()
