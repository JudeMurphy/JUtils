#!/usr/bin/env python3
"""Random calls of every JUtils command against the original macOS (and ripgrep) programs.

    originals.py --jutils BIN [--jbash BIN] [--rg BIN] [--seconds 45] [--seed N] [--only grep,sed] [--case N]

Bytes, exit code and whether something is on stderr must be the same. Three ways are tried:
the command itself, `jutils batch` (a refusal is counted, not wrong) and the command inside JBash.
The same seed gives the same calls. `--case N` repeats one call and shows both answers.
Writing commands run in two equal private folders, and the folders must be equal afterwards.
A "private" result matches BSD grep exactly when the synthetic .env is excluded on discovery.
"""
import argparse, collections, hashlib, itertools, json, os, random, shlex, shutil, signal, stat, subprocess, sys, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor

# Children run inside a private fixture. Resolve explicit paths in the caller's directory.
def binary(name):
    return os.path.abspath(name) if os.path.dirname(name) else name

A = argparse.ArgumentParser(); A.add_argument("--jutils", type=binary, required=True); A.add_argument("--jbash", type=binary); A.add_argument("--rg", default=shutil.which("rg"))
A.add_argument("--seconds", type=float, default=45); A.add_argument("--seed", type=int, default=1); A.add_argument("--only", default=""); A.add_argument("--case", type=int); A.add_argument("--show", type=int, default=3)
A.add_argument("--own", action="store_true", help="also count how many calls JUtils answers without starting another program")
A.add_argument("--worker", type=binary, help="jutils-agent: send groups of 1 to 20 reads to one process instead of the other ways")
O = A.parse_args(); ONLY = set(filter(None, O.only.split(",")))
W = os.path.realpath(tempfile.mkdtemp(prefix="originals-")); D = W + "/data"; os.mkdir(D)
WHERE = {c: next(p for p in ("/bin/" + c, "/usr/bin/" + c) if os.path.exists(p)) for c in "grep cut head tail cat sed ls find wc sort uniq tr awk nl pwd basename dirname realpath readlink stat diff shasum date comm rev cp mkdir rm ps".split()}
if O.rg: WHERE["rg"] = os.path.realpath(O.rg)

# ---- files, the same for every call of a seed
R = random.Random(O.seed)
WORDS = "foo Foo FOO bar foobar foo_bar error ERROR fn return let x y z a b c 1 2 3 10 007 -5 3.14 1e3 é É é É ä Ä Ñ ñandú Ж ж ß 日本 naïve $x a.b a+b [x] (y) {z} * ? | \\ / // TODO: end".split(" ")
def line(kind):
    if kind == "code": return "    " * R.randint(0, 3) + " ".join(R.choice(WORDS[:30]) for _ in range(R.randint(0, 9)))
    if kind == "ascii": return " ".join(R.choice([w for w in WORDS if w.isascii()]) for _ in range(R.randint(0, 9)))
    if kind == "tab": return "\t".join(R.choice(WORDS + [""]) for _ in range(R.randint(1, 7)))
    if kind == "csv": return ",".join(R.choice(WORDS + [""]) for _ in range(R.randint(1, 7)))
    if kind == "colon": return ":".join([R.choice(["src/a.rs", "b", ""]), str(R.randint(1, 99)), R.choice(WORDS)])
    if kind == "num": return R.choice(["", " ", "-", "+"]) + str(R.randint(0, 99999)) + R.choice(["", " a", ".5", "\t9"])
    if kind == "few": return R.choice(["a", "b", "a ", "", "A"])
    if kind == "space": return R.choice([" ", "\t", "  ", ""]) + "  ".join(R.choice(WORDS) for _ in range(R.randint(0, 5))) + R.choice(["", " ", "\t"])
    return R.choice(["x", "é", "ab "]) * R.choice([1, 70, 900, 5000])
KINDS = "code ascii tab csv colon num few space long".split(); FILES, TEXT = [], {}
def put(name, data): os.makedirs(os.path.dirname(D + "/" + name) or D, exist_ok=True); open(D + "/" + name, "wb").write(data); FILES.append(name); TEXT[name] = data
for i in range(48):
    k = KINDS[i % 9]; t = "\n".join(line(k) for _ in range(R.choice([0, 1, 2, 5, 12, 40, 130, 400]))) + "\n"; t = t.encode(); q = R.random()
    if q < .15: t = t[:-1]
    elif q < .22: t = t.replace(b"\n", b"\r\n")
    elif q < .27: j = R.randint(0, len(t)); t = t[:j] + b"\0" + t[j:]
    elif q < .33: j = R.randint(0, len(t)); t = t[:j] + bytes([R.randint(128, 255)]) + t[j:]
    elif q < .37: t = b"\n" * R.randint(0, 9) + t + b"\n" * R.randint(0, 9)
    put("%s%d.%s" % (k, i, R.choice(["txt", "rs", "log", "py"])), t)
