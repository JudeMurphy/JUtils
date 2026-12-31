![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**Find anything in your files, fast. Built for Macs and the AI agents that work on them.**

Every Mac comes with small commands for searching, reading and counting files, such as `grep`, `sed` and `wc`. AI coding agents use them all day. JUtils puts fast versions of them, and more, into one command.

[Try it](#try-it) · [Install](#install) · [Connect your AI agent](#connect-your-ai-agent) · [All benchmarks](bench/results.md)

## Why use it?

- **Less waiting.** Big logs and big projects are where it gains the most.
- **Fewer round trips.** An agent can ask many questions in one call.
- **Less to read.** It can return just the five lines that matter, which saves an agent's tokens.

| Task | JUtils | Speedup |
|---|---:|---:|
| Get 21 numbered lines from a 32 MiB log | 9.1 ms | **121×** vs macOS |
| Do seven small reads in one call | 2.2 ms | **22×** vs macOS |
| Count matches in a 32 MiB log | 7.1 ms | **4.8×** vs macOS |

It isn't first at everything. macOS is quicker at reading a single first line, for example. [See every result](bench/results.md#how-it-compares).

## Try it

After [installing](#install), go to any project folder and search it for `TODO`.

```sh
~/.local/bin/jutils rg -n TODO .
```

Show only the last five errors or warnings in a log. Replace `build.log` with your file.

```sh
~/.local/bin/jutils batch rg -n 'error|warning' build.log :: tail -5
```

Run a command and get a short report with its result, its time and where the full log is.

```sh
~/.local/bin/jutils run git status
```

## Install

You need a Mac, the Xcode Command Line Tools (`xcode-select --install`), [rustup](https://rustup.rs/) and Python 3.9 or newer.

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
git clone https://github.com/JudeMurphy/JUtils.git "$dir"
sh "$dir/scripts/install-agent-tools.sh"
```

This [installer](scripts/install-agent-tools.sh) sets up JUtils, JBash and JTerm's job runner, plus the skills that teach Claude Code and Codex to use them. Already have them? [Update here](docs/agent-setup.md).

## Connect your AI agent

This gives Claude Code read-only access to one project through JUtils. Run it in that project's folder.

```sh
claude mcp add --transport stdio --scope local jutils -- \
  "$HOME/.local/bin/jutils-agent" --mcp --root "$(pwd -P)"
```

Using Codex? [Follow these steps](docs/worker.md#codex-and-claude-code).

## The family

| Tool | What it does |
|---|---|
| **JUtils** | Finds and reads things in files, fast |
| [JBash](https://github.com/JudeMurphy/JBash) | Runs shell scripts with less waiting |
| [JTerm](https://github.com/JudeMurphy/JTerm) | Runs your commands, many at a time |

[Guide](docs/guide.md) · [Agent examples](docs/agent-commands.md) · [Agent skill](.agents/skills/jutils/SKILL.md) · [Limits](bench/results.md#limits)
