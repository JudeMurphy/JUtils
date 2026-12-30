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


def emit_rows(file, row, count):
    # Keep fixture generation bounded even for a GiB of dense matches.
    batch = min(count, max(1, (1 << 20) // len(row)))
    if batch:
        block = row * batch
        for _ in range(count // batch):
            file.write(block)
        file.write(row * (count % batch))


def launch(cmd, env, files, filters):
    if not filters:
        pid = os.posix_spawn(cmd[0], cmd, env, file_actions=files)
        return [os.wait4(pid, 0)]
    # Start each program directly. Check upstream statuses even if the last filter succeeds.
    children, pipes = [], []
    try:
        for i, stage in enumerate([cmd, *filters]):
            actions = files.copy()
            if i:
                actions.append((os.POSIX_SPAWN_DUP2, pipes[-1][0], 0))
            if i < len(filters):
                pipes.append(os.pipe())
                actions.append((os.POSIX_SPAWN_DUP2, pipes[-1][1], 1))
            children.append(os.posix_spawn(stage[0], stage, env, file_actions=actions))
    finally:
        for read, write in pipes:
            os.close(read)
            os.close(write)
        results = [os.wait4(pid, 0) for pid in children]
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--jutils", action="store_true", help="run JUtils batch instead of JBash")
    search = parser.add_mutually_exclusive_group()
    search.add_argument("--rg-head", action="store_true", help="first five matching lines in JUtils batch")
    search.add_argument("--rg-tail", action="store_true", help="last five matching lines in JUtils batch")
    search.add_argument("--rg-cut", choices=("all", "cut-head", "head-cut", "cut-tail", "tail-cut"),
                        help="clip hits to 200 columns, optionally keeping the first or last five")
    parser.add_argument("--large-mib", type=int, choices=(4, 8, 32, 64, 65, 128, 512, 1024), default=4,
                        help="size of the larger search preview fixture")
    distribution = parser.add_mutually_exclusive_group()
    distribution.add_argument("--sparse", action="store_true", help="match every 4096th row starting at row one")
    distribution.add_argument("--early", action="store_true", help="match only the first row")
    distribution.add_argument("--late", action="store_true", help="put the five search hits at EOF")
    parser.add_argument("--row-bytes", type=int, choices=(64, 512, 4096, 32768, 1048576, 4194304), default=512,
                        help="line length including LF for --rg-cut")
    parser.add_argument("--unicode", action="store_true", help="mix accented text and emoji into --rg-cut rows")
    search.add_argument("--rg-count", choices=["hits", "inverse", "log", "sparse"],
                        help="count selected lines in JUtils rg")
    search.add_argument("--sed-ranges", action="store_true", help="nine lines from three parts of a log")
    parser.add_argument("--cold", action="store_true", help="evict and verify only the larger tail or search fixture")
    parser.add_argument("--alternatives", action="store_true", help="use needle|other for search previews")
    parser.add_argument("--unnumbered", action="store_true", help="omit numbers in first-hit searches with --alternatives")
    parser.add_argument("--native", action="store_true", help="include native commands for the chosen task")
    parser.add_argument("--seed", type=int, default=2812)
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--clients", type=int, nargs="+", default=[1, 10, 30])
    parser.add_argument("--locale", choices=["C", "en_US.UTF-8"], default="C")
    args = parser.parse_args()
    if args.rounds < 1 or any(not 1 <= n <= 30 for n in args.clients):
        parser.error("use positive rounds and 1 to 30 clients")
    last = args.rg_tail or args.rg_cut in ("cut-tail", "tail-cut")
    preview = args.rg_head or args.rg_tail or args.rg_cut
    if args.unnumbered and not (args.alternatives and (args.rg_head or args.rg_cut in ("head-cut", "cut-head"))):
        parser.error("--unnumbered requires --alternatives and a first-hit search")
    if (args.late or args.alternatives) and not preview:
        parser.error("--late and --alternatives need a search preview")
    if args.large_mib != 4 and not preview:
        parser.error("--large-mib needs a search preview")
    if args.large_mib > 64 and not last:
        parser.error("sizes over 64 MiB need a search ending in tail or tail then cut")
    if args.rg_cut and (args.large_mib << 20) % args.row_bytes:
        parser.error("the larger input must fit a whole number of rows")
    if (args.sparse or args.early) and not args.rg_tail:
        parser.error("--sparse and --early need --rg-tail")
    if args.unicode and not args.rg_cut:
        parser.error("--unicode needs --rg-cut")
    if args.cold and (args.rg_count or args.sed_ranges):
        parser.error("--cold needs the tail or search fixture")
    if args.cold:
        import mmap
        from cold_ranges import check_pages
    rng = random.Random(args.seed)
    binaries = {"before": str(args.before.resolve()), "after": str(args.after.resolve())}
    searching = preview or args.rg_count
    pipelines = {}
    cuts = {}
    tails = {}
    rg = shutil.which("rg") if searching else None
    if searching and (args.native or args.large_mib > 4) and not rg:
        parser.error("native comparisons and delegated searches need ripgrep")
    if args.native and searching:
        binaries.update(grep="/usr/bin/grep", rg=str(Path(rg).resolve()))
        if args.rg_cut or last or args.unnumbered:
            for name, tool in (("rg_gnu", "gcut"), ("rg_uutils", "uu-cut")):
                if args.rg_cut and (path := shutil.which(tool)):
                    binaries[name] = binaries["rg"]
                    cuts[name] = str(Path(path).absolute())
            if last:
                for tail in ("gtail", "uu-tail"):
                    if path := shutil.which(tail):
                        name = "rg_" + tail
                        binaries[name] = binaries["rg"]
                        tails[name] = str(Path(path).absolute())
            # Both installed awks take byte positions even in a UTF-8 locale.
            if not args.unicode or args.locale == "C":
                binaries["awk"] = "/usr/bin/awk"
                if mawk := shutil.which("mawk"):
                    binaries["mawk"] = str(Path(mawk).resolve())
        if args.rg_count:
            binaries["jgrep"] = binaries["after"]
        if (args.rg_count or args.unnumbered) and (ggrep := shutil.which("ggrep")):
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
        if rg and (args.native or preview):
            # The old CLI can delegate under contention. Time that fallback too.
            env["PATH"] = str(Path(rg).absolute().parent) + ":" + env["PATH"]
        length = args.row_bytes if args.rg_cut else 64
        token = "é猫🍇".encode() if args.unicode else b"x"
        pad = (token * ((length - 8) // len(token))).ljust(length - 8, b"x")
        match = b"needle " + pad + b"\n"
        log = args.rg_count in ("log", "sparse")
        sizes = (max(4096, 8 * length), 48 << 20 if log else args.large_mib << 20)
        if args.sed_ranges:
            sizes = (4096, 16 << 20, 48 << 20)
        elif args.cold or length >= 1 << 20:
            sizes = (args.large_mib << 20,)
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
                row = match if preview else b"text " + b"." * ((size // 4) - 6) + b"\n"
            count = size // len(row)
            with Path(tmp, str(size)).open("wb") as fixture:
                if args.unnumbered:
                    # Keep the row width and distinguish the first five hits after clipping.
                    n = min(5, count)
                    if args.late:
                        emit_rows(fixture, row.replace(b"needle", b"normal"), count - n)
                    for i in range(1, n + 1):
                        fixture.write(f"needle{i}".encode() + row[7:])
                    if not args.late:
                        emit_rows(fixture, row, count - n)
                elif args.early:
                    fixture.write(row)
                    emit_rows(fixture, row.replace(b"needle", b"normal"), count - 1)
                elif args.sparse:
                    group = row + row.replace(b"needle", b"normal") * 4095
                    emit_rows(fixture, group, count // 4096)
                    fixture.write(group[:(count % 4096) * len(row)])
                elif args.late:
                    emit_rows(fixture, row.replace(b"needle", b"normal"), max(0, count - 5))
                    fixture.write(row * min(5, count))
                else:
                    emit_rows(fixture, row, count)

        def measure(name, size, repeats, expected, ready):
            path = str(size)
            filters = []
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
            elif preview:
                flags, pattern = ["-nF"], "needle"
                if args.alternatives:
                    flags, pattern = (["-E"] if name in ("grep", "gnu") else []), "needle|other"
                    if not args.unnumbered:
                        flags.append("-n")
                if name in ("before", "after"):
                    cmd = [binaries[name], "batch", "rg", *flags, pattern, path]
                    end = ["::", "tail" if last else "head", "-5"] if args.rg_cut != "all" else []
                    cut = ["::", "cut", "-c1-200"] if args.rg_cut else []
                    cmd += cut + end if args.rg_cut in ("cut-head", "cut-tail") else end + cut
                elif name in ("awk", "mawk"):
                    if last:
                        value = 'r[k] ":" a[k]'
                        if args.rg_cut:
                            value = f"substr({value},1,200)"
                        # Store rows and line numbers separately. Only format the final five.
                        program = (f'/{pattern}/' '{r[j+0]=NR;a[j+0]=$0;if(++j==5){j=0;full=1}} '
                                   'END{n=full?5:j;for(i=0;i<n;i++){k=full?(i+j)%5:i;print ' + value + '}}')
                    else:
                        value = '$0' if args.unnumbered else 'NR ":" $0'
                        if args.rg_cut:
                            value = f"substr({value},1,200)"
                        stop = "" if args.rg_cut == "all" else "; if (++hits == 5) exit"
                        program = f'/{pattern}/{{print {value}{stop}}}'
                    cmd = [binaries[name], program, path]
                else:
                    limit = [] if last or args.rg_cut == "all" else ["-m", "5"]
                    cmd = [binaries[name], *flags, *limit, pattern, path]
                    if last:
                        filters.append([tails.get(name, "/usr/bin/tail"), "-5"])
                    if args.rg_cut:
                        filters.append([cuts.get(name, "/usr/bin/cut"), "-c1-200"])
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
                results = launch(cmd, env, files, filters)
                end = time.perf_counter_ns()
                out.seek(0)
                codes = [os.waitstatus_to_exitcode(status) for _, status, _ in results]
                if any(codes) or err.tell() or out.read() != expected:
                    err.seek(0)
                    raise RuntimeError(f"{name} failed validation on {size} bytes, exits {codes}, "
                                       f"stderr {err.read(512)!r}")
                usage = [r for _, _, r in results]
                return (start, end, sum(r.ru_utime + r.ru_stime for r in usage),
                        max(r.ru_maxrss for r in usage), sum(r.ru_minflt for r in usage),
                        sum(r.ru_inblock + r.ru_oublock for r in usage))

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
                        elif preview:
                            count = size // len(match)
                            first = max(1, count - 4) if args.late or last else 1
                            end = count + 1 if args.rg_cut == "all" else min(count + 1, first + 5)
                            numbers = range(first, end)
                            if args.early:
                                numbers = (1,)
                            elif args.sparse:
                                numbers = range(1, count + 1, 4096)[-5:]
                            if args.unnumbered:
                                hits = (match.replace(b" ", str(i).encode(), 1)
                                        for i in range(1, min(count, 5) + 1))
                            else:
                                hits = (f"{i}:".encode() + match for i in numbers)
                            if args.unicode and args.locale != "C":
                                expected = b"".join(hit[:-1].decode()[:200].encode() + b"\n" for hit in hits)
                            else:
                                expected = b"".join(hit[:-1][:200] + b"\n" if args.rg_cut else hit for hit in hits)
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
                                start, end, cpu, rss, faults, blocks = zip(*(job.result() for job in jobs))
                                print(json.dumps(dict(
                                    case=f"{size}x{repeats}", width=clients, trial=trial, which=name,
                                    cold=args.cold, late=args.late, sparse=args.sparse, early=args.early,
                                    alternatives=args.alternatives, unnumbered=args.unnumbered,
                                    rg_tail=last, rg_cut=args.rg_cut, row_bytes=length if args.rg_cut else None,
                                    unicode=args.unicode, locale=args.locale,
                                    wall=(max(end) - min(start)) / 1e6,
                                    cpu=statistics.mean(cpu) * 1000,
                                    rss=statistics.median(rss) / (1 << 20),
                                    faults=statistics.mean(faults), blocks=sum(blocks),
                                )), flush=True)
        finally:
            os.chdir(original)


if __name__ == "__main__":
    main()
