"""Compare searches, full lines and byte previews over warm MCP pipes."""
import argparse
import asyncio
import json
import random
import tempfile
import time
from contextlib import AsyncExitStack, asynccontextmanager
from pathlib import Path

PIPE = asyncio.subprocess.PIPE


def message(method, params, request_id=None):
    obj = dict(jsonrpc="2.0", method=method, params=params)
    if request_id is not None:
        obj["id"] = request_id
    return json.dumps(obj, separators=(",", ":")).encode() + b"\n"


@asynccontextmanager
async def connection(agent, root, env):
    proc = await asyncio.create_subprocess_exec(
        agent, "--mcp", "--root", root, env=env, stdin=PIPE, stdout=PIPE, stderr=PIPE,
        limit=1 << 20)
    try:
        proc.stdin.write(message("initialize", dict(
            protocolVersion="2025-06-18", capabilities={},
            clientInfo=dict(name="preview", version="1")), 1))
        hello = json.loads(await proc.stdout.readline())
        if hello.get("id") != 1 or "result" not in hello:
            raise RuntimeError("MCP initialization failed")
        proc.stdin.write(message("notifications/initialized", {}))
        yield proc
    finally:
        proc.stdin.close()
        if await proc.wait() or await proc.stderr.read() or await proc.stdout.read():
            raise RuntimeError("unclean MCP shutdown")