put("empty", b"")
for size in (4096, 8192, 65536, 131072, 262144):
    for off in (-1, 0, 1):
        k = R.choice(KINDS[:8]); t = b""; block = "".join(line(k) + "\n" for _ in range(300)).encode()
        while len(t) < size + off: t += block + b"%d\n" % len(t)
        put("edge%d%+d" % (size, off), t[:size + off - 1] + b"\n")
for k in ("code", "tab", "ascii", "few"): put("big-" + k, b"".join("".join(line(k) + "\n" for _ in range(400)).encode() + b"mark %d\n" % j for j in range(R.randint(90, 260))))
for j, n in enumerate(["sort1", "sort2", "sort3"]): put(n, b"".join(sorted(set(line("ascii").encode() + b"\n" for _ in range(R.randint(1, 60)))))[: None if j else -1])
for j in range(4):  # two versions of a file
    a = [line("code") for _ in range(R.choice([3, 30, 300]))]; b = list(a)
    for _ in range(R.randint(0, 5)): p = R.randint(0, len(b)); b[p:p + R.randint(0, 3)] = [line("code") for _ in range(R.randint(0, 3))]
    put("v%da" % j, "".join(x + "\n" for x in a).encode()); put("v%db" % j, "".join(x + "\n" for x in b).encode()[: R.choice([None, None, -1])])
SMALL = [f for f in FILES if len(TEXT[f]) < 300000]
for n in ["t/a.rs", "t/b.txt", "t/src/main.rs", "t/src/lib.rs", "t/src/x y.rs", "t/src/deep/er/é.txt", "t/.hid/a.rs", "t/.env", "t/node_modules/m.js", "t/-dash", "t/B.RS", "t/same"]: put(n, "".join(line("code") + "\n" for _ in range(R.randint(0, 9))).encode())
os.mkdir(D + "/t/void"); os.symlink("a.rs", D + "/t/link"); os.symlink("src", D + "/t/dirlink"); os.symlink("nowhere", D + "/t/broken"); shutil.copytree(D + "/t", D + "/u", symlinks=True); open(D + "/u/a.rs", "a").write("more\n"); os.remove(D + "/u/b.txt"); os.chmod(D + "/t/B.RS", 0o755)
os.mkdir(D + "/q"); os.mkfifo(D + "/q/pipe")  # nothing may read it, that would wait for ever
for n, f in enumerate(sorted(os.listdir(D)) + ["t/" + x for x in os.listdir(D + "/t")]): os.utime(D + "/" + f, (1.7e9, 1.7e9 + n * R.choice([0, 1, 90000, 4e6]) + R.choice([0, .5])), follow_symlinks=False)
put("secret", b"no\n"); os.chmod(D + "/secret", 0); SMALL.remove("empty"); SMALL.append("empty")

# ---- calls: a list of arguments, and the input or None
def some(r, *pairs): return [x for c, x in pairs if r.random() < c]
def text(r, pool):  # half of the patterns are a piece of the file itself, often with the other case
    lines = TEXT.get(r.f, b"")[:200000].decode("utf-8", "ignore").split("\n")
    l = r.choice(lines).replace("\0", "").strip("\r")
    if not l or r.random() < .5: return r.choice(pool)
    k = r.randrange(len(l)); w = l[k:k + r.choice([1, 1, 2, 3, 5, 9])]; w = w.swapcase() if r.random() < .4 else w
    return "".join("\\" + x if x in ".[]*^$\\" and pool is not PLAIN else x for x in w)
def file(r, big=.06): return r.f if r.random() < .6 else fresh_file(r, big)
def fresh_file(r, big=.06): return "nope" if r.random() < .015 else "t" if r.random() < .01 else "secret" if r.random() < .008 else r.choice([f for f in FILES if f.startswith("big")]) if r.random() < big else r.choice(SMALL)
def files(r, most=3): return [file(r) for _ in range(min(most, r.choice([1, 1, 1, 1, 2, most])))]  # a second name for uniq would be written to
def given(r, args, most=3): return (args, file(r)) if r.random() < .25 else (args + files(r, most), None)
def bundle(r, letters, most=3):
    s = r.sample(letters, r.randint(0, min(most, len(letters)))); return [] if not s else ["-" + "".join(s)] if r.random() < .5 else ["-" + x for x in s]
