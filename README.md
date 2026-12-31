![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**Pull five lines out of two million matches.** JUtils returned five numbered lines from a warm 128 MiB log in [**14.73 ms**](bench/README.md#last-five-hits-in-large-logs). The fastest external pipeline we tested, `rg` with `uutils tail`, took 185.72 ms.

[Install](#install) · [Agent skill](.agents/skills/jutils/SKILL.md) · [Connect MCP](#connect-mcp) · [Benchmarks](#benchmarks)

## For AI agents

Find the last five errors or warnings in `build.log`, with line numbers and in file order.

```sh
LC_ALL=C ~/.local/bin/jutils batch rg -n 'error|warning' build.log :: tail -5
```

`::` filters a result. `:::` separates independent reads. Try this in the JUtils checkout to see both ends of a file and its line count in one call.

```sh
LC_ALL=C ~/.local/bin/jutils batch \
  head -5 src/main.rs ::: tail -5 src/main.rs ::: wc -l src/main.rs
```

For `rg`, exit `1` means no match and `2` means an error. Keep `LC_ALL=C` local to byte-oriented reads. To run a test and keep its full log, use [`jutils run`](docs/agent-commands.md) with the project’s usual test command.

### Connect MCP

Reuse one read-only connection per approved project and permission scope. Follow the [Codex setup](docs/worker.md#codex-and-claude-code) or run this at the approved project root for Claude Code.

```sh
claude mcp add --transport stdio --scope local jutils -- \
  "$HOME/.local/bin/jutils-agent" --mcp --root "$(pwd -P)"
```

Send these arguments to `jutils_read` for the first five numbered lines containing `error`.

```json
{"reads":[["rg","-nF","-m","5","error","build.log"]]}
```

**[144,422 bytes → 461 bytes](bench/README.md#five-matches-over-mcp)** per reply on a 128 KiB log. The old worker sent all 2,048 matches for the agent to trim. The new worker sends five and still checks the whole file for binary data. Check every result’s status. The `::` and `:::` separators are CLI-only.

## Benchmarks

| Agent task | JUtils | Speedup |
|---|---:|---:|
| [Last five hits in 128 MiB](bench/README.md#last-five-hits-in-large-logs) | 14.73 ms | **152×** vs prior JUtils |
| [21 numbered lines in 32 MiB](bench/results.md#how-it-compares) | 9.1 ms | **121×** vs macOS |
| [Batch seven reads](docs/benchmarks.md#agent-workflows) | 2.2 ms | **22×** vs macOS |
| [Two words in a 32 MiB log](bench/results.md#several-words-in-a-large-log) | 9.3 ms | **4.6×** vs the build before |
| [30 agents, each searching 4,000 files](bench/results.md#searching-whole-folders), on a quiet Mac | 1,011 ms | **3.3×** vs prior JUtils |
| [`git status`, 1,100 to 6,600 files](bench/results.md#git-status-and-diff) | 5.3 to 8.6 ms | **2.3× to 3.1×** vs Git |
| [30 agents, each with `git grep` in 6,600 files](bench/results.md#more-git-questions-without-git) | 690 ms | **9.2×** vs Git |
| [Another symbol in an open session](bench/results.md#questions-in-an-open-session), 4,468 files | 41.6 ms | **2.7×** vs prior JUtils |

For [five early hits without line numbers](bench/README.md#first-five-hits-without-line-numbers), one client went from **5.88 to 2.84 ms**. With 30 clients, the whole group went from **17.57 to 10.16 ms** and median peak memory per process fell from **33.02 to 3.34 MiB**. This test used a warm 8 MiB log, 512-byte lines clipped to 200 bytes and JUtils `5dbd3e6` as the baseline.

## Install

macOS · Apple Silicon or Intel · Xcode Command Line Tools · [rustup](https://rustup.rs/) · Python 3.9+

Already installed? [Check or update the existing tools](docs/agent-setup.md). [CLI only](docs/guide.md#build-and-use)

On a fresh Mac, clone JUtils and review the [installer](scripts/install-agent-tools.sh).

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
git clone https://github.com/JudeMurphy/JUtils.git "$dir"
```

Run the reviewed installer as your own user. It builds JBash, JUtils and JTerm’s headless tools and links their skills for Codex and Claude Code.

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" &&
  python3 -I "$HOME/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py"
```

[All benchmarks](bench/results.md) · [Commands](docs/guide.md) · [Agent examples](docs/agent-commands.md) · [Limits](bench/results.md#limits)
