# Set up JBash, JUtils and JTerm for an AI agent

Give your agent this request on a new Mac. Specify the folder it may read.

> Set up the three tools using [the agent setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md). Check existing installs first. Enable the fast paths in my agent clients. Keep MCP access within the project I approve. Verify the installed tools and a fresh client connection, and tell me what still needs a restart.

The combined install supports Apple silicon and Intel Macs. It installs the headless JTerm helpers. The [windowed app](https://github.com/JudeMurphy/JTerm#install) is optional. On other systems use the project's native tools. Never run a downloaded installer from an unreviewed source or copy binaries, credentials or configuration from another machine.

## 1. Install or update as the account owner

For an existing installation, look for `~/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py` first. If present, run it with `python3 -I` and review the result. **Older installers ignore arguments and may install even when given `--check`.** Only use the flags below with a reviewed installer that supports them.

Use the [Xcode Command Line Tools](https://developer.apple.com/xcode/resources/), [rustup](https://rustup.rs/) and Python 3.9 or later. Use the normal account home, without sudo. Put the checkout in a trusted, user-owned directory. On a fresh Mac, fetch the installer for review.

```sh
base="$HOME/.local/share/jude-tools"
mkdir -p "$base"
git clone --branch main https://github.com/JudeMurphy/JUtils.git "$base/JUtils"
```

If the checkout already exists, reuse it. Inspect its origin, branch and changes first. Use a reviewed revision of the [installer](../scripts/install-agent-tools.sh) and its sibling repositories. The following command clones missing siblings, builds locked releases, verifies and installs JUtils with JCore, and links the skills. Existing checkouts must be clean on `main`. It leaves their revisions in place.

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh"
```

For an approved update use the same command with `--update` to fast-forward all three checkouts. If an older installer lacks these options, update the clean JUtils checkout first with `git pull --ff-only origin main` from its root. Stop on conflicts. Preserve local changes and custom skills.

## 2. Make the tools discoverable

Use the absolute executables in `$HOME/.local/bin`, or prepend that directory to the agent process's `PATH` once. Check `command -v` for `jbash`, `jutils`, `jutils-agent`, `jterm-jobs` and `jterm-exec` in a fresh client. Use the project’s required interpreter and test runner. Leave the login shell unchanged.

The installer links all three skills into the [user skills directory](https://developers.openai.com/codex/skills/) at `~/.agents/skills` and [Claude Code](https://code.claude.com/docs/en/skills) at `~/.claude/skills`. It honors `CODEX_HOME` and `CLAUDE_CONFIG_DIR`, and keeps earlier installations in `~/.codex/skills`. Rerun after changing client homes.

For clients that use instruction files, merge this block once into the user’s approved agent guidance. Preserve other rules. For clients without skills, use it as the project instructions.

```text
Choose the installed tools automatically. Use JBash for shell commands and JTerm's jterm-jobs for independent processes. Reuse a private session for one task, project and permission level. Keep explicit interpreters, approvals and required test runners.
For reads, reuse the approved JUtils MCP connection. Group independent inputs with jutils_read, several literals with jutils_search_many and related symbols with one jutils_understand query array. Inspect snippets, limits and every status. Read again after edits.
Without MCP, group byte-oriented reads with LC_ALL=C jutils batch. Keep locale changes local to the read. Use the native tool for unsupported syntax. Respect refusals and never retry writes automatically.
```

## 3. Connect the approved project

From the approved project run `pwd -P` and `printf '%s\n' "$HOME/.local/bin/jutils-agent"`. Use those literal absolute paths. Keep the project root narrow. Check for an existing `jutils` entry first and preserve unrelated settings. The installer leaves client configuration and trust decisions to the user and agent.

- **Codex** — Merge the [project TOML example](worker.md#codex-and-claude-code) into the trusted project’s `.codex/config.toml`. Keep machine-specific paths out of shared commits.
- **Claude Code** — For a [local registration](https://code.claude.com/docs/en/mcp) run the command below once from the approved project.
- **Other MCP clients** — Register the same executable over stdio with separate arguments `--mcp`, `--root` and the project path. Keep the connection open for related requests.

```sh
claude mcp add --transport stdio --scope local jutils -- "$HOME/.local/bin/jutils-agent" --mcp --root "$(pwd -P)"
```

Default MCP exposes four read-only tools. Only add `--trusted-git` for an explicitly trusted repository that needs changes and impact analysis. A permission change requires a new connection. The worker runs with the account’s permissions. JTerm programs have no filename filter.

## 4. Prove the optimizations are active

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" --check
```

This [local check](../scripts/check-agent-tools.py) uses a disposable project. It checks the skill links, CLI batching, real reads through both JCore hosts, and two lookups on one MCP connection. It never pulls or installs. The second lookup must reuse both files without rescanning or parsing either.

For a client that advertises `rg -N`, run `["rg","-N","-m","1","def|return","one.py"]` on an approved example with `def probe():` on the first line. Expect status 0 and `def probe():` followed by a newline. The same query with `-n` should start with `1:`. With an older server, keep using `-n` until the next connection to the updated binary.

1. Open a fresh client connection. Check `codex mcp get jutils` or `claude mcp get jutils` where available. Run `jutils_read` on two approved files. Check each status. Local checks alone cannot confirm which server a running client uses.
2. Run `jutils_understand` twice for a known symbol in a small source directory. Inspect `snippets` for definitions, callers and likely tests. Check `index.reused`, `index.rescanned` and `index.parsed`. After an edit, ask again. JUtils checks the file list and every file before reuse. Cold, changed or evicted files can require fresh scans.
3. Reuse a private [JBash session](https://github.com/JudeMurphy/JBash/blob/main/docs/session.md) for shell state and a [JTerm session](https://github.com/JudeMurphy/JTerm/tree/main/Tools/Jobs) for independent jobs. Compatible queued reads can share a call, up to four at once. Group known reads directly. Keep writes ordered and inspect every reply and `done.ok`.

If JCore is unavailable, check ownership and permissions on `~/.local/lib/libjcore.dylib` and its parent directories. Use the real account home and trusted regular files. Never load a project-supplied library. If a client still lacks snippets or search counters, check its executable path and reconnect after saving work. For shell batches keep macOS `COMMAND_MODE` unset or `unix2003` when compatible. Use `LC_ALL=C` only on byte-oriented reads, never globally or on locale-sensitive sorting, builds or tests.