RE = ["foo", "Foo", "^foo", "foo$", "^$", "^", "$", ".", "f.o", "fo*", "[a-f]oo", "[^a-z]", "[0-9][0-9]*", "[[:space:]]", "[[:upper:]]", "a.b", r"a\.b", "é", "É", "é", "É", "ä", "Ж", "[é]", "éx?", "x", "", "return", "error", "TODO:", "mark 1", r"\.", r"\(y\)", "日本", r"\[x\]", "foo bar", "^ ", " $", r"\bfoo\b", r"\w", "nothere", r"\t", "a*", "/", ":"]
ERE = RE + ["foo|bar", "(foo|bar)$", "fo+", "o{2}", "[0-9]+", "^(a|b)", "x?", "fn|let|return", r"\d+", "^[[:space:]]*$", "(a)(b)?", "|foo", "foo|"]
PLAIN = ["foo", "a.b", "[x]", "$x", "error", "*", "é", "É", "Ж", "mark 1", "", "\\", "foo bar", "(y)"]
def grep(r):
    a = bundle(r, "nvciHhlLoqwxsa", 3); ere = r.random()
    a += ["-i"] * (r.random() < .15); a += ["-F"] if ere < .3 else ["-E"] if ere < .6 else []; pool = ERE if ere >= .3 else PLAIN
    a += some(r, (.06, "-A%d" % r.randint(0, 3)), (.04, "-B2"), (.06, "-C1"), (.08, "-m%d" % r.randint(1, 4)))
    a += ["-e", text(r, pool), "-e", text(r, pool)] if r.random() < .12 else [text(r, pool)]
    if r.random() < .15: return a + ["-r", r.choice(["t", "u", "t/src", "t/."])] + some(r, (.3, "--include=*.rs"), (.15, "--exclude=a*"), (.15, "--exclude-dir=node_modules")), None
    return given(r, a)
def span(r): p = lambda: r.choice([str(r.choice([1, 2, 3, 5, 8, 40, 131, 5000])), "$", "/foo/", "/^$/", "/error/"]); return p() if r.random() < .4 else p() + "," + p()
def sed(r):
    one = lambda: r.choice([lambda: span(r) + "p", lambda: span(r) + "d", lambda: "s/%s/%s/%s" % (text(r, RE).replace("/", "."), r.choice(["", "X", "&&", "<&>", "a b", r"\1"]), r.choice(["", "g", "2", "p", "gp"])), lambda: str(r.randint(1, 50)) + "q", lambda: "s|/|:|g", lambda: "/foo/!d", lambda: "$!d", lambda: "=", lambda: "/a/,/b/d", lambda: "y/abc/xyz/", lambda: "s/^[ \t]*//", lambda: "s/ *$//"])()
    a = some(r, (.5, "-n"), (.2, "-E")); a += ["-e", one(), "-e", one()] if r.random() < .12 else [r.choice(["; ", ";"]).join(one() for _ in range(r.choice([1, 1, 1, 2])))]
    return given(r, a)
def awk(r):
    f = lambda: "$" + r.choice(["0", "1", "2", "3", "NF", "9"]); c = lambda: r.choice(["NR==%d" % r.randint(1, 50), "NR>=%d && NR<=%d" % (r.randint(1, 9), r.randint(5, 60)), "/foo/", "!/foo/", "/^$/", "NF", "NF>2", f() + "==\"foo\"", f() + "~/o/", f() + ">5", "length>20", "length($0)>%d" % r.randint(0, 99), "!seen[$0]++", "!s[$1]++", "/foo/,/bar/", "NR%2", "$1!=\"\""])
    b = lambda: r.choice(["{print}", "{print %s}" % f(), "{print %s, %s}" % (f(), f()), "{print NR\": \"$0}", "{print NR, NF}", "{print length}", "{print length($0)}", "{print FILENAME\":\"FNR}", "{printf \"%s\\n\", $1}", "{n++} END {print n}", "{s+=%s} END {print s}" % f(), "{c[%s]++} END {print length(c)}" % f(), "{sub(/foo/,\"X\"); print}", "{gsub(/o/,\"0\")} 1", "{print toupper($0)}", "{print substr($0,2,5)}", "{print; exit}", "{print FNR \":\" $0}"])
    p = r.choice([lambda: c(), lambda: b(), lambda: c() + " " + b(), lambda: "END {print NR}", lambda: "BEGIN {OFS=\",\"} {print $1,$2}", lambda: "END {print $0}"])()
    return given(r, (["-F" + r.choice([",", ":", "\\t", "\t", "|", " ", "foo", ".", "[:,]", ""])] if r.random() < .4 else []) + [p])
