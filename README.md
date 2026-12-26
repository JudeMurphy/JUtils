![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Get [21 numbered lines from the middle of a 32 MiB log](bench/utility-results.json#L58): **JUtils 11 ms** · uutils 41 ms · GNU 127 ms · macOS 1,109 ms

JUtils numbers only the lines you ask for. With macOS and GNU, `cat -n` numbers the whole log first.

## Why use JUtils

- **Nothing new to learn.** `grep`, `sed`, `head`, `sort`, `find` and the other everyday file tools, with the flags and output you know from macOS.
- **It skips work.** Lines you never see are not formatted, and plain text is searched as bytes, without a regular expression.
- **It is checked.** Every benchmark below compares output, errors and exit status with the original tool.

## For AI agents

Agents read files all day, and every read normally starts a new program. JUtils does many reads in one: **seven reads take 2.2 ms instead of 48 ms** with separate macOS tools ([measured on an M4 MacBook Air](docs/benchmarks.md#agent-workflows)).

```sh
LC_ALL=C jutils batch grep -nF 'fn main' src/main.rs ::: sed -n 1,40p Cargo.toml ::: wc -l src/main.rs
```

Paste this into your `AGENTS.md` or `CLAUDE.md`:

```text
Use JUtils for read-only file work, always with LC_ALL=C in front.
- One read: jutils grep -nF text file
- Several reads: one call, jutils batch <read> ::: <read> ::: <read>
- Part of a large log: jutils pipe cat -n file :: sed -n 40,60p
Use the normal tool when JUtils refuses a command.
```

The [read-only MCP server](docs/worker.md#codex-and-claude-code) adds `jutils_read` for grouped reads and `jutils_understand` to find a symbol, its callers and likely tests. It cannot change files, run Git or open a shell. There is also a [skill](.agents/skills/jutils/SKILL.md) for Codex and Claude Code.

## How it compares

**Time** is the median for the whole command, startup included. **Speed** is how often it finishes per second. The last column compares each tool with JUtils.

macOS and GNU use their own `cat`, `sed`, `sort`, `grep` and `find`.

### [Get 21 numbered lines from a 32 MiB log](bench/utility-results.json#L58)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **11** | **94** | **Fastest** |
| macOS | 1,109 | 0.9 | 104× slower |
| GNU | 127 | 7.8 | 12× slower |
| uutils | 41 | 24 | 3.9× slower |

### [Sort 262,144 paths, keep unique ones](bench/utility-results.json#L90)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **8.5** | **117** | **Fastest** |
| macOS | 51 | 20 | 5.9× slower |
| GNU | 28 | 35 | 3.3× slower |
| uutils | 42 | 24 | 4.9× slower |

### [Count matches in a 32 MiB log](bench/utility-results.json#L138)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **9.4** | **107** | Tied |
| macOS | 34 | 30 | 3.6× slower |
| GNU | 9.6 | 104 | tie |
| ripgrep | 11 | 95 | 1.1× slower |

### [Find every main.rs in a folder](bench/utility-results.json#L204)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.9** | **127** | Tied |
| macOS | 12 | 85 | 1.5× slower |
| GNU | 8.1 | 124 | tie |
| fd | 19 | 52 | 2.5× slower |
| ripgrep | 13 | 78 | 1.6× slower |

<details>
<summary><strong>Six more tasks, including the one macOS wins and the one ripgrep wins</strong></summary>

### [Get 21 plain lines from a 32 MiB log](bench/utility-results.json#L74)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **10** | **98** | **Fastest** |
| macOS | 58 | 17 | 5.7× slower |
| GNU | 59 | 17 | 5.8× slower |
| uutils | 45 | 22 | 4.4× slower |

### [Count all lines](bench/utility-results.json#L106)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **11** | **90** | **Fastest** |
| macOS | 40 | 25 | 3.6× slower |
| GNU | 15 | 68 | 1.3× slower |
| uutils | 18 | 54 | 1.7× slower |

### [Read the first line](bench/utility-results.json#L122)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.7** | **150** | Not first |
| macOS | 5.5 | 181 | 1.2× faster |
| GNU | 6.4 | 156 | tie |
| uutils | 13 | 79 | 1.9× slower |

### [Print numbered hits](bench/utility-results.json#L154)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **12** | **83** | Tied |
| macOS | 34 | 29 | 2.9× slower |
| GNU | 14 | 74 | 1.1× slower |
| ripgrep | 11 | 88 | tie |

### [Search 4,096 files](bench/utility-results.json#L170)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **75** | **13** | Not first |
| macOS | 84 | 12 | 1.1× slower |
| GNU | 74 | 14 | tie |
| ripgrep | 56 | 18 | 1.3× faster |

### [List Rust files in order](bench/utility-results.json#L186)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **8.3** | **120** | Tied |
| macOS | 12 | 80 | 1.5× slower |
| GNU | 8.7 | 114 | tie |
| fd | 20 | 50 | 2.4× slower |
| ripgrep | 13 | 78 | 1.5× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JUtils af6c3cd · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 15.2.0 · fd 10.5.2](bench/utility-results.json)

[31 randomized rounds](bench/utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](bench/README.md).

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

## Limits
- macOS head read the first line faster. Ripgrep won the folder search. GNU head and JUtils tied.
- Unsupported forms may call the system utility. A batch refuses unsupported stages.
- Exact replacement is a standalone write. [Read the file safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
