![JUtils, fast file tools for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JUtils/main/docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Get [21 numbered lines from the middle of a 32 MiB log](bench/utility-results.json#L58): **JUtils 11 ms** · uutils 41 ms · GNU 127 ms · macOS 1,109 ms

JUtils numbers only the lines you ask for. With macOS and GNU, `cat -n` numbers the whole log first.

## How it compares
Every number is the median time for the whole command, startup included. Lower is better, bold is the lowest. Differences under 5% count as a tie.

### [Read and sort](bench/utility-results.json#L58)

Read 21 lines from the middle of a 32 MiB log, with or without line numbers.

| Tool | Numbered lines | Plain lines |
|---|---:|---:|
| **JUtils** | **11 ms** | **10 ms** |
| macOS | 1,109 ms | 58 ms |
| GNU | 127 ms | 59 ms |
| uutils | 41 ms | 45 ms |

Sort 262,144 paths and keep unique ones, count all lines or read only the first one.

| Tool | Sort | Count lines | First line |
|---|---:|---:|---:|
| **JUtils** | **8.5 ms** | **11 ms** | 6.7 ms |
| macOS | 51 ms | 40 ms | **5.5 ms** |
| GNU | 28 ms | 15 ms | 6.4 ms |
| uutils | 42 ms | 18 ms | 13 ms |

### [Search text](bench/utility-results.json#L138)

Count matches in a 32 MiB log, print numbered hits or search 4,096 files. macOS and GNU use grep.

| Tool | Count | Hits | Folder |
|---|---:|---:|---:|
| **JUtils** | **9.4 ms** | 12 ms | 75 ms |
| macOS | 34 ms | 34 ms | 84 ms |
| GNU | 9.6 ms | 14 ms | 74 ms |
| ripgrep | 11 ms | **11 ms** | **56 ms** |

### [Find files](bench/utility-results.json#L186)

List Rust files in sorted order or count files named `main.rs`. macOS and GNU use find.

| Tool | Rust files | By name |
|---|---:|---:|
| **JUtils** | **8.3 ms** | **7.9 ms** |
| macOS | 12 ms | 12 ms |
| GNU | 8.7 ms | 8.1 ms |
| fd | 20 ms | 19 ms |
| ripgrep | 13 ms | 13 ms |

[Apple M3 Ultra · macOS 27.0.1 · JUtils af6c3cd · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 15.2.0 · fd 10.5.2](bench/utility-results.json)

[31 randomized rounds](bench/utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](bench/README.md).

## Why it’s fast
- `pipe` can select a range before formatting it, avoiding a pipe full of discarded lines.
- `batch` runs independent reads in one process.
- Literal searches scan for bytes without compiling a regular expression.

## Install
Install rustup and the Xcode Command Line Tools first.

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo install --locked --path .
```

```sh
LC_ALL=C jutils pipe cat -n src/main.rs :: sed -n 40,60p
```

## For AI agents
Agents read files all day, and JUtils does many reads in one process. [Seven file reads across 30 parallel jobs](docs/benchmarks.md) finished **2,181 times per second**, separate macOS tools about 110 times (earlier test on an M4 MacBook Air).

Use the [JUtils skill](.agents/skills/jutils/SKILL.md) in Codex or Claude Code. The [read-only MCP server](docs/worker.md#codex-and-claude-code) groups file reads with `jutils_read` and traces symbols with `jutils_understand`. Run it only in approved projects.

## Limits
- macOS head read the first line faster. Ripgrep won the folder search. GNU head and JUtils tied.
- Unsupported forms may call the system utility. A batch refuses unsupported stages.
- Exact replacement is a standalone write. [Read the file safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
