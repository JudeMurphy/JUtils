![JUtils, fast file tools for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JUtils/main/docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Biggest measured lead over each competitor: **104× macOS · 12× GNU · 4.9× uutils · 2.5× fd · 1.6× ripgrep**

The 104× is a real job: [21 numbered lines from a 32 MiB log](bench/utility-results.json#L58) take **11 ms** instead of **1.1 seconds**, because JUtils numbers only the lines you ask for.

## How it compares
JU shows JUtils median time in ms including startup, and ratios show how many times as long the others took (below 1× means faster).

### [Read and sort](bench/utility-results.json#L58)

Read 21 lines with or without numbers, sort 262,144 paths and keep unique ones, count lines or read the first line. Mac is macOS and uu is uutils.

| Task | JU | Mac | GNU | uu |
|---|---:|---:|---:|---:|
| Num. | **11** | 104× | 12× | 3.9× |
| Slice | **10** | 5.7× | 5.8× | 4.4× |
| Sort | **8.5** | 5.9× | 3.3× | 4.9× |
| Lines | **11** | 3.6× | 1.3× | 1.7× |
| First | **6.7** | 0.8× | tie | 1.9× |

### [Search text](bench/utility-results.json#L138)

Count matches in a 32 MiB log, print numbered hits or search 4,096 files. Mac and GNU use grep. The rg column is ripgrep.

| Task | JU | Mac | GNU | rg |
|---|---:|---:|---:|---:|
| Count | **9.4** | 3.6× | tie | 1.1× |
| Hits | **12** | 2.9× | 1.1× | tie |
| Folder | **75** | 1.1× | tie | 0.8× |

### [Find files](bench/utility-results.json#L186)

List Rust files in sorted order or count files named `main.rs`. macOS and GNU use find.

| Tool | Rust files | By name |
|---|---:|---:|
| JUtils | **8.3** | **7.9** |
| macOS | 1.5× | 1.5× |
| GNU | tie | tie |
| fd | 2.4× | 2.5× |
| rg | 1.5× | 1.6× |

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
Agents read files all day, and JUtils does many reads in one process. [Seven file reads across 30 parallel jobs](docs/benchmarks.md) ran at **19.86×** the throughput of separate macOS tools (earlier test on an M4 MacBook Air).

Use the [JUtils skill](.agents/skills/jutils/SKILL.md) in Codex or Claude Code. The [read-only MCP server](docs/worker.md#codex-and-claude-code) groups file reads with `jutils_read` and traces symbols with `jutils_understand`. Run it only in approved projects.

## Limits
- macOS head read the first line faster. Ripgrep won the folder search. GNU head and JUtils tied.
- Unsupported forms may call the system utility. A batch refuses unsupported stages.
- Exact replacement is a standalone write. [Read the file safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
