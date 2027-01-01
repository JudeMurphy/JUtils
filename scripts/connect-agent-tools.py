"""Connect the installed tools to the agents of this account. Called by install-agent-tools.sh.

  connect-agent-tools.py plan|apply|pending|plan-undo|undo [--project DIR]

Writes only its own marked block, and the MCP server of the one project that was named.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HOME = Path.home()
BASE = HOME / ".local/share/jude-tools"
AGENT = str(HOME / ".local/bin/jutils-agent")
RULE = Path(__file__).resolve().parent.parent / "docs/agent-rule.md"
LEDGER = BASE / ".projects"
NOTE = "jude-tools: written by install-agent-tools.sh"
# Name, program, variable for its folder, folder, file with the instructions for every project.
CLIENTS = [
    ("Claude Code", "claude", "CLAUDE_CONFIG_DIR", ".claude", "CLAUDE.md"),
    ("Codex", "codex", "CODEX_HOME", ".codex", "AGENTS.md"),
    ("Gemini CLI", "gemini", None, ".gemini", "GEMINI.md"),
]


def tilde(path):
    return str(path).replace(str(HOME), "~", 1)


def clients():
    """The agents this account uses. A folder that holds only our skill links does not count."""
    for name, program, variable, folder, file in CLIENTS:
        home = Path(variable and os.environ.get(variable) or HOME / folder)
        used = home.is_dir() and any(p.name not in ("skills", ".DS_Store") for p in home.iterdir())
        if used or shutil.which(program):
            if program == "codex" and (home / "AGENTS.override.md").is_file():
                file = "AGENTS.override.md"  # Codex then ignores AGENTS.md.
            yield name, program, home / file


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def write(path, text):
    """Replace a file at once, and keep its rights. A link to a file of dotfiles stays a link."""
    path = path.resolve()
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, name = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with open(handle, "w", encoding="utf-8", newline="") as f:
            f.write(text)
        if path.exists():
            shutil.copymode(path, name)
        else:
            os.chmod(name, 0o600)
        os.replace(name, path)
    except BaseException:
        os.unlink(name)
        raise


def block(path, body, comment):
    """The text of a file before and after: body in our markers, or without them when it is None."""
    start, end = comment % NOTE, comment % "jude-tools: end"
    old = read(path) if path.exists() else ""
    if old.count(start) != old.count(end) or old.count(start) > 1:
        raise SystemExit(f"{tilde(path)}: the jude-tools markers are damaged. Repair them by hand. Nothing was changed.")
    before, found, rest = old.partition(start)
    after = rest.partition(end)[2] if found else ""
    if body is None:
        new = (before[:-1] if before.endswith("\n\n") else before) + after.removeprefix("\n") if found else old
    elif found:
        new = f"{before}{start}\n{body}{end}{after}"
    else:
        gap = "" if not old else "\n" if old.endswith("\n") else "\n\n"
        new = f"{old}{gap}{start}\n{body}{end}\n"
    return old, new


def claude(project, *args):
    return subprocess.run(["claude", "mcp", *args], cwd=project, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)


def git(project, *args):
    # The project can come from a stranger: its settings must not start a program.
    return subprocess.run(["git", "-c", "core.fsmonitor=false", "-C", str(project), *args],
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)


def claude_server(project):
    """The MCP server jutils that Claude Code has for a project, or for every project.

    Read from its file. "claude mcp get" can start the servers that a project brings along.
    """
    folder = os.environ.get("CLAUDE_CONFIG_DIR")
    path = Path(folder or HOME) / ".claude.json"
    data = json.loads(read(path)) if path.exists() else {}
    # It keeps one entry for a repository, also for its folders and worktrees.
    found = git(project, "rev-parse", "--path-format=absolute", "--git-common-dir").stdout.strip()
    root = Path(found).parent if found.endswith("/.git") else project
    for place in (data.get("projects", {}).get(str(root), {}), data):
        entry = place.get("mcpServers", {}).get("jutils")
        if entry:
            return entry
    return None


def connected():
    return LEDGER.read_text().splitlines() if LEDGER.exists() else []


def project_steps(project, undo):
    """What to do for the MCP server of one project: (text, action) pairs."""
    used = {program for _, program, _ in clients()}
    args = ["--mcp", "--root", str(project)]
    if "claude" in used:
        command = f'cd "{project}" && claude mcp add --transport stdio --scope local jutils -- {AGENT} --mcp --root "{project}"'
        if not shutil.which("claude"):
            yield f"Claude Code: its command is not on PATH. Connect by hand: {command}", None
        else:
            entry = claude_server(project)
            ours = bool(entry) and entry.get("command") == AGENT and entry.get("args") == args
            if undo and ours and str(project) in connected():
                yield f"Claude Code: remove the MCP server jutils from {project}", lambda: claude(
                    project, "remove", "--scope", "local", "jutils")
            elif not undo and entry:
                yield ("Claude Code: the MCP server jutils is already connected" if ours else
                       "Claude Code: another MCP server jutils exists and stays as it is. Check: claude mcp get jutils"), None
            elif not undo:
                yield f"Claude Code: add the read-only MCP server jutils for {project} only", lambda: claude(
                    project, "add", "--transport", "stdio", "--scope", "local", "jutils", "--", AGENT, *args)
    if "codex" in used:
        path = project / ".codex/config.toml"
        quote = lambda s: json.dumps(s, ensure_ascii=False)
        body = (f"[mcp_servers.jutils]\ncommand = {quote(AGENT)}\n"
                f"args = [{', '.join(map(quote, args))}]\n")
        # A project can come from a stranger: never follow its links, never change a shared file.
        shared = git(project, "ls-files", "--error-unmatch", ".codex/config.toml").returncode == 0
        if path.resolve() != path or shared:
            if not undo:
                yield f"Codex: {path} is a link or part of the repository and stays as it is. By hand:\n{body}", None
            return
        old, new = block(path, None if undo else body, "# %s")
        if not undo and "mcp_servers.jutils" in old and NOTE not in old:
            yield "Codex: another MCP server jutils exists and stays as it is", None
        elif old != new:
            yield (f"Codex: {'remove our block from' if undo else 'add the read-only MCP server jutils to'} {path}"
                   + ("" if undo else ". Keep this file out of commits. Codex reads it once you trust the project")), (
                lambda: path.unlink() if not new.strip() else write(path, new))
        elif not undo:
            yield "Codex: the MCP server jutils is already connected", None


def steps(project, undo):
    found = False
    files = [(name, path) for name, _, path in clients()]
    if undo:  # The override can be newer than our block.
        files += [(name, path.with_name("AGENTS.md")) for name, path in files if path.name == "AGENTS.override.md"]
    for name, path in files:
        found = True
        old, new = block(path, None if undo else RULE.read_text(), "<!-- %s -->")
        if not undo and "jude-tools guide:" in old:
            yield f"{name}: {tilde(path)} has its own guide to the tools and stays as it is", None
        elif old != new and not (undo and project):
            yield (f"{name}: {'remove our block from' if undo else 'put the rule for these tools into'} {tilde(path)}",
                   lambda p=path, t=new: write(p, t) if t.strip() or p.is_symlink() else p.unlink())
        elif not undo:
            yield f"{name}: the rule in {tilde(path)} is up to date", None
    if not undo and not found:
        yield "No Claude Code, Codex or Gemini CLI found for this account", None
    for folder in [project] if project else [Path(p) for p in connected()] if undo else []:
        if folder.is_dir():
            yield from project_steps(folder, undo)


def main():
    mode, *rest = sys.argv[1:] or [""]
    if mode not in ("plan", "apply", "pending", "plan-undo", "undo") or len(rest) not in (0, 2) or rest[:1] not in ([], ["--project"]):
        raise SystemExit(__doc__)
    project = None
    if rest:
        project = Path(rest[1]).resolve()
        if not project.is_dir():
            raise SystemExit(f"--project: no folder {rest[1]}")
        if project == HOME.resolve() or project in HOME.resolve().parents:
            raise SystemExit("--project: name one project, not your whole home folder")
        if any(ord(c) < 32 or c in '"\\$`' for c in str(project)):
            raise SystemExit("--project: the path has characters that settings files cannot hold safely")
    # Everything is read and checked before the first file changes.
    undo = mode.endswith("undo")
    todo = list(steps(project, undo))
    if mode == "pending":
        raise SystemExit(0 if any(action for _, action in todo) else 3)
    for text, action in todo:
        print("-", text)
        if action and mode in ("apply", "undo"):
            result = action()
            if result is not None and result.returncode:
                raise SystemExit(f"  failed: {result.stdout.strip()}")
    if not undo and not project:
        print("- No project named: the MCP server stays unconnected. The commands work in every folder without it.")
    if mode == "plan":
        if any(action and "the rule for" in text for text, action in todo):
            print(f"\nThe rule, from {tilde(RULE)}:\n\n{RULE.read_text()}")
        print(f"Other agents, such as Cursor: put the text of {tilde(RULE)} into their instructions for every project."
              f"\nTheir MCP server, if they support stdio: command {AGENT}, arguments --mcp --root and the path of one project.")
    if mode.startswith("plan"):
        return
    gone = {str(project)} if project else set(connected()) if mode == "undo" else set()
    kept = [p for p in connected() if p not in gone] + ([str(project)] if project and mode == "apply" else [])
    if kept != connected():
        if kept:
            write(LEDGER, "\n".join(kept) + "\n")
        else:
            LEDGER.unlink()


if __name__ == "__main__":
    main()