def cut(r):
    n = lambda: r.choice([1, 2, 3, 5, 9, 80]); l = ",".join(r.choice([lambda: str(n()), lambda: "%d-" % n(), lambda: "-%d" % n(), lambda: "%d-%d" % sorted((n(), n()))[:2] if 0 else "%d-%d" % tuple(sorted((n(), n())))])() for _ in range(r.choice([1, 1, 2])))
    m = r.choice("bcfff"); a = [r.choice(["-" + m + l, "-" + m]),]; a = a if a[0] != "-" + m else a + [l]
    if m == "f": a = ["-d" + r.choice([",", ":", " ", "f", "é"])] * (r.random() < .7) + a + some(r, (.2, "-s"))
    return given(r, a)
def count(r): return r.choice(["-n%d", "-n %d", "-%d", "-c%d", "-n%d"]) % r.choice([0, 1, 2, 5, 10, 40, 128, 129, 1000, 70000])
def head(r): return given(r, [count(r)] if r.random() < .9 else [])
def tail(r): return given(r, [r.choice([count(r), "-n+%d" % r.choice([0, 1, 2, 50, 9000]), "-c+%d" % r.choice([1, 9, 5000]), "-r"])] if r.random() < .9 else [], 2)
def sort(r): return given(r, bundle(r, "rnufbds", 3) + r.choice([[], [], ["-k%d" % r.randint(1, 3)], ["-k2,2"], ["-k1,1n"], ["-t,", "-k2"], ["-t:", "-k2n"], ["-t\t", "-k1,1"], ["-c"], ["-k2nr", "-k1"]]))
def tr(r):
    s = lambda: r.choice(["a-z", "A-Z", "[:upper:]", "[:lower:]", "[:space:]", "\\n", " ", ",", "abc", "0-9", "[:digit:]", "é", "\\t", "a", "\\r", "[:alpha:]", "\\000", "\n"])
    return r.choice([lambda: ["-d", s()], lambda: ["-s", s()], lambda: [s(), s()], lambda: ["-cd", s()], lambda: ["[:lower:]", "[:upper:]"], lambda: ["-s", s(), s()], lambda: ["-ds", s(), s()], lambda: ["-c", s(), "\\n"]])(), file(r)
def ls(r): return bundle(r, "1aAldtrSFRphnksm", 4) + r.choice([[], ["t"], ["t", "u"], ["t/src"], ["t/a.rs", "nope"], ["t/link"], ["t/void"], ["t/dirlink"], ["t/dirlink/"], ["t/.env", "t/a.rs"]]), None
def find(r):
    a = some(r, (.05, "-L")) + r.choice([["t"], ["t"], ["."], ["t", "u"], ["t/"], ["nope"], ["t/a.rs"], ["t/src", "u/src"]])
    if r.random() < .3: a += r.choice([["-maxdepth", str(r.randint(0, 3))], ["-mindepth", "1"], ["-mindepth", "1", "-maxdepth", "2"]])
    if r.random() < .15: a += r.choice([["-path", "*/node_modules", "-prune", "-o"], ["-name", ".*", "-prune", "-o"], ["(", "-name", "src", "-o", "-name", ".hid", ")", "-prune", "-o"]])
    for _ in range(r.randint(0, 3)):
        a += some(r, (.12, r.choice(["-not", "!"])))
        a += r.choice([["-type", r.choice("fdlp")], ["-name", r.choice(["*.rs", "a*", "[ab]*", "*", "?.rs", ".*", "é*", "-dash", "x y.rs"])], ["-iname", "*.RS"], ["-path", r.choice(["*/src/*", "t/*", "*deep*"])], ["-size", r.choice(["0", "+0", "-2", "+10c", "1"])], ["-empty"], ["-newer", "t/b.txt"], ["-mtime", r.choice(["+30", "-1", "+500"])], ["-perm", "755"]])
        a += some(r, (.08, "-o"), ) if a[-1] not in ("-not", "!") else []
    if a[-1] == "-o": a.pop()
    return a + r.choice([[], [], ["-print"], ["-print0"]]), None
