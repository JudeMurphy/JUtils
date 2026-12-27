"""Compare this checkout to the Rust baseline. No installation or downloads of Blood."""
import argparse
import hashlib
import os
import platform
import random
import shutil
import statistics
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASE = "35c6b6cf4d869db7bceb788371f0265c6bfd342d"
PINS = ("d480f13c805a11a829297fd5dcc9cb0cef71fbcbbacae87725dd3edaabdbe566",
        "26bbe6ab2fc277aca02817b9020e592d89e1af0b32552dfbc6a0aa7e460205ca")
MIB = 1 << 20
BUILD = ["cargo", "build", "--locked", "--release", "-j3"]


def run(*args, **kw):
    return sp.run(args, check=True, **kw)


def orders(rng, pairs):
    for _ in range(pairs // 2):
        order = rng.sample([0, 1], 2)
        yield order
        yield order[::-1]


def wave(command, env, count):
    # All children wait on EOF. Exclude fork and include exec and process startup.
    read, write = os.pipe()
    ready, notify = os.pipe()
    children = []
    with open(os.devnull, "wb") as sink:
        try:
            for _ in range(count):
                pid = os.fork()
                if pid == 0:
                    try:
                        os.close(write)
                        os.dup2(sink.fileno(), 1)
                        os.write(notify, b"x")
                        os.read(read, 1)
                        os.execve(command[0], command, env)
                    finally:
                        os._exit(127)
                children.append(pid)
            os.close(notify)
            for _ in children:
                if not os.read(ready, 1):
                    raise RuntimeError("worker failed to start")
            start = time.perf_counter_ns()
        finally:
            os.close(write)
            os.close(read)
            os.close(ready)
            statuses = [os.waitpid(pid, 0)[1] for pid in children]
    if any(statuses):
        raise RuntimeError(statuses)
    return (time.perf_counter_ns() - start) / 1e6


def release(base, bins):
    rng = random.Random(5044)
    Path("tiny").write_bytes(b"b\na\nZ\na\n")
    chunk = (base / "Cargo.lock").read_bytes()
    with open("100mb", "wb") as f:
        for _ in range(100 * MIB // len(chunk) + 1):
            f.write(chunk)
        f.truncate(100 * MIB)
    Path("paths").write_bytes(b"".join(
        b"src/components/examples/%06d/SmallFile.vue\n" % rng.randrange(48000)
        for _ in range(56000)))
    samples = {}
    for seed in (None, 5182):
        if seed is not None:
            rng.seed(seed)
        for tool, flag, loc, large in [("wc", "-lc", "C", "100mb"),
                                       ("sort", "-u", "C.UTF-8", "paths")]:
            env = dict(PATH="/usr/bin:/bin", HOME=os.getcwd(), LC_ALL=loc)
            for name in (large, "tiny"):
                args = [tool, flag, name]
                ref = run("/usr/bin/" + tool, flag, name, env=env, capture_output=True)
                for exe in bins:
                    got = run(exe, *args, env=env, capture_output=True)
                    if (got.stdout, got.stderr) != (ref.stdout, ref.stderr):
                        raise ValueError(args)
                for jobs in (1, 30):
                    rows = samples.setdefault((tool, name, jobs), [])
                    for order in orders(rng, 30):
                        ms = [0, 0]
                        for i in order:
                            ms[i] = wave([bins[i], *args], env, jobs)
                        rows.append(ms)
    for key, rows in samples.items():
        a, b = map(statistics.median, zip(*rows))
        delta = statistics.median(100 * (y / x - 1) for x, y in rows)
        print(*key, f"base {a:.3f} ms current {b:.3f} ms paired {delta:+.2f}%")
    env = dict(PATH="/usr/bin:/bin", HOME=os.getcwd(), LC_ALL="C.UTF-8")
    data = b"".join(b"examples/common/prefix/%09d/value\n" % i
                    for i in random.Random(501).sample(range(100000), 100000))
    Path("rows").write_bytes(data * 6)
    for label, exe in zip(("base", "current"), bins):
        with tempfile.TemporaryFile() as out:
            with sp.Popen([exe, "sort", "-u", "rows"], env=env, stdout=out) as p:
                _, status, usage = os.wait4(p.pid, 0)
                p.returncode = os.waitstatus_to_exitcode(status)
            out.seek(0)
            if p.returncode or out.read() != b"".join(sorted(data.splitlines(True))):
                raise ValueError(label)
            print(label, f"sort peak {usage.ru_maxrss / MIB:.1f} MiB")


def blood(archives, base, tmp):
    if platform.machine() != "arm64" or int(platform.mac_ver()[0].split(".")[0]) < 15:
        raise SystemExit("Blood needs Apple silicon and macOS 15 or later")
    for name in ("kit", "src", "cache", "home", "tmp"):
        Path(name).mkdir()
    for archive, digest, dest in zip(archives, PINS, ("kit", "src")):
        # Extract the private copy we hashed, never the original path.
        shutil.copyfile(archive, "archive")
        if hashlib.sha256(Path("archive").read_bytes()).hexdigest() != digest:
            raise SystemExit("SHA-256 mismatch for " + archive.name)
        run("/usr/bin/tar", "-xf", "archive", "-C", dest,
            "--strip-components=1" if dest == "src" else "--strip-components=0")
    profile = ('(version 1)(allow default)(deny network*)(deny file-write*)'
               '(allow file-write* (subpath (param "TMP")) (literal "/dev/null"))')
    sandbox = ["/usr/bin/sandbox-exec", "-D", f"TMP={tmp}", "-p", profile]
    env = dict(HOME=str(tmp / "home"), TMPDIR=str(tmp / "tmp"), PATH="/usr/bin:/bin",
               BLOOD_HOME=str(tmp / "kit"), BLOOD_CACHE_DIR=str(tmp / "cache"),
               BLOOD_NO_UPDATE="1")
    compiler = sandbox + [tmp / "kit/blood", "build"]
    shutil.copytree(ROOT / "bench/blood", "host", ignore=shutil.ignore_patterns("target"))
    for tool in ("grep", "wc", "sort", "diff", "sed"):
        run(*compiler, "apps/b" + tool, "--release", "-o", tmp / ("b" + tool),
            cwd="src", env=env)
    for name, lib in [("bridge", "pilot"), ("kernels", "kern"), ("scalar", "scalar")]:
        Path(name).mkdir()
        shutil.copy("host/package.blood", name)
        shutil.copy(f"host/{name}.blood", Path(name) / "main.blood")
        run(*compiler, ".", "--release", "--emit", "staticlib", "-o",
            tmp / f"lib{lib}.a", cwd=name, env=env)
    run(*sandbox, sys.executable, "-I", "host/tools.py", base, env=env)
    target = tmp / "host/target"
    run(*BUILD, "--target-dir", target, cwd="host")
    exe = target / "release"
    print("call-only example bytes added", (exe / "call").stat().st_size - (exe / "control").stat().st_size)
    for name in ("call", "cancel", "kernels"):
        run(*sandbox, exe / name, env=env, timeout=180)
    run(*BUILD, "--target-dir", target, "--bin", "kernels", "--features", "scalar", cwd="host")
    print("same loops", flush=True)
    run(*sandbox, exe / "kernels", env=env, timeout=180)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--blood", nargs=2, metavar=("KIT", "SOURCE"), type=Path)
    args = parser.parse_args()
    archives = [p.resolve() for p in args.blood or []]
    print(platform.machine(), platform.mac_ver()[0], flush=True)
    run("rustc", "--version", cwd=ROOT)
    with tempfile.TemporaryDirectory() as folder:
        tmp = Path(folder).resolve()
        os.chdir(tmp)
        try:
            Path("base").mkdir()
            run("git", "archive", BASE, "-o", tmp / "base.tar", cwd=ROOT)
            run("/usr/bin/tar", "-xf", "base.tar", "-C", "base")
            bins = []
            for source in (tmp / "base", ROOT):
                target = source / "target"
                run(*BUILD, "--bin", "jutils", "--target-dir", target, cwd=source,
                    env=dict(os.environ, MACOSX_DEPLOYMENT_TARGET="12.0"))
                bins.append(target / "release/jutils")
            release(tmp / "base", bins)
            if archives:
                blood(archives, bins[0], tmp)
        finally:
            os.chdir(ROOT)


if __name__ == "__main__":
    main()
