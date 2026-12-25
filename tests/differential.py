"""Run against the host BSD tools. FUZZ controls seeded additional rounds."""

import concurrent.futures
import os
import random
import signal
import subprocess as sp
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("JUTILS", ROOT / "target/release/jutils")).resolve()
ENV = {
    "PATH": "/usr/bin:/bin",
    "LC_ALL": "C",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_PAGER": "cat",
}
COMMANDS = [
    ["grep", "a"],
    ["grep", "-c", "^"],
    ["grep", "-c", "$"],
    ["grep", "-c", ""],
    ["sed", "-n", "$="],
    ["awk", "END {print NR}"],
    ["grep", "-i", "a"],
    ["grep", "-ni", "A"],
    ["grep", "-ic", "Ab"],
    ["grep", "-n", "a"],
    ["grep", "-c", "a"],
    ["grep", "-v", "a"],
    ["grep", "-vn", "a"],
    ["grep", "-vc", "a"],
    ["grep", "-Fv", "."],
    ["grep", "-nF", "."],
    ["grep", "-cF", "aa"],
    ["grep", "-aF", "a"],
    ["grep", "-aFn", "a"],
    ["grep", "-Fc", "a"],
    ["grep", "-F", "."],
    ["grep", "-aFc", "aa"],
    ["cut", "-d", ":", "-f", "2"],
    ["cut", "-d", ":", "-f", "1"],
    ["cut", "-d:", "-f2"],
    ["cut", "-f", "1"],
    ["cut", "-f2"],
    ["cut", "-f4"],
    ["cut", "-b", "2-4"],
    ["cut", "-c", "2-"],
    ["cut", "-b3"],
    ["cut", "-c1-12"],
    ["head", "-c", "13"],
    ["tail", "-c", "5"],
    ["sed", "-n", "2p"],
    ["head"],
    ["head", "-n", "2"],
    ["tail"],
    ["tail", "-n", "3"],
    ["cat"],
    ["cat", "-n"],
    ["sed", "-n", "2,5p"],
    ["sed", "s/a/ab/g"],
    ["sed", "s/aa//g"],
    ["sort", "-u"],
    ["awk", "-F:", "{print $1}"],
    ["awk", "-F", ":", "{print $2}"],
    ["wc"],
    ["wc", "-w"],
    ["wc", "-l"],
    ["wc", "-c"],
    ["wc", "-cl"],
    ["sort"],
    ["sort", "-r"],
    ["uniq"],
    ["uniq", "-c"],
    ["awk", "{print $1}"],
    ["awk", "{print $3}"],
]


def invoke(cmd, cwd, stdin=sp.DEVNULL, env=ENV):
    proc = sp.run(
        cmd, cwd=cwd, env=env, stdin=stdin, capture_output=True, check=False, timeout=15
    )
    return proc.returncode, proc.stdout, proc.stderr