def names(r): return r.choice(["t/a.rs", "a", "/", "//", "", "t/", "t/src//", "a.b.rs", ".rs", "x y/é.rs", "../a", "a/..", "/usr/bin", "-", "t/src/main.rs"])
def wc(r): return given(r, bundle(r, "lwcm", 3), 4)
def cat(r): return given(r, bundle(r, "nbsevtu", 2), 4)
def nl(r): return given(r, r.choice([[], ["-ba"], ["-b", "a"], ["-bn"], ["-ba", "-w3"], ["-ba", "-s:"], ["-ba", "-nrz"], ["-bp^f"], ["-v5"]]), 1)
def uniq(r): return given(r, bundle(r, "cdui", 2) + some(r, (.1, "-f1"), (.1, "-s2")), 1)
def basename(r): return r.choice([lambda: [names(r)], lambda: [names(r), ".rs"], lambda: ["-a", names(r), names(r)], lambda: ["-s", ".rs", names(r), names(r)]])(), None
def dirname(r): return [names(r) for _ in range(r.choice([1, 1, 2]))], None
def realpath(r): return some(r, (.1, "-q")) + [r.choice(["t/a.rs", "t/link", "t/dirlink/lib.rs", "nope", ".", "t/../u", "t//src/", "t/broken", "t/dirlink"]) for _ in range(r.choice([1, 1, 2]))], None
def readlink(r): return some(r, (.2, "-n"), (.2, "-f")) + [r.choice(["t/link", "t/dirlink", "t/broken", "t/a.rs", "nope", "t/dirlink/lib.rs"]) for _ in range(r.choice([1, 1, 2]))], None
def stat_(r): return some(r, (.1, "-L")) + ["-f", " ".join(r.choice(["%N", "%z", "%m", "%i", "%p", "%Sp", "%Lp", "%Su", "%l", "%Sm", "%HT", "%Y", "%u", "%g", "%d", "%b"]) for _ in range(r.randint(1, 4)))] + r.sample(["t/a.rs", "t/link", "t", "t/B.RS", "nope", "empty", "t/broken", "t/pipe", "t/src"], r.randint(1, 3)), None
def diff(r):
    j = r.randrange(4); a = r.choice([[], ["-u"], ["-q"], ["-s"], ["-qs"], ["-U1"], ["-U0"], ["-uw"], ["-b"], ["-i"], ["-c"], ["-y"]])
    return r.choice([lambda: a + ["v%da" % j, "v%db" % j], lambda: a + ["v%da" % j, "v%da" % j], lambda: a + [file(r), file(r)], lambda: ["-r"] + a + ["t/src", "u/src"], lambda: ["-rq", "t/src", "u/src"], lambda: a + ["v0a", "nope"]])(), None
def comm(r): return some(r, (.3, "-1"), (.3, "-2"), (.3, "-3"), (.1, "-i")) + [r.choice(["sort1", "sort2", "sort3", "empty", "few6.txt", "nope"]) for _ in "ab"], None
def date(r): return some(r, (.7, "-u")) + (["-r", str(r.choice([0, 1, 1700000000, 951782400, 4102444800, -1]))] if r.random() < .9 else ["-j", "-f", "%Y-%m-%d %H:%M:%S", "2026-02-%02d 01:02:03" % r.randint(1, 31)]) + ["+" + r.choice(["", " ", "T"]).join(r.choice(["%Y-%m-%d", "%H:%M:%S", "%s", "%Y%m%d", "%FT%TZ", "%a", "%b", "%j", "%Z", "%z", "%%", "%e", "%y"]) for _ in range(r.randint(1, 3)))], None
def ps(r): return ["-p", ",".join(r.choice([str(os.getpid()), "1", "99999999", str(os.getppid())]) for _ in range(r.choice([1, 1, 2]))), "-o", r.choice(["pid=", "pid=,ppid=,pgid=", "pid,ppid", "comm=", "ppid=", "uid=", "pid=,comm="])], None
def rg(r):
    a = bundle(r, "nvciHIlowxNsF", 3) + some(r, (.1, "-C1"), (.05, "-A2"), (.05, "-m2"), (.1, "--no-heading"), (.15, "-i")); pool = PLAIN if any("F" in x for x in a) else ERE; a += ["-e", text(r, pool), "-e", text(r, pool)] if r.random() < .15 else ["--", text(r, pool)] if r.random() < .3 else [text(r, pool)]
    q = r.random(); return (a + files(r), None) if q < .5 else (a, file(r)) if q < .6 else (a + r.choice([["t"], ["t", "u"], ["t/src"], ["."], ["./t"]]), None) if q < .92 else (r.choice([["--files"], ["--files", "t"], ["--files", "-g", "*.rs"], ["--files", "--hidden", "t"]]), None)
