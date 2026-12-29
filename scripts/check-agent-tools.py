"""Check a trusted Mac installation in a disposable project, without editing client settings."""
import json
import os
import pwd
from pathlib import Path
import shutil
import subprocess
import tempfile

home = Path.home()
local = home / ".local"
bin_dir = local / "bin"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def run(name, *args, requests=()):
    wire = "".join(json.dumps(r) + "\n" for r in requests)
    return subprocess.run([bin_dir / name, *args], input=wire, text=True,
                          stdout=subprocess.PIPE, timeout=15, check=True).stdout


def frames(name, *args, requests):
    return [json.loads(line) for line in run(name, *args, requests=requests).splitlines()]


def check_reads():
    reads = [dict(id=i, reads=[["head", "-n", "1", filename], ["preview", "tail", "1", "7", filename],
                              ["preview", "rg", "5", "-nF", "probe", filename],
                              ["preview", "rg", "8", "-n", "tail", "1", "probe|return", filename]])
             for i, filename in enumerate(["one.py", "two.py"], 1)]
    shell = frames("jbash", "--session", requests=reads)
    jobs = frames("jterm-jobs", "--jobs", "2", requests=[dict(r, op="read") for r in reads])
    done = [j for j in jobs if j["event"] == "done"]
    require(len(done) == 2 and all(j["ok"] for j in done), "JTerm read failed. Check JCore discovery and version.")
    for host, rows in [("JBash", shell), ("JTerm", [j["reply"] for j in done])]:
        require(sorted(r["id"] for r in rows) == [1, 2], host + " lost a reply")
        for row in rows:
            expected = "def probe():\n" if row["id"] == 1 else "probe()\n"
            short = "    ret\n" if row["id"] == 1 else "probe()\n"
            hit = "1:def\n" if row["id"] == 1 else "1:pro\n"
            last = "2:    re\n" if row["id"] == 1 else "1:probe(\n"
            require(row.get("results") == [{"status": 0, "out": text} for text in (expected, short, hit, last)],
                    host + " read failed. Check JCore version, permissions and architecture.")


def check_mcp():
    def request(i, method, **params):
        msg = dict(jsonrpc="2.0", method=method, params=params)
        if i:
            msg["id"] = i
        return msg

    messages = [
        request(1, "initialize", protocolVersion="2025-06-18", capabilities={},
                clientInfo=dict(name="agent-setup", version="1")),
        request(None, "notifications/initialized"),
        *[request(i, "tools/call", name="jutils_understand", arguments={"query": "probe"})
          for i in (2, 3)],
    ]
    rows = frames("jutils-agent", "--mcp", "--root", str(Path.cwd()), requests=messages)
    require([r.get("id") for r in rows] == [1, 2, 3], "Unexpected MCP replies")
    for row in rows[1:]:
        result = row.get("result", {})
        require(result and not result.get("isError"), "MCP symbol lookup failed")
        context = json.loads(result["content"][0]["text"])
        require(context.get("snippets") and context["definitions"] and context["callers"],
                "Missing code context. Update jutils-agent.")
    # The launcher must forward MCP frames without the job runner's headings.
    tail = request(4, "tools/call", name="jutils_read",
                   arguments={"reads": [["tail", "-1", "one.py"], ["preview", "head", "1", "3", "one.py"],
                                        ["preview", "rg", "5", "-n", "-m", "1", "def|return", "one.py"],
                                        ["preview", "rg", "8", "-n", "tail", "1", "def|return", "one.py"],
                                        ["preview", "rg", "8", "-n", "tail", "2", "^[dD]e|^ +[rR]", "one.py"]]})
    hello, reply = frames("jterm-exec", str(bin_dir / "jutils-agent"), "--mcp", "--root",
                          str(Path.cwd()), requests=[*messages[:2], tail])
    result = reply.get("result", {})
    require(hello.get("id") == 1 and reply.get("id") == 4 and result and not result.get("isError")
            and json.loads(result["content"][0]["text"]) == [
                {"status": 0, "out": "    return 1\n"}, {"status": 0, "out": "def\n"},
                {"status": 0, "out": "1:def\n"}, {"status": 0, "out": "2:    re\n"},
                {"status": 0, "out": "1:def pr\n2:    re\n"}],
            "JTerm MCP tail or preview read failed. Check jutils-agent.")
    index = context["index"]
    require(index["reused"] == 2 and index["rescanned"] == index["parsed"] == 0,
            "Second lookup did not reuse both files")


def main():
    require(home == Path(pwd.getpwuid(os.getuid()).pw_dir), "Use your actual account home.")
    require((local / "lib/libjcore.dylib").is_file(), "JCore missing. Run the combined installer.")
    if os.environ.get("COMMAND_MODE") not in (None, "unix2003"):
        print("COMMAND_MODE may prevent in-process shell reads. See the setup guide.")
    for name in ["jbash", "jutils", "jutils-agent", "jterm-jobs", "jterm-exec"]:
        target = bin_dir / name
        require(os.access(target, os.X_OK), f"Missing executable {target}")
        found = shutil.which(name)
        if not found or not target.samefile(found):
            print(f"PATH selects {found or 'no executable'} for {name}. Use {target}.")
    codex = ".codex" if (home / ".codex/skills/jutils").exists() else ".agents"
    for key, default in [("CODEX_HOME", codex), ("CLAUDE_CONFIG_DIR", ".claude")]:
        client = Path(os.environ.get(key) or home / default)
        for repo in ["JBash", "JUtils", "JTerm"]:
            name = repo.lower()
            skill = client / "skills" / name / "SKILL.md"
            source = local / "share/jude-tools" / repo / ".agents/skills" / name / "SKILL.md"
            require(skill.is_file() and source.is_file() and skill.samefile(source), f"Check {skill}")
        print(f"All three skills linked in {client}")
    with tempfile.TemporaryDirectory() as folder:
        before = Path.cwd()
        try:
            os.chdir(folder)
            Path("one.py").write_text("def probe():\n    return 1\n")
            Path("two.py").write_text("probe()\n")
            require(run("jutils", "batch", "head", "-n", "1", "two.py", ":::", "cat", "two.py")
                    == "probe()\nprobe()\n", "JUtils batch failed")
            require(run("jbash", "-c", "LC_ALL=C ~/.local/bin/jutils batch tail -1 one.py :: cut -c1-7")
                    == "    ret\n", "JBash and JUtils preview failed")
            require(run("jbash", "-c", "LC_ALL=C ~/.local/bin/jutils batch rg -n probe one.py :: cut -c1-5 :: head -1")
                    == "1:def\n", "JBash and JUtils search preview failed")
            check_reads()
            check_mcp()
        finally:
            os.chdir(before)
    print("Local checks passed: CLI batch, JBash and JTerm JCore reads, MCP context and reuse.")
    print("Connect the client to an approved project and verify a live read. See docs/agent-setup.md.")


if __name__ == "__main__":
    main()
