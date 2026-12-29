"""macOS. Compare column and search previews in paired builds and native commands."""
import argparse
import json
import os
import random
import shlex
import shutil
import statistics
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier


def range_row(line):
    return f"{line % 256:03} ".encode() + b"x" * 59 + b"\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--jutils", action="store_true", help="run JUtils batch instead of JBash")
    search = parser.add_mutually_exclusive_group()
    search.add_argument("--rg-head", action="store_true", help="first five matching lines in JUtils batch")
    search.add_argument("--rg-count", choices=["hits", "inverse", "log", "sparse"],
                        help="count selected lines in JUtils rg")
    search.add_argument("--sed-ranges", action="store_true", help="nine lines from three parts of a log")
    parser.add_argument("--cold", action="store_true", help="evict and verify only the 4 MiB tail or --rg-head fixture")
    parser.add_argument("--late", action="store_true", help="put the five --rg-head hits at EOF")
    parser.add_argument("--alternatives", action="store_true", help="use needle|other for --rg-head")
    parser.add_argument("--native", action="store_true", help="include native commands for the chosen task")
    parser.add_argument("--seed", type=int, default=2812)
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--clients", type=int, nargs="+", default=[1, 10, 30])
    parser.add_argument("--locale", choices=["C", "en_US.UTF-8"], default="C")
    args = parser.parse_args()
    if args.rounds < 1 or any(not 1 <= n <= 30 for n in args.clients):
        parser.error("use positive rounds and 1 to 30 clients")
    if (args.late or args.alternatives) and not args.rg_head:
        parser.error("--late and --alternatives need --rg-head")
    if args.cold and (args.rg_count or args.sed_ranges):
        parser.error("--cold needs the tail or --rg-head fixture")
    if args.cold:
        import mmap
        from cold_ranges import check_pages
    rng = random.Random(args.seed)
    binaries = {"before": str(args.before.resolve()), "after": str(args.after.resolve())}
    searching = args.rg_head or args.rg_count
    pipelines = {}
    if args.native and searching:
        rg = shutil.which("rg")
        if not rg:
            parser.error("native search comparisons need ripgrep")
        binaries.update(grep="/usr/bin/grep", rg=str(Path(rg).resolve()))
        if args.rg_count:
            binaries["jgrep"] = binaries["after"]
            if ggrep := shutil.which("ggrep"):
                binaries["gnu"] = str(Path(ggrep).resolve())
    elif args.native and args.sed_ranges:
        binaries["sed"] = "/usr/bin/sed"
        for name in ("gsed", "mawk"):
            if exe := shutil.which(name):
                binaries[name] = str(Path(exe).resolve())
    elif args.native:
        binaries.update(bash="/bin/bash", dash="/bin/dash")
        for name, prefix in (("gnu", "g"), ("uutils", "uu-")):
            tail, cut = (shutil.which(prefix + tool) for tool in ("tail", "cut"))
            if tail and cut:
                pipelines[name] = (str(Path(tail).absolute()), str(Path(cut).absolute()))
                binaries[name] = "/bin/dash"
        if mawk := shutil.which("mawk"):
            binaries["mawk"] = str(Path(mawk).absolute())
    original = os.getcwd()
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(max(args.clients)) as pool:
        env = dict(PATH="/usr/bin:/bin", HOME=tmp, TMPDIR=tmp, LC_ALL=args.locale,
                   COMMAND_MODE="unix2003")
        if searching and args.native:
            # The old CLI can delegate under contention. Time that fallback too.
            env["PATH"] = str(Path(binaries["rg"]).parent) + ":" + env["PATH"]
        match = b"needle " + b"x" * 56 + b"\n"
        log = args.rg_count in ("log", "sparse")
        sizes = (4096, 48 << 20 if log else 4 << 20)
        if args.sed_ranges:
            sizes = (4096, 16 << 20, 48 << 20)
        elif args.cold:
            sizes = (4 << 20,)
        for size in sizes:
            if args.sed_ranges:
                row = b"".join(range_row(i) for i in range(1, min(256, size // 64) + 1))
            elif log:
                row = match
                if args.rg_count == "sparse":
                    row += match.replace(b"needle", b"normal") * 63
            elif args.rg_count:
                row = b"x\n" if args.rg_count == "hits" else b"y\n"
            else:
                row = match if args.rg_head else b"text " + b"." * ((size // 4) - 6) + b"\n"
            if args.late:
                data = row.replace(b"needle", b"normal") * (size // len(row) - 5) + row * 5
            else:
                data = row * (size // len(row))
            Path(tmp, str(size)).write_bytes(data)
            del data

        def measure(name, size, repeats, expected, ready):
            path = str(size)
            one = ["tail", "-5", path, "::", "cut", "-c1-200"]
            if args.sed_ranges:
                n, m = size // 64, size // 128
                if name == "mawk":
                    cmd = [binaries[name], f"NR<=3 || (NR>={m} && NR<={m+2}) || NR>={n-2}", path]
                else:
                    cmd = [binaries[name]]
                    if name in ("before", "after"):
                        cmd.append("sed")
                    cmd.extend(["-n", f"1,3p;{m},{m+2}p;{n-2},{n}p", path])
            elif args.rg_count:
                flags = "-vcF" if args.rg_count == "inverse" else "-cF"
                cmd = [binaries[name]]
                if name in ("before", "after", "jgrep"):
                    cmd.append("grep" if name == "jgrep" else "rg")
                cmd.extend([flags, "needle" if log else "x", path])
            elif args.rg_head:
                flags, pattern = "-nF", "needle"
                if args.alternatives:
                    flags, pattern = ("-En" if name == "grep" else "-n"), "needle|other"
                if name in ("before", "after"):
                    cmd = [binaries[name], "batch", "rg", flags, pattern, path, "::", "head", "-5"]
                else:
                    cmd = [binaries[name], flags, "-m", "5", pattern, path]
            elif args.jutils and name in ("before", "after"):
                cmd = [binaries[name], "batch", *(((one + [":::"]) * repeats)[:-1])]
            elif name == "mawk":
                # Read each file again for each preview, all in the same process.
                program = ("function emit(i){for(i=n>5?n-4:1;i<=n;i++) print a[i%5]} "
                           "FNR==1{emit();n=0} {a[(++n)%5]=substr($0,1,200)} END{emit()}")
                cmd = [binaries[name], program, *([path] * repeats)]
            else:
                tail, cut = pipelines.get(name, ("tail", "cut"))
                pipe = shlex.join([tail, "-5", path]) + " | " + shlex.join([cut, "-c1-200"])
                cmd = [binaries[name], "-c", "; ".join([pipe] * repeats)]
            with open(os.devnull, "rb") as stdin, tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
                files = [(os.POSIX_SPAWN_DUP2, fd.fileno(), i)
                         for i, fd in enumerate([stdin, out, err])]
                ready.wait(timeout=30)
                start = time.perf_counter_ns()
                pid = os.posix_spawn(cmd[0], cmd, env, file_actions=files)
                _, status, usage = os.wait4(pid, 0)
                end = time.perf_counter_ns()
                out.seek(0)
                if status or err.tell() or out.read() != expected:
                    err.seek(0)
                    code = os.waitstatus_to_exitcode(status)
                    raise RuntimeError(f"{name} failed validation on {size} bytes, exit {code}, "
                                       f"stderr {err.read(512)!r}")
                return start, end, usage

        os.chdir(tmp)
        try:
            for size in sizes:
                for clients in args.clients:
                    for repeats in ((1,) if searching or args.sed_ranges else (1, 4)):
                        if args.sed_ranges:
                            n, m = size // 64, size // 128
                            expected = b"".join(range_row(i) for i in (1, 2, 3, m, m+1, m+2, n-2, n-1, n))
                        elif args.rg_count:
                            per_hit = {"log": 64, "sparse": 4096}.get(args.rg_count, 2)
                            expected = f"{size // per_hit}\n".encode()
                        elif args.rg_head:
                            first = size // len(match) - 4 if args.late else 1
                            expected = b"".join(f"{i}:".encode() + match for i in range(first, first + 5))
                        else:
                            expected = (b"text " + b"." * 195 + b"\n") * (4 * repeats)
                        for trial in range(args.rounds):
                            for name in rng.sample(list(binaries), len(binaries)):
                                if args.cold:
                                    with open(str(size), "r+b") as f, mmap.mmap(f.fileno(), 0) as pages:
                                        check_pages(pages, "cold")
                                ready = Barrier(clients)
                                jobs = [pool.submit(measure, name, size, repeats, expected, ready)
                                        for _ in range(clients)]
                                start, end, usage = zip(*(job.result() for job in jobs))
                                print(json.dumps(dict(
                                    case=f"{size}x{repeats}", width=clients, trial=trial, which=name,
                                    cold=args.cold, late=args.late, alternatives=args.alternatives,
                                    wall=(max(end) - min(start)) / 1e6,
                                    cpu=statistics.mean(r.ru_utime + r.ru_stime for r in usage) * 1000,
                                    rss=statistics.median(r.ru_maxrss for r in usage) / (1 << 20),
                                    faults=statistics.mean(r.ru_minflt for r in usage),
                                    blocks=sum(r.ru_inblock + r.ru_oublock for r in usage),
                                )), flush=True)
        finally:
            os.chdir(original)


if __name__ == "__main__":
    main()