TREE = ["a.rs", "b.txt", "src", "src/main.rs", "src/x y.rs", "link", "dirlink", "broken", "void", ".env", "nope", "new", "new/er", "src/new", "é"]
def cp(r): return bundle(r, "pRrfna", 2) + r.sample(TREE, r.choice([1, 2, 2, 2, 3])), None
def mkdir(r): return some(r, (.6, "-p"), (.1, "-v"), (.1, "-m700")) + r.sample(TREE + ["n1/n2/n3", "n4"], r.choice([1, 1, 2])), None
def rm(r): return bundle(r, "rfRdv", 2) + r.sample(TREE, r.choice([1, 1, 2, 3])), None
MAKE = {"grep": (grep, 14), "sed": (sed, 10), "awk": (awk, 10), "cut": (cut, 5), "head": (head, 5), "tail": (tail, 5), "cat": (cat, 5), "wc": (wc, 4), "sort": (sort, 6), "uniq": (uniq, 3), "tr": (tr, 4), "nl": (nl, 2), "rev": (lambda r: given(r, []), 1), "ls": (ls, 6), "find": (find, 7), "pwd": (lambda r: (r.choice([[], ["-P"], ["-L"]]), None), 1), "basename": (basename, 1), "dirname": (dirname, 1), "realpath": (realpath, 1), "readlink": (readlink, 1), "stat": (stat_, 2), "diff": (diff, 4), "comm": (comm, 2), "date": (date, 2), "ps": (ps, 1), "rg": (rg, 8), "shasum": (lambda r: given(r, r.choice([["-a", "256"], ["-a256"], [], ["-a", "1"], ["-a", "512"]]), 2), 1), "cp": (cp, 2), "mkdir": (mkdir, 1), "rm": (rm, 2)}
WRITES = {"cp", "mkdir", "rm"}; PICK = [c for c, (_, n) in MAKE.items() if c in WHERE and (not ONLY or c in ONLY) for _ in range(n)]

# ---- running and comparing
BASE = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": W, "TMPDIR": W, "USER": os.environ.get("USER", ""), "TERM": "dumb"}
if O.rg: os.mkdir(W + "/bin"); os.symlink(WHERE["rg"], W + "/bin/rg"); BASE["PATH"] = W + "/bin:" + BASE["PATH"]
def run(cmd, env, feed, way, cwd, to_file):
    kind, start = way; given = None; data = None
    if feed is None or not os.path.isfile(D + "/" + feed) or not os.access(D + "/" + feed, os.R_OK): inp = subprocess.DEVNULL
    elif kind == "pipe": inp, data = None, TEXT[feed]
    else: inp = given = open(D + "/" + feed, "rb", 0); given.seek(min(start, len(TEXT[feed])))
    out = tempfile.TemporaryFile(dir=W) if to_file else subprocess.PIPE
    p = subprocess.Popen(cmd, stdin=subprocess.PIPE if data is not None else inp, stdout=out, stderr=subprocess.PIPE, env=env, cwd=cwd, start_new_session=True)
    try: o, e = p.communicate(data, timeout=20)
    except subprocess.TimeoutExpired: os.killpg(p.pid, signal.SIGKILL); p.communicate(); return "over 20 s", b"", b"", None
    if to_file: out.seek(0); o = out.read(); out.close()
    place = given.tell() if given else None
    if given: given.close()
    return p.returncode, o, e, place
def picture(root):
    rows = []
    for d, ds, fs in os.walk(root):
        for n in sorted(ds + fs): p = d + "/" + n; s = os.lstat(p); rows.append((p[len(root):], oct(s.st_mode), os.readlink(p) if stat.S_ISLNK(s.st_mode) else hashlib.sha1(open(p, "rb").read()).hexdigest() if stat.S_ISREG(s.st_mode) else ""))
    return sorted(rows)
