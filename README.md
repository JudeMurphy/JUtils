![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**Find anything in your files, fast. Built for Macs and the AI agents that work on them.**

> **Want to install this, or an AI agent asked to?** Go to [Install](#install). One command shows what your Mac still needs and what would change, before anything is installed. It only works on macOS 11 or later.

Every Mac comes with small commands for searching, reading and counting files, such as `grep`, `sed` and `wc`. AI coding agents use them all day. JUtils puts fast versions of them, and more, into one command.

[Try it](#try-it) · [Install](#install) · [Connect your AI agent](#connect-your-ai-agent) · [All benchmarks](bench/results.md)

## What’s new in 1.0.1

Find the first three numbered compiler errors with `jutils grep -nE -m 3 '^error:' build.log`. For supported single files, scanning stops after the requested match. On an Apple M4, finding three diagnostics in a 160,000-line log took 2.93 ms, down from 19.21 ms across 32 alternating pairs. Native grep still led when the first line matched.

Check `jutils --version` and `jutils-agent --version`. The [read-only MCP server](docs/worker.md#codex-and-claude-code) is shared with JBash and JTerm. It reports its version during initialization.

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

One installer sets up JUtils, JBash and JTerm's job runner, plus the skills that teach Claude Code, Codex and other agents to use them. It needs a Mac with macOS 11 or later, the Xcode Command Line Tools and [rustup](https://rustup.rs/). First let it look. This only gets the source and shows what is missing and what would change.

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
if [ "$(uname)" != Darwin ]; then echo 'These tools only work on macOS.'
elif ! xcode-select -p; then echo 'First run xcode-select --install and confirm the window that opens.'
elif if [ -d "$dir" ]; then git -C "$dir" pull --ff-only; else git clone https://github.com/JudeMurphy/JUtils.git "$dir"; fi
then sh "$dir/scripts/install-agent-tools.sh" --plan; fi
```

Happy with the plan? This installs it, tests it and asks before it touches the settings of your agents.

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" --update
```

**AI agents:** show the plan to your user first. The [setup guide](docs/agent-setup.md) has the rest: one project over MCP, updates and how to remove everything.

## Connect your AI agent

The installer puts a short rule into the instructions of your agents after you say yes. Name a project to give Claude Code and Codex read-only access to it over MCP, too.

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" --project "$(pwd -P)"
```

Using another agent, or doing it by hand? [Follow these steps](docs/worker.md#codex-and-claude-code).

## The family

| Tool | What it does |
|---|---|
| **JUtils** | Finds and reads things in files, fast |
| [JBash](https://github.com/JudeMurphy/JBash) | Runs shell scripts with less waiting |
| [JTerm](https://github.com/JudeMurphy/JTerm) | Runs your commands, many at a time |

[Guide](docs/guide.md) · [Agent examples](docs/agent-commands.md) · [Agent skill](.agents/skills/jutils/SKILL.md) · [Limits](bench/results.md#limits)
