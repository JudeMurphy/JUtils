"""Time fresh JUtils workers from spawn through the first verified read."""
import argparse
import errno
import json
import os
import random
import signal
import statistics
import subprocess
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path


def frame(**data):
    return (json.dumps(data, separators=(",", ":")) + "\n").encode()


def sample(tool, clients, root, env, mcp, spawn):
    args = [tool, "--root", root]
    reads = [["head", "-n", "1", "sample"]]
    if mcp:
        args.append("--mcp")
        hello = frame(jsonrpc="2.0", id=1, method="initialize", params=dict(
            protocolVersion="2025-06-18", capabilities={}, clientInfo=dict(name="first", version="1")))
        ready = frame(jsonrpc="2.0", method="notifications/initialized")
        params = dict(name="jutils_read", arguments=dict(reads=reads))
        requests = [frame(jsonrpc="2.0", id=i, method="tools/call", params=params) for i in (2, 3)]
    else:
        requests = [frame(id=i, reads=reads) for i in (2, 3)]
    with ExitStack() as stack:
        def exchange(wire):
            for p in group:
                p.stdin.write(wire)
                p.stdin.flush()
            return [p.stdout.readline() for p in group]

        group = []
        start = time.monotonic_ns()
        for _ in range(clients):
            proc = stack.enter_context(subprocess.Popen(
                args, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                close_fds=not spawn))
            stack.callback(proc.kill)  # Clean up our own unfinished children on error or timeout.
            group.append(proc)
        if mcp:
            greetings = exchange(hello)
        first = exchange(ready + requests[0] if mcp else requests[0])
        elapsed = time.monotonic_ns() - start
        start = time.monotonic_ns()
        second = exchange(requests[1])
        warm = time.monotonic_ns() - start
        if mcp:
            for line in greetings:
                reply = json.loads(line)
                if reply.get("id") != 1 or reply["result"]["serverInfo"]["name"] != "jutils-agent":
                    raise ValueError("invalid handshake")
        for i, replies in enumerate((first, second), 2):
            for line in replies:
                reply = json.loads(line)
                if mcp:
                    if reply["result"].get("isError"):
                        raise ValueError("MCP read failed")
                    rows = json.loads(reply["result"]["content"][0]["text"])
                else:
                    rows = reply["results"]
                if reply.get("id") != i or rows != [dict(status=0, out="first\n")]:
                    raise ValueError("incorrect result")
        for p in group:
            p.stdin.close()
        cpu, rss = [], []
        for p in group:
            _, status, usage = os.wait4(p.pid, 0)
            p.returncode = os.waitstatus_to_exitcode(status)
            if p.returncode or p.stdout.read() or p.stderr.read():
                raise ValueError("unclean worker exit")
            cpu.append(1000 * (usage.ru_utime + usage.ru_stime))
            rss.append(usage.ru_maxrss)
        return elapsed / 1e6, warm / 1e6, statistics.mean(cpu), statistics.median(rss)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--seed", type=int, default=291855)
    parser.add_argument("--rounds", type=int, default=31)
    parser.add_argument("--spawn", action="store_true",
                        help="let Python use posix_spawn on macOS without passing extra descriptors")
    args = parser.parse_args()
    if args.spawn:
        # Only this thread opens files. Python creates non-inheritable descriptors by default.
        for fd in map(int, os.listdir("/dev/fd")):
            try:
                if fd > 2 and os.get_inheritable(fd):
                    parser.error("--spawn needs a parent without inheritable descriptors above 2")
            except OSError as error:
                if error.errno != errno.EBADF:  # listdir already closed its own descriptor
                    raise
    if args.rounds < 1:
        parser.error("rounds must be positive")

    def timeout(*_):
        raise TimeoutError("worker benchmark timed out")

    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(300)
    rng = random.Random(args.seed)
    print("protocol clients first-wins/rounds [first ms, next ms, CPU ms/worker, peak RSS bytes/worker]")
    tools = {"before": args.before.resolve(), "after": args.after.resolve()}
    with tempfile.TemporaryDirectory() as root:
        env = dict(PATH="/usr/bin:/bin", HOME=root, TMPDIR=root, LC_ALL="en_US.UTF-8")
        Path(root, "sample").write_bytes(b"first\n" + b"another\n" * 512)
        for n in (1, 10, 30):
            for mcp in (False, True):
                samples = {k: [] for k in tools}
                for trial in range(-1, args.rounds):
                    for k in rng.sample(list(tools), 2):
                        row = sample(tools[k], n, root, env, mcp, args.spawn)
                        if trial >= 0:
                            samples[k].append(row)
                wins = sum(b[0] < a[0] for a, b in zip(samples["before"], samples["after"]))
                print("mcp" if mcp else "worker", n, f"{wins}/{args.rounds}",
                      {k: [round(statistics.median(column), 4) for column in zip(*rows)]
                       for k, rows in samples.items()}, flush=True)


if __name__ == "__main__":
    main()
