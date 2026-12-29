![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**Fastest in our 128 MiB log search.** JUtils returned the last five hits without formatting the other two million matches.

| Agent task | JUtils | Speedup |
|---|---:|---:|
| [Last 5 hits](bench/README.md#last-five-hits-in-large-logs) | 14.73 ms | **152×** vs the previous JUtils |
| [21 numbered lines](bench/results.md#how-it-compares) | 9.1 ms | **121×** vs macOS |
| [Batch 7 reads](docs/benchmarks.md#agent-workflows) | 2.2 ms | **22×** vs macOS |

## Install

macOS · Apple Silicon or Intel · Xcode Command Line Tools · [rustup](https://rustup.rs/) · Python 3.9+

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
git clone https://github.com/JudeMurphy/JUtils.git "$dir" &&
  sh "$dir/scripts/install-agent-tools.sh"
```

The [installer](scripts/install-agent-tools.sh) builds JBash, JUtils and JTerm’s headless tools and links the [JUtils skill](.agents/skills/jutils/SKILL.md) for Codex and Claude Code.

[Updates](docs/agent-setup.md) · [CLI only](docs/guide.md#build-and-use)

## For AI agents

Ask for just the lines you need. A five-hit [MCP preview](bench/README.md#five-matches-over-mcp) cut a 144,422-byte reply to **461 bytes**.

Connect the read-only MCP server once per project. Use [Codex project settings](docs/worker.md#codex-and-claude-code) or run this in the approved project for Claude Code.

```sh
claude mcp add --transport stdio --scope local jutils -- \
  "$HOME/.local/bin/jutils-agent" --mcp --root "$(pwd -P)"
```

[All benchmarks](bench/results.md) · [Commands](docs/guide.md) · [Agent examples](docs/agent-commands.md) · [Limits](bench/results.md#limits)