async def run(args, root):
    env = dict(PATH="/usr/bin:/bin", HOME=root, TMPDIR=root, LC_ALL=args.locale)
    rng = random.Random(args.seed)
    row = b"needle " + b"x" * 56 + b"\n"
    for width in args.clients:
        async with AsyncExitStack() as stack:
            agents = {}
            for key, agent in (("before", args.before), ("after", args.after)):
                agents[key] = [await stack.enter_async_context(connection(agent, root, env))
                               for _ in range(width)]
            request_id = 1
            for lines in ((2 << 20,) if args.large_tail else (64, 2048, 65536)):
                name = f"log-{lines}"
                if args.large_tail:
                    miss = row.replace(b"needle", b"normal")
                    step = {"dense": 1, "sparse": 4096, "early": lines}[args.large_tail]
                    block = row * 4096 if step == 1 else row + miss * 4095
                    with Path(root, name).open("wb") as file:
                        for i in range(0, lines, 4096):
                            file.write(block)
                            if not i and step == lines:
                                block = miss * 4096
                    wanted = b"".join(f"{i}:".encode() + row for i in range(1, lines + 1, step)[-5:])
                    methods = ["before", "after"]
                elif args.unnumbered:
                    first = [f"needle{i}".encode() + row[7:] for i in range(1, 6)]
                    Path(root, name).write_bytes(b"".join(first) + row * (lines - 5))
                    wanted = b"".join(f"{i}:".encode() + hit for i, hit in enumerate(first, 1))
                    methods = ["before", "after", "unnumbered"]
                elif args.columns or args.search_columns:
                    # Same input sizes as the other modes, with wider lines.
                    length = {64: 256, 2048: 8192, 65536: 32768}[lines]
                    data = b"".join(str(i).encode().ljust(length - 1, b"x") + b"\n"
                                    for i in range(lines * len(row) // length))
                    Path(root, name).write_bytes(data)
                    if args.search_columns:
                        tail = b"".join(f"{i}:".encode() + data[(i - 1) * length:i * length] for i in range(1, 6))
                    else:
                        tail = data[-5 * length:]
                    clipped = b"".join(s[:200] + b"\n" for s in tail.splitlines())
                    methods = ["before", "after", "preview"]
                elif args.ends:
                    last = b"last " + b"y" * 58 + b"\n"
                    Path(root, name).write_bytes(row * (lines - 5) + last * 5)
                    methods = ["before", "after", "short-before", "short-after"]
                else:
                    Path(root, name).write_bytes(row * lines)
                    all_rows = b"".join(str(i + 1).encode() + b":" + row for i in range(lines))
                    start = lines - 5 if args.rg_tail else 0
                    wanted = b"".join(str(i + 1).encode() + b":" + row for i in range(start, start + 5))
                    # An unbounded 4 MiB result exceeds the worker reply limit.
                    methods = ["preview"]
                    if args.bounded:
                        methods = ["before", "after", "alternatives"]
                    elif len(all_rows) <= 256 << 10:
                        methods.extend(("before", "after"))
                for trial in range(-1, args.rounds):
                    for method in rng.sample(methods, len(methods)):
                        request_id += 1
                        limited = args.bounded or method == "preview"
                        if args.large_tail:
                            reads = [["preview", "rg", "200", "-n", "tail", "5", "needle|other", name]]
                            expected = [dict(status=0, out=wanted.decode())]
                        elif args.unnumbered:
                            plain = method == "unnumbered"
                            reads = [["rg", "-N" if plain else "-n", "-m", "5", "needle|other", name]]
                            expected = [dict(status=0, out=(b"".join(first) if plain else wanted).decode())]
                        elif args.search_columns:
                            query = ["rg", "-n", "-m", "5", "x|other", name]
                            reads = [["preview", "rg", "200", *query[1:]]] if limited else [query]
                            expected = [dict(status=0, out=(clipped if limited else tail).decode())]
                        elif args.columns:
                            reads = [["preview", "tail", "5", "200", name]] if limited else [["tail", "-5", name]]
                            expected = [dict(status=0, out=(clipped if limited else tail).decode())]
                        elif args.ends:
                            flags = ["-5"] if method.startswith("short-") else ["-n", "5"]
                            reads = [[tool, *flags, name] for tool in ("head", "tail")]
                            expected = [dict(status=0, out=(part * 5).decode()) for part in (row, last)]
                        else:
                            if args.rg_tail and limited:
                                reads = [["preview", "rg", "200", "-nF", "tail", "5", "needle", name]]
                            else:
                                flags = ["-m", "5"] if limited else []
                                option, text = ("-n", "needle|other") if method == "alternatives" else ("-nF", "needle")
                                reads = [["rg", option, *flags, text, name]]
                            expected = [dict(status=0, out=(wanted if limited else all_rows).decode())]
                        wire = message("tools/call", dict(name="jutils_read",
                                       arguments=dict(reads=reads)), request_id)
                        clients = agents["after" if method in ("preview", "alternatives", "unnumbered") else method.removeprefix("short-")]
                        start = time.perf_counter_ns()
                        for proc in clients:
                            proc.stdin.write(wire)
                        replies = await asyncio.gather(*(p.stdout.readline() for p in clients))
                        elapsed = time.perf_counter_ns() - start
                        for reply in replies:
                            obj = json.loads(reply)
                            results = json.loads(obj["result"]["content"][0]["text"])
                            if (obj["id"] != request_id or obj["result"].get("isError")
                                    or results != expected):
                                raise RuntimeError(f"wrong {method} result")
                        if trial >= 0:
                            print(json.dumps(dict(lines=len(data) // length if args.columns or args.search_columns else lines,
                                                  input_bytes=lines * len(row), clients=width, trial=trial,
                                                  method=method, large_tail=args.large_tail, ms=elapsed / 1e6,
                                                  bytes=len(replies[0]))))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path, help="previous jutils-agent")
    parser.add_argument("after", type=Path, help="new jutils-agent")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--columns", action="store_true", help="compare five full lines with their first 200 bytes")
    mode.add_argument("--search-columns", action="store_true", help="compare five numbered hits and their prefixes")
    mode.add_argument("--ends", action="store_true", help="read the first and last five lines together")
    mode.add_argument("--rg-tail", action="store_true", help="compare all hits with the last five numbered hits")
    mode.add_argument("--large-tail", choices=("dense", "sparse", "early"),
                      help="same last-five query on 128 MiB with all, every 4096th or just the first row matching")
    mode.add_argument("--bounded", action="store_true", help="compare five hits with -nF and the new -n pattern")
    mode.add_argument("--unnumbered", action="store_true", help="compare five regex hits with and without numbers")
    parser.add_argument("--rounds", type=int, default=15)
    parser.add_argument("--clients", type=int, nargs="+", default=[1, 10, 30])
    parser.add_argument("--locale", choices=["C", "en_US.UTF-8"], default="en_US.UTF-8")
    parser.add_argument("--seed", type=int, default=291721)
    opts = parser.parse_args()
    if opts.rounds < 1 or any(not 1 <= n <= 30 for n in opts.clients):
        parser.error("use positive rounds and 1 to 30 clients")
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(asyncio.wait_for(run(opts, tmp), timeout=300))