def fresh():
    d = tempfile.mkdtemp(dir=W, prefix="w"); shutil.copytree(D + "/t", d + "/t", symlinks=True, ignore=lambda d, n: ["pipe"]); return d + "/t"
def case(i):
    r = random.Random("%d %d" % (O.seed, i)); c = r.choice(PICK); r.f = fresh_file(r); args, feed = MAKE[c][0](r); env = dict(BASE, TZ=r.choice(["UTC", "America/New_York", "Asia/Kolkata"]))
    env.update(r.choice([{"LC_ALL": "C"}, {"LC_ALL": "C"}, {"LC_ALL": "en_US.UTF-8"}, {"LANG": "en_US.UTF-8"}, {}])); way = r.choice([("pipe", 0), ("file", 0), ("file", 0), ("file", 7)]); to_file = r.random() < .2; res = []
    def go(cmd):
        if c not in WRITES: return run(cmd, env, feed, way, D, to_file) + (None,)
        assert not any(a.startswith("/") or ".." in a for a in args); d = fresh(); x = run(cmd, env, None, way, d, to_file); x = x + (picture(d),); subprocess.run(["/bin/chmod", "-R", "u+rwx", d]); shutil.rmtree(os.path.dirname(d)); return x
    ways = [("direct", [O.jutils, c] + args)]
    if feed is None and c not in WRITES: ways.append(("batch", [O.jutils, "batch", c] + args))
    if O.jbash and r.random() < .5: ways.append(("jbash", [O.jbash, "-c", shlex.join([c] + args)]))
    if O.own and c not in WRITES: ways.append(("own", ["/usr/bin/sandbox-exec", "-p", '(version 1)(allow default)(deny process-exec (literal "%s"))' % WHERE[c], O.jutils, c] + args))
    order = lambda b: b"\n".join(sorted(b.split(b"\n"))) if c == "rg" else b
    for again in range(2):  # a clock or process list can move between two calls
        res = []; want = go([WHERE[c]] + args)
        for name, cmd in ways:
            got = go(cmd)
            if name == "batch" and got[0] == 2 and b"unavailable" in got[2] or name == "own" and b"not permitted" in got[2]: res.append((name, "refused", got)); continue
            if isinstance(got[0], int) and got[0] < 0: got = (128 - got[0],) + got[1:]  # a shell says 134 for signal 6
            if isinstance(want[0], int) and want[0] < 0: want = (128 - want[0],) + want[1:]
            bad = "code" if got[0] != want[0] else "bytes" if order(got[1]) != order(want[1]) else "stderr" if name != "batch" and bool(got[2]) != bool(want[2]) else "folder" if got[4] != want[4] else "offset" if got[3] != want[3] and got[3] is not None else "text" if name != "batch" and got[2].replace(b"jutils", b"") != want[2].replace(os.path.dirname(WHERE[c]).encode() + b"/", b"") else "same"
            if bad in ("bytes", "code") and c == "grep" and "-r" in args and feed is None:
                # Native recursion skips private names. Compare the whole result with BSD on that scope.
                if got == go([WHERE[c], "--exclude=.env"] + args):
                    bad = "private"
            res.append((name, bad, got))
        if all(b in ("same", "refused", "private", "text", "offset") for _, b, _ in res): break
    return i, c, args, feed, way, to_file, {k: v for k, v in env.items() if k in ("LC_ALL", "LANG", "TZ")}, want, res
class Worker:
    """One process for all groups. Reads of a group share what was read, so the group belongs to the case."""
    def __init__(self): self.p = subprocess.Popen([O.worker, "--root", D], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=dict(BASE, TZ="UTC", LC_ALL="C"), cwd=D); self.lock = threading.Lock()
    def ask(self, i, reads):
        with self.lock: self.p.stdin.write(json.dumps({"id": i, "reads": reads}).encode() + b"\n"); self.p.stdin.flush(); return json.loads(self.p.stdout.readline())