class Check(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=ROOT / "target")
        self.addCleanup(tmp.cleanup)
        self.cwd = Path(tmp.name)
        self.file = self.cwd / "in"

    def compare(self, cmd, *, redirect=False, env=ENV, prefix=()):
        def run(args):
            if redirect:
                with self.file.open("rb") as f:
                    return invoke(args, self.cwd, f, env)
            return invoke(args, self.cwd, env=env)

        got = run([BIN, *prefix, *cmd])
        want = run(["git" if cmd[0] == "apple-git" else cmd[0], *cmd[1:]])
        if got != want:

            def sample(result):
                return [
                    (len(x), x[:80], x[-20:]) if isinstance(x, bytes) else x
                    for x in result
                ]

            self.fail(f"{cmd!r} got {sample(got)} expected {sample(want)}")

    def check_bytes(self, data):
        self.file.write_bytes(data)
        for cmd in COMMANDS:
            with self.subTest(cmd=cmd):
                self.compare(cmd + ["in"])
        self.compare(["tr", "-d", "a"], redirect=True)
        self.compare(["tr", "-d", r"\000"], redirect=True)
        self.compare(["tr", "a", "Z"], redirect=True)
        self.compare(["tr", "A-Z", "a-z"], redirect=True)
        self.compare(["tr", "a-z", "A-Z"], redirect=True)
        self.compare(["wc", "-l"], redirect=True)
        status, text, err = invoke(["grep", "-aF", "a", "in"], self.cwd)
        pipe = [BIN, "pipe", "cat", "in", "::", "grep", "-aF", "a"]
        self.assertEqual(invoke(pipe, self.cwd), (status, text, err))
        wc = (0, " {:7}\n".format(text.count(b"\n")).encode(), b"")
        self.assertEqual(invoke(pipe + ["::", "wc", "-l"], self.cwd), wc)
        self.assertEqual(
            invoke([BIN, "pipe", "grep", "-aF", "a", "in", "::", "wc", "-l"], self.cwd),
            wc,
        )

    def test_examples(self):
        for data in (
            b"",
            b"\n\n",
            b"a:a\na:a",
            b"a\x00b:c\x00d\na\n",
            "a:東京 😃\r\né\ne\u0301\nß".encode(),
            bytes(range(256)),
            b"\xfe:\xff\r\na\na\n\na",
            b"\n  0001 a\t0023\n1e4\n",
            b"a:b",
            b"z" * 131071 + b"aa:zz\na\n" + b"a" * 270000 + b"\n",
        ):
            with self.subTest(data=data[:16]):
                self.check_bytes(data)

    def test_record_boundaries(self):
        for size in [8191, 8192, 8193, 131071, 131072, 131073]:
            self.file.write_bytes(b"a" * size + b"bACa\n" + b"aBac\n" * 128 + b"abaC")
            for cmd in (["grep", "-ic", "AbAc"], ["grep", "-in", "abaC"],
                        ["grep", "-c", "^"], ["sed", "-n", "$="],
                        ["awk", "END { print NR }"], ["awk", "END{print NR}"],
                        ["head"], ["tail", "-n", "128"], ["sed", "-n", "1,2p"]):
                self.compare([*cmd, "in"])
        self.file.write_bytes(b"\n" * 131072 + b"x\0a")
        for cmd in (["grep", "-c", "^"], ["sed", "-n", "$="], ["awk", "END {print NR}"]):
            self.compare([*cmd, "in"])
            code, text, err = invoke([BIN, "batch", *cmd, "in"], self.cwd)
            self.assertEqual((code, text), (2, b""))
            self.assertTrue(err)

    def test_fuzz(self):
        rng = random.Random(int(os.getenv("SEED", "4903")))
        for i in range(int(os.getenv("FUZZ", "30"))):
            alphabet = rng.choice(
                [bytes(range(256)), b":\t\n\naa 0123\r", b"\n:a\x00\xff", b"ab\n"]
            )
            data = bytes(rng.choices(alphabet, k=rng.randrange(1, 4096)))
            with self.subTest(i=i):
                self.check_bytes(data)
                bad = "-" + "".join(rng.choices("!?#012", k=5))
                self.compare(
                    [
                        rng.choice(["head", "wc", "cut", "tail", "grep", "uniq"]),
                        bad,
                        "in",
                    ]
                )

    def test_tree(self):
        self.file.write_bytes(b"ok\n")
        for name in (".hidden", "a b", "a\nb", "é", "Z", "-flag"):
            (self.cwd / name).touch()
        (self.cwd / "sub").mkdir()
        (self.cwd / "sub/child").touch()
        for name, dest in (
            ("link", "in"),
            ("gone", "absent"),
            ("loop", "loop"),
            ("dir", "sub"),
        ):
            (self.cwd / name).symlink_to(dest)
            self.compare(["cat", name])
        for directory in [".", "sub", "dir", "gone", "sub/"]:
            for flag in ("-1", "-1A", "-A1"):
                self.compare(["ls", flag, directory])
            self.compare(["find", directory, "-maxdepth", "1", "-type", "f"])
            self.compare(["find", directory, "-maxdepth", "1", "-type", "f", "-print"])
        self.compare(["cat", "bad\udcff"])
        self.file.chmod(0)
        for cmd in COMMANDS:
            self.compare(cmd + ["in"])

    def test_fallback(self):
        self.file.write_bytes("a:\nÉ\n".encode())
        for cmd in [
            ["head", "-n", "-1"],
            ["tail", "-n", "+2"],
            ["head", "-c", "0"],
            ["tail", "-c", "+2"],
            ["cut", "-b", "1-2,4"],
            ["cut", "-c", "4-2"],
            ["cut", "-c", "2--"],
            ["sed", "-n", "0p"],
            ["grep", "-E", "["],
            ["grep", "-n", "^a"],
            ["grep", "-c", "a.*"],
            ["grep", "-c", "[a-z]"],
            ["cut", "-f", "0"],
            ["sed", "s/a/ä/"],
            ["awk", "{print NF}"],
            ["sort", "-n"],
            ["awk", "-F", "[: ]", "{print $2}"],
            ["sed", "s/./z/g"],
            ["sed", "s/a/&&/g"],
            ["wc", "-m"],
            ["grep", "-i", "A"],
            ["cat", "-b"],
        ]:
            self.compare(cmd + ["in"])
        for cmd in COMMANDS:
            self.compare(cmd + ["absent"])
            self.compare(cmd + ["in"], env=dict(ENV, LC_ALL="en_US.UTF-8"))
        for stages in [
            ["cat", "missing", "::", "grep", "-aF", "a"],
            ["cat", "in", "::", "rm", "in"],
            ["grep", "-aF", "a", "in", "::", "wc", "-l", "::"],
        ]:
            code, out, err = invoke([BIN, "pipe", *stages], self.cwd)
            self.assertTrue(code and err and not out)
            self.assertTrue(self.file.exists())

    def test_batch(self):
        payload = b"a:one\nb:two\na:last"
        self.file.write_bytes(payload)
        head = ["head", "-n", "1", "in"]
        tail = ["tail", "-n", "1", "in"]
        count = ["pipe", "grep", "-aF", "a", "in", "::", "wc", "-l"]
        cmd = [BIN, "batch", *head, ":::", *tail, ":::", *count]
        self.assertEqual(invoke(cmd, self.cwd), (0, b"a:one\na:last       2\n", b""))
        miss = ["grep", "-aF", "absent", "in"]
        stopped = [BIN, "batch", "cat", "in", ":::", *miss, ":::", "cat", "in"]
        self.assertEqual(invoke(stopped, self.cwd), (1, payload, b""))
        literal = "a file; echo literal"
        (self.cwd / literal).write_bytes(payload)
        self.assertEqual(
            invoke(
                [BIN, "batch", "cat", literal, ":::", "wc", "-l", literal], self.cwd
            ),
            (0, payload + b"       2 a file; echo literal\n", b""),
        )
        for stage in (
            [],
            [":::"],
            ["git", "add", "in"],
            ["sed", "-i", "", "s/a/z/", "in"],
            ["grep", "-c", "a.*", "in"],
            ["sed", "s/./z/g", "in"],
            ["sed", "s/a/&&/g", "in"],
            ["awk", "-F", "[: ]", "{print $2}", "in"],
            ["cat", "absent"],
            ["batch", "cat", "in"],
        ):
            code, out, err = invoke(
                [BIN, "batch", "cat", "in", ":::", *stage], self.cwd
            )
            self.assertEqual((code, out), (2, payload))
            self.assertTrue(err)
            self.assertEqual(self.file.read_bytes(), payload)

    def test_fast_forms_in_batch(self):
        self.file.write_bytes(b"x\tone:a\nz\ttwo:b\n")
        stages = [
            ["grep", "one", "in"],
            ["grep", "-n", "one", "in"],
            ["grep", "-nv", "one", "in"],
            ["grep", "-cv", "one", "in"],
            ["grep", "-vF", "two", "in"],
            ["cut", "-b", "2-4", "in"],
            ["cut", "-c3-", "in"],
            ["head", "-c", "4", "in"],
            ["tail", "-c", "5", "in"],
            ["sed", "-n", "2p", "in"],
            ["grep", "-in", "OnE", "in"],
            ["grep", "-ci", "tWo", "in"],
            ["grep", "-c", "two", "in"],
            ["grep", "-nF", "one", "in"],
            ["grep", "-cF", "two", "in"],
            ["sed", "s/one/three/g", "in"],
            ["sort", "-u", "in"],
            ["awk", "-F:", "{print $2}", "in"],
            ["cat", "-n", "in"],
            ["wc", "in"],
            ["wc", "-w", "in"],
            ["cut", "-d:", "-f2", "in"],
            ["cut", "-f2", "in"],
            ["ls", "-1A", "."],
            ["find", ".", "-maxdepth", "1", "-type", "f"],
            ["tr", "a-z", "A-Z"],
        ]
        args = [BIN, "batch"]
        expected = b""
        for stage in stages:
            if len(args) > 2:
                args.append(":::")
            args.extend(stage)
            with self.file.open("rb") as f:
                code, text, err = invoke(stage, self.cwd, f)
            self.assertEqual((code, err), (0, b""))
            expected += text
        with self.file.open("rb") as f:
            self.assertEqual(invoke(args, self.cwd, f), (0, expected, b""))

    def test_literal_records(self):
        self.check_bytes(b"no field\nx:002:y\na::b\n:\naaaa:3.0\nlast:hi")
        self.file.write_bytes(b"x" * 131071 + b"aaaaa\nx:y\nx:y\nab:ab")
        for cmd in [["sed", "s/aa/y/g"], ["awk", "-F:", "{print $2}"], ["sort", "-u"]]:
            self.compare(cmd + ["in"])

        for sep in ":,;|/=":
            self.file.write_bytes(f"no field\nx{sep}002{sep}y\na{sep}{sep}b\n{sep}end".encode())
            self.compare(["awk", "-F" + sep, "{print $1}", "in"])
            self.compare(["awk", "-F", sep, "{print $2}", "in"])

    def test_translation_boundaries(self):
        for n in (63, 64, 65, 131071, 131072, 131073):
            self.file.write_bytes(b"a" * (n - 1) + b"b")
            self.compare(["tr", "a", "b"], redirect=True)
            self.compare(["tr", "b", "a"], redirect=True)

    def test_native_pipe(self):
        for path in ["missing", "in"]:
            self.file.write_bytes("été\n".encode())
            env = dict(ENV, LC_ALL="en_US.UTF-8")
            for cmd in [
                ["cat", path, "::", "grep", "-aF", "é"],
                ["grep", "-aF", "é", path],
            ]:
                shell = " ".join(cmd).replace("::", "|") + " | wc -l"
                want = invoke(["/bin/sh", "-c", shell], self.cwd, env=env)
                self.assertEqual(
                    invoke([BIN, "pipe", *cmd, "::", "wc", "-l"], self.cwd, env=env),
                    want,
                )

    def test_large_concurrent(self):
        self.file.write_bytes(b"aa:bb\n" * 1500000)
        self.compare(["tail", "-n", "50000", "in"])
        self.compare(["grep", "-Fc", "a", "in"])
        with concurrent.futures.ThreadPoolExecutor(30) as pool:
            list(pool.map(self.compare, [["wc", "-l", "in"]] * 30))
        self.file.write_bytes(b"\n" * 10000000)
        self.compare(["wc", "-lc", "in"])
        self.compare(["wc", "-c", "in"])
        self.file.write_bytes(b"changed")
        self.compare(["wc", "-l", "in"])

    def test_slices(self):
        for n in range(7):
            self.file.write_bytes(b"\n12\n" + b"abcdef"[:n])
            for positions in ("1", "2-4", "3-", "1-3", "2-2"):
                self.compare(["cut", "-c", positions, "in"])
        self.file.write_bytes(b"12\n" * 50)
        for option in ("-n", "-c"):
            self.compare(["tail", option, "010", "in"])
        for flag in ("-vc", "-vn", "-v"):
            self.compare(["grep", flag, "12", "in"])

    def test_blocks(self):
        block = 128 * 1024
        for suffix in (b"", b"\n"):
            self.file.write_bytes(
                b"x\n" * (block * 2) + b"y " * block + b"last" + suffix
            )
            for n in (128, 129, 65535, 65536, 65537, 131072, 300000):
                for cmd in ("head", "tail"):
                    self.compare([cmd, "-n", str(n), "in"])
                    self.compare([cmd, "-c", str(n), "in"])
                self.compare(["sed", "-n", f"{n},{n + 130}p", "in"])
            for cmd in (["cat", "-n"], ["wc"], ["wc", "-w"]):
                self.compare([*cmd, "in"])
        self.file.write_bytes(b" " * (block - 1) + b"aa\tb\vc\fd\r\ne")
        self.compare(["wc", "in"])

    def test_sort_runs(self):
        for first in (b"a\n" * 129, b"b\na\n" * 65):
            self.file.write_bytes(first + b"\n|\n\t\nx\nx\nxy\nx\n" * 1000 + b"x")
            self.compare(["sort", "in"])
            self.compare(["sort", "-r", "in"])

        self.file.write_bytes(b"\n" * 1_000_000)
        self.assertEqual(
            invoke([BIN, "batch", "sort", "in"], self.cwd),
            (0, self.file.read_bytes(), b""),
        )
        with self.file.open("ab") as f:
            f.write(b"\n")
        code, text, err = invoke([BIN, "batch", "sort", "in"], self.cwd)
        self.assertEqual((code, text), (2, b""))
        self.assertTrue(err)

    def test_text_limit(self):
        for size in (8 << 20, 32 << 20, (32 << 20) + 1):
            self.file.write_bytes(b"x" * (size - 2) + b"a\n")
            for args in (["awk", "END {print NR}"], ["sed", "-n", "$="], ["grep", "-c", "^"]):
                code, text, err = invoke([BIN, "batch", *args, "in"], self.cwd)
                if size <= 32 << 20:
                    self.assertEqual((code, text, err), (0, b"1\n", b""))
                else:
                    self.assertEqual((code, text), (2, b""))
                    self.assertTrue(err)
            self.compare(["grep", "-Fc", "a", "in"])
            code, text, err = invoke([BIN, "batch", "grep", "-Fc", "a", "in"], self.cwd)
            if size <= 32 << 20:
                self.assertEqual((code, text, err), (0, b"1\n", b""))
            else:
                self.assertEqual((code, text), (2, b""))
                self.assertTrue(err)
        self.file.write_bytes(b"x" * (9 << 20) + b"\0a\n")
        self.compare(["grep", "-F", "a", "in"])

        self.file.write_bytes(b"a\n" * 65536 + b"ax\0last\n")
        for flag in ("-c", "-Fc"):
            self.compare(["grep", flag, "a", "in"])
            code, out, err = invoke([BIN, "batch", "grep", flag, "a", "in"], self.cwd)
            self.assertEqual((code, out), (2, b""))
            self.assertTrue(err)

    def test_folded_literals_and_prefixes(self):
        self.file.write_bytes(b"AaAaA\nAaB\nTT\n123_a-B\n\xc3\x89 aAb\nAA" + b"a"*65535)
        for flag in ("-i", "-ni", "-in", "-ic", "-ci"):
            for needle in ("aab", "aa", "123_A-b", "a"*64, "a"*65, "a.*", "É", ""):
                self.compare(["grep", flag, needle, "in"])
        self.file.write_bytes((b"A\r\n\tb\x00Z" * 32000) + b"\r")
        for key in (r"\r", r"\n", r"\t", r"\000", "Z", "a-z", "[:digit:]"):
            self.compare(["tr", "-d", key], redirect=True)
        self.file.write_bytes(b"a\n"*10001 + b"b\n"*999 + b"c")
        self.compare(["uniq", "-c", "in"])
        self.compare(["cat", "-n", "in"])

    def test_broken_pipe(self):
        self.file.write_bytes(b"ab\n" * 100000)
        for cmd in (
            ["cat", "in"],
            ["sed", "s/a/A/g", "in"],
            ["awk", "-F:", "{print $1}", "in"],
            ["grep", "-aF", "a", "in"],
            ["pipe", "cat", "in", "::", "grep", "-aF", "a"],
            ["batch", "cat", "in", ":::", "cat", "in"],
        ):
            with sp.Popen([BIN, *cmd], cwd=self.cwd, env=ENV, stdout=sp.PIPE) as proc:
                proc.stdout.close()
                self.assertEqual(proc.wait(timeout=5), -signal.SIGPIPE)

    def test_gnu_dispatch(self):
        self.file.write_bytes(b"c\nb\na\n")
        self.assertEqual(invoke([BIN, "--gnu", "sort", "in"], self.cwd)[0], 127)
        (self.cwd / "gsort").symlink_to("/usr/bin/sort")
        status, output, err = invoke(
            [BIN, "--gnu", "sort", "in"], self.cwd, env=dict(ENV, PATH=str(self.cwd))
        )
        self.assertEqual((status, output, err), (0, b"a\nb\nc\n", b""))

    def test_boundaries(self):
        self.file.write_bytes(b"z\n" * 65535 + b"ababa\n\naaaa\r\nab")
        for flag in ["-aF", "-aFn", "-aFc", "-Fn"]:
            for needle in ["ab", "aba", "a\r", "aa", "a.b", "é"]:
                self.compare(["grep", flag, needle, "in"])
        for cmd in [
            ["sed", "-n", "2,2p"],
            ["head", "-n", "65536"],
            ["cut", "-d", "a", "-f", "2048"],
        ]:
            self.compare(cmd + ["in"])

    def test_git(self):
        for args in [
            ["init", "-q"],
            ["config", "user.email", "test@example.invalid"],
            ["config", "user.name", "test"],
        ]:
            self.assertEqual(invoke(["git", *args], self.cwd)[0], 0)
        self.file.write_bytes(b"first\n")
        for args in [["add", "in"], ["commit", "-qm", "test"]]:
            self.assertEqual(invoke([BIN, "git", *args], self.cwd)[0], 0)
        for text in [b"second\n", b"third\n"]:
            self.file.write_bytes(text)
            for cmd in ("git", "apple-git"):
                for args in [
                    ["status", "--porcelain"],
                    ["diff"],
                    ["log", "-1"],
                    ["show", "HEAD:in"],
                    ["grep", "third"],
                    ["cat-file", "-p", "HEAD"],
                    ["show", "badrev"],
                ]:
                    self.compare([cmd, *args])


if __name__ == "__main__":
    unittest.main()
