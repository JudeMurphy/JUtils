![JUtils, fast file tools for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JUtils/main/docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Get [21 numbered lines from the middle of a 32 MiB log](bench/utility-results.json#L58): **JUtils 11 ms** · uutils 41 ms · GNU 127 ms · macOS 1,109 ms

JUtils numbers only the lines you ask for. With macOS and GNU, `cat -n` numbers the whole log first.

## How it compares

**Time** is the median for the whole command, startup included. **Speed** is how often it finishes per second. **Improvement** is how much faster or slower JUtils is than that tool.

macOS and GNU use their own `cat`, `sed`, `sort`, `grep` and `find`.

### [Get 21 numbered lines from a 32 MiB log](bench/utility-results.json#L58)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **11 ms** | **94/s** | **Fastest** |
| macOS | 1,109 ms | 0.9/s | 104× faster |
| GNU | 127 ms | 7.8/s | 12× faster |
| uutils | 41 ms | 24/s | 3.9× faster |

### [Sort 262,144 paths, keep unique ones](bench/utility-results.json#L90)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **8.5 ms** | **117/s** | **Fastest** |
| macOS | 51 ms | 20/s | 5.9× faster |
| GNU | 28 ms | 35/s | 3.3× faster |
| uutils | 42 ms | 24/s | 4.9× faster |

### [Count matches in a 32 MiB log](bench/utility-results.json#L138)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **9.4 ms** | **107/s** | Tied for first |
| macOS | 34 ms | 30/s | 3.6× faster |
| GNU | 9.6 ms | 104/s | tie |
| ripgrep | 11 ms | 95/s | 1.1× faster |

### [Find every main.rs in a folder](bench/utility-results.json#L204)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **7.9 ms** | **127/s** | Tied for first |
| macOS | 12 ms | 85/s | 1.5× faster |
| GNU | 8.1 ms | 124/s | tie |
| fd | 19 ms | 52/s | 2.5× faster |
| ripgrep | 13 ms | 78/s | 1.6× faster |

<details>
<summary><strong>Six more tasks, including the one macOS wins and the one ripgrep wins</strong></summary>

### [Get 21 plain lines from a 32 MiB log](bench/utility-results.json#L74)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **10 ms** | **98/s** | **Fastest** |
| macOS | 58 ms | 17/s | 5.7× faster |
| GNU | 59 ms | 17/s | 5.8× faster |
| uutils | 45 ms | 22/s | 4.4× faster |

### [Count all lines](bench/utility-results.json#L106)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **11 ms** | **90/s** | **Fastest** |
| macOS | 40 ms | 25/s | 3.6× faster |
| GNU | 15 ms | 68/s | 1.3× faster |
| uutils | 18 ms | 54/s | 1.7× faster |

### [Read the first line](bench/utility-results.json#L122)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **6.7 ms** | **150/s** | Not first |
| macOS | 5.5 ms | 181/s | 1.2× slower |
| GNU | 6.4 ms | 156/s | tie |
| uutils | 13 ms | 79/s | 1.9× faster |

### [Print numbered hits](bench/utility-results.json#L154)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **12 ms** | **83/s** | Tied for first |
| macOS | 34 ms | 29/s | 2.9× faster |
| GNU | 14 ms | 74/s | 1.1× faster |
| ripgrep | 11 ms | 88/s | tie |

### [Search 4,096 files](bench/utility-results.json#L170)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **75 ms** | **13/s** | Not first |
| macOS | 84 ms | 12/s | 1.1× faster |
| GNU | 74 ms | 14/s | tie |
| ripgrep | 56 ms | 18/s | 1.3× slower |

### [List Rust files in order](bench/utility-results.json#L186)

| Tool | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JUtils** | **8.3 ms** | **120/s** | Tied for first |
| macOS | 12 ms | 80/s | 1.5× faster |
| GNU | 8.7 ms | 114/s | tie |
| fd | 20 ms | 50/s | 2.4× faster |
| ripgrep | 13 ms | 78/s | 1.5× faster |

</details>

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