def group(i):
    r = random.Random("%d %d worker" % (O.seed, i)); env = dict(BASE, TZ="UTC", LC_ALL="C"); reads = []; f = fresh_file(r); size = r.choice([1, 2, 5, 12, 20])
    while len(reads) < size:
        c = r.choice([c for c in PICK if c not in WRITES]); r.f = f if r.random() < .7 else fresh_file(r); args, feed = MAKE[c][0](r)
        if feed is None: reads.append([c] + args)
    answer = WORKER.ask(i, reads); rows = []
    for a, got in zip(reads, answer.get("results") or [{"status": 2, "error": answer.get("error")}] * size):
        if got["status"] == 2: rows.append((i, a[0], a[1:], None, ("", 0), False, env, None, [("worker", "refused", (2, b"", str(got.get("error")).encode(), None))])); continue
        want = run([WHERE[a[0]]] + a[1:], env, None, ("", 0), D, False); out = bytes.fromhex(got["out_hex"]) if "out_hex" in got else got.get("out", "").encode(); order = lambda b: b"\n".join(sorted(b.split(b"\n"))) if a[0] == "rg" else b
        rows.append((i, a[0], a[1:], None, ("", 0), False, {"group of": len(reads)}, want, [("worker", "code" if got["status"] != want[0] else "bytes" if order(out) != order(want[1]) else "same", (got["status"], out, b"", None))]))
    if O.case is not None: print(json.dumps(reads, ensure_ascii=False)); print(json.dumps(answer, ensure_ascii=False)[:4000])
    return rows
WORKER = Worker() if O.worker else None
def call(x): i, c, args, feed, way, to_file, env, want, res = x; return "case %d: %s %s%s%s" % (i, " ".join("%s=%s" % p for p in env.items()), shlex.join([c] + args), "" if feed is None else " %s %s" % ({"pipe": "from a pipe of", "file": "<"}[way[0]], feed) + (" from byte 7" if way[1] else ""), " > file" if to_file else "")
def short(x): return "%s, %d bytes %r, stderr %r, place %s" % (x[0], len(x[1]), x[1][:120], x[2][:120], x[3])
try:
    if O.case is not None and O.worker: group(O.case); sys.exit()
    if O.case is not None:
        x = case(O.case); print(call(x)); print("original", x[7][0], x[7][1], x[7][2], x[7][3]); [print(n, b, g[0], g[1], g[2], g[3]) for n, b, g in x[8]]; sys.exit()
    n = collections.Counter(); shown = collections.Counter(); start = time.monotonic(); wrong = 0; took = 0
    with ThreadPoolExecutor(2 * int(os.environ.get("CPU_WORKERS", 3))) as pool:
        numbers = itertools.count(); jobs = collections.deque()
        while True:
            while len(jobs) < 40 and time.monotonic() - start < O.seconds: jobs.append(pool.submit(group if WORKER else case, next(numbers)))
            if not jobs: break
            found = jobs.popleft().result(); found = found if WORKER else [found]; took += len(found)
            for x, (name, bad, got) in ((x, y) for x in found for y in x[8]):
                n[x[1], name, bad] += 1
                if bad in ("same", "refused", "private"): continue
                wrong += bad not in ("text", "offset"); shown[x[1], name, bad] += 1
                if shown[x[1], name, bad] <= (O.show if bad not in ("text", "offset") else 1): print("%s %s differs\n  %s\n  original %s\n  JUtils   %s" % (name, bad, call(x), short(x[7]), short(got)))
    for f in FILES:
        if f != "secret" and open(D + "/" + f, "rb").read() != TEXT[f]: wrong += 1; print("a reading command changed the file", f)
    print("\n%-9s %7s %7s %7s %7s  %s" % ("command", "direct", "batch", "refused", "jbash", "different"))
    for c in MAKE:
        t = lambda name: sum(v for (a, b, k), v in n.items() if a == c and b == name and k != "refused"); d = {"%s %s" % (b, k): v for (a, b, k), v in n.items() if a == c and k not in ("same", "refused")}
        if t("direct"): print("%-9s %7d %7d %7d %7d  %s" % (c, t("direct"), t("batch"), n[c, "batch", "refused"], t("jbash"), d or "") + ("  own %d of %d" % (t("own"), t("own") + n[c, "own", "refused"]) if O.own else ""))
        if WORKER and (t("worker") or n[c, "worker", "refused"]): print("%-9s worker %d, refused %d  %s" % (c, t("worker"), n[c, "worker", "refused"], d or ""))
    print("seed %d, %d calls in %.0f s, %d different in bytes, code, stderr or folder; text of messages and place in a shared input are listed but not counted" % (O.seed, took, time.monotonic() - start, wrong)); sys.exit(wrong > 0)
finally:
    if WORKER: WORKER.p.stdin.close(); WORKER.p.wait()
    os.chmod(D + "/secret", 0o600); shutil.rmtree(W, ignore_errors=True)
