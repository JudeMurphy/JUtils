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


def check_pages(data, state):
    # Mapped read/write only for this disposable, page-aligned file. No system cache flush.
    if sys.platform != "darwin" or len(data) % mmap.PAGESIZE:
        raise ValueError("requires a page-aligned file on macOS")
    libc = c.CDLL(None, use_errno=True)
    addr = c.c_void_p(c.addressof(c.c_char.from_buffer(data)))
    size = c.c_size_t(len(data))
    pages = (c.c_ubyte * (len(data) // mmap.PAGESIZE))()
    # Darwin MS_SYNC | MS_INVALIDATE on this mapping only.
    if state == "cold" and libc.msync(addr, size, 0x10 | 0x02) < 0:
        raise OSError(c.get_errno(), "msync")
    if libc.mincore(addr, size, pages) < 0:
        raise OSError(c.get_errno(), "mincore")
    resident = sum(x & 1 for x in pages)
    if resident != (len(pages) if state == "warm" else 0):
        raise RuntimeError(f"{state} precondition failed: {resident}/{len(pages)} pages")


def measure(data, commands, rounds, rng, env, launch, states=("cold", "warm")):
    for clients in (1, 10, 30):
        samples = {(state, name): [] for state in states for name in commands}
        for _ in range(rounds):
            for state, name in rng.sample(list(samples), len(samples)):
                check_pages(data, state)
                samples[state, name].append(launch(commands[name], env, clients))
        for state in states:
            wins = sum(a < b for a, b in zip(samples[state, "after"], samples[state, "before"]))
            print(clients, state, f"{wins}/{rounds}",
                  {k: round(statistics.median(samples[state, k]), 3) for k in commands}, flush=True)


def measure_mcp(args, log, env, sed, expected):
    import asyncio
    import json
    from contextlib import AsyncExitStack
    from mcp_preview import connection, message

    rng = random.Random(args.seed)
    query = dict(name="jutils_read", arguments={"reads": [["sed", *sed[:-1], log.name]]})
    groups = {"before": [], "after": []}
    request = 1

    async def read(agents):
        nonlocal request
        request += 1
        frame = message("tools/call", query, request)
        start = time.perf_counter_ns()
        for proc in agents:
            proc.stdin.write(frame)
        replies = await asyncio.gather(*(p.stdout.readline() for p in agents))
        ms = (time.perf_counter_ns() - start) / 1e6
        for line in replies:
            obj = json.loads(line)
            result = obj["result"]
            rows = json.loads(result["content"][0]["text"])
            if (obj["id"] != request or result.get("isError")
                    or rows != [{"status": 0, "out": expected}]):
                raise ValueError("incorrect range response")
        return ms

    with asyncio.Runner() as loop, log.open("r+b") as f, mmap.mmap(f.fileno(), 0) as data:
        stack = AsyncExitStack()
        try:
            for _ in range(30):
                for name in rng.sample(list(groups), 2):
                    agent = connection(getattr(args, name).resolve(), log.parent, env)
                    groups[name].append(loop.run(stack.enter_async_context(agent)))
            def launch(agents, env, count):
                return loop.run(asyncio.wait_for(read(agents[:count]), 30))
            for group in groups.values():
                launch(group, env, 30)
            states = ("warm",) if args.warm_only else ("cold", "warm")
            measure(data, groups, args.rounds, rng, env, launch, states)
        finally:
            loop.run(stack.aclose())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--mawk", type=Path)
    parser.add_argument("--mib", type=int, choices=(4, 48), default=4)
    parser.add_argument("--launch", choices=("spawn", "barrier", "mcp"), default="spawn",
                        help="with mcp, pass two jutils-agent binaries instead of CLI binaries")
    parser.add_argument("--warm-only", action="store_true", help="test sustained MCP reads")
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--seed", type=int, default=291795)
    args = parser.parse_args()
    if args.warm_only and args.launch != "mcp":
        parser.error("--warm-only requires --launch mcp")
    if args.mawk and args.launch == "mcp":
        parser.error("--mawk requires a CLI comparison")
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
        if args.launch == "mcp":
            return measure_mcp(args, log, env, sed, expected.decode())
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
