![JUtils, fast file tools for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JUtils/main/docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Biggest measured lead over each competitor: **150× macOS · 9.6× GNU · 3.4× uutils · 3.6× fd · 1.8× ripgrep**

The 150× is a real job: [21 numbered lines from a 32 MiB log](bench/utility-results.json#L59) take **6.9 ms** instead of **1.03 seconds**, because JUtils numbers only the lines you ask for.

## How it compares
JUtils shows its median time including startup. The others show how many times as long they took (below 1× means they were faster).

### [Read and sort](bench/utility-results.json#L59)

Read 21 lines from a 32 MiB log with or without line numbers, or sort 262,144 paths and keep unique ones.

| Tool | Number | Range | Sort |
|---|---:|---:|---:|
| **JUtils** | **6.9 ms** | **6.0 ms** | **4.7 ms** |
| macOS | 150× | 8.3× | 8.2× |
| GNU | 9.6× | 7.9× | 3.2× |
| uutils | 2.4× | 2.4× | 3.4× |

Count all lines or read only the first one.

| Tool | Count lines | First line |
|---|---:|---:|
| **JUtils** | **6.1 ms** | **3.6 ms** |
| macOS | 5.3× | 0.8× |
| GNU | 1.3× | 0.9× |
| uutils | 1.5× | 1.9× |

### [Search text](bench/utility-results.json#L144)

Count matches in a 32 MiB log, print numbered hits or search 4,096 files. macOS and GNU use grep.

| Tool | Count | Hits | Folder |
|---|---:|---:|---:|
| **JUtils** | **5.3 ms** | **5.8 ms** | **35 ms** |
| macOS | 5.5× | 5.1× | 2.2× |
| GNU | 1.2× | 1.8× | 1.9× |
| ripgrep | 1.3× | 1.4× | 1.8× |

### [Find files](bench/utility-results.json#L195)

List Rust files in sorted order or count files named `main.rs`. macOS and GNU use find.

| Tool | Rust files | By name |
|---|---:|---:|
| **JUtils** | **6.3 ms** | **6.6 ms** |
| macOS | 1.5× | 1.5× |
| GNU | 1.1× | tie |
| fd | 3.6× | 2.8× |
| ripgrep | 1.5× | 1.5× |

[Apple M3 Ultra · macOS 27.0.1 · JUtils a797c93 · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 15.2.0 · fd 10.5.2](bench/utility-results.json)

[31 randomized rounds](bench/utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](bench/README.md).

## Why it’s fast
- `pipe` can select a range before formatting it, avoiding a pipe full of discarded lines.
- `batch` runs independent reads in one process.
- Large searches split work across readers and check the results before printing.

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
- macOS and GNU head read the first line faster. GNU find tied on the name count.
- Unsupported forms may call the system utility. A batch refuses unsupported stages.
- Exact replacement is a standalone write. [Read the file safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
