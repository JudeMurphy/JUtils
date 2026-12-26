![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Get [21 numbered lines from the middle of a 32 MiB log](bench/utility-results.json#L58): **JUtils 7.0 ms** · uutils 16 ms · GNU 65 ms · macOS 1,020 ms

JUtils numbers only the lines you ask for. With macOS and GNU, `cat -n` numbers the whole log first.

## Why use JUtils

- **Nothing new to learn.** `grep`, `sed`, `head`, `sort`, `find` and the other everyday file tools, with the flags and output you know from macOS.
- **It uses your whole Mac.** A folder search runs on several cores by itself. No setting needed.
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

The [read-only MCP server](docs/worker.md#codex-and-claude-code) adds `jutils_read` for grouped reads and `jutils_understand` to find a symbol, its callers and likely tests. It also offers `jutils_search_many` and, for a trusted checkout launched with `--mcp --trusted-git`, `jutils_impact`. It cannot edit files or open a shell. There is also a [skill](.agents/skills/jutils/SKILL.md) for Codex and Claude Code.

## How it compares

**Time** is the median for the whole command, startup included. **Speed** is how often it finishes per second. The last column compares each tool with JUtils.

macOS and GNU use their own `cat`, `sed`, `sort`, `grep` and `find`.

### [Get 21 numbered lines from a 32 MiB log](bench/utility-results.json#L59)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.0** | **142** | **Fastest** |
| macOS | 1,020 | 1.0 | 145× slower |
| GNU | 65 | 15 | 9.3× slower |
| uutils | 16 | 63 | 2.3× slower |

### [Search 4,096 files](bench/utility-results.json#L178)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **37** | **27** | **Fastest** |
| macOS | 74 | 13 | 2.0× slower |
| GNU | 64 | 16 | 1.7× slower |
| ripgrep | 65 | 15 | 1.8× slower |

### [Sort 262,144 paths, keep unique ones](bench/utility-results.json#L93)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **4.7** | **214** | **Fastest** |
| macOS | 38 | 26 | 8.2× slower |
| GNU | 15 | 67 | 3.2× slower |
| uutils | 16 | 64 | 3.4× slower |

### [Count matches in a 32 MiB log](bench/utility-results.json#L144)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **5.3** | **189** | **Fastest** |
| macOS | 29 | 34 | 5.5× slower |
| GNU | 6.5 | 154 | 1.2× slower |
| ripgrep | 7.1 | 141 | 1.3× slower |

<details>
<summary><strong>Six more tasks, including the one macOS and GNU win</strong></summary>

### [Get 21 plain lines from a 32 MiB log](bench/utility-results.json#L76)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.2** | **161** | **Fastest** |
| macOS | 50 | 20 | 8.0× slower |
| GNU | 48 | 21 | 7.7× slower |
| uutils | 15 | 67 | 2.4× slower |

### [Count all lines](bench/utility-results.json#L110)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.7** | **149** | **Fastest** |
| macOS | 33 | 30 | 4.9× slower |
| GNU | 8.8 | 114 | 1.3× slower |
| uutils | 10 | 100 | 1.5× slower |

### [Print numbered hits](bench/utility-results.json#L161)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **5.9** | **171** | **Fastest** |
| macOS | 29 | 34 | 5.0× slower |
| GNU | 10 | 98 | 1.7× slower |
| ripgrep | 7.9 | 126 | 1.4× slower |

### [List Rust files in order](bench/utility-results.json#L195)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.0** | **168** | **Fastest** |
| macOS | 10 | 100 | 1.7× slower |
| GNU | 6.3 | 159 | 1.1× slower |
| fd | 21 | 48 | 3.5× slower |
| ripgrep | 9.4 | 106 | 1.6× slower |

### [Find every main.rs in a folder](bench/utility-results.json#L214)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **5.9** | **170** | Tied |
| macOS | 9.6 | 104 | 1.6× slower |
| GNU | 5.9 | 168 | tie |
| fd | 20 | 49 | 3.5× slower |
| ripgrep | 9.0 | 111 | 1.5× slower |

### [Read the first line](bench/utility-results.json#L127)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **3.6** | **274** | Not first |
| macOS | 2.8 | 360 | 1.3× faster |
| GNU | 3.3 | 305 | 1.1× faster |
| uutils | 7.0 | 142 | 1.9× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JUtils 0f52d19 · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 15.2.0 · fd 10.5.2](bench/utility-results.json)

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
- macOS and GNU head read the first line faster, by less than 1 ms.
- Unsupported forms may call the system utility. A batch can use native head, tail, cat, wc, grep, ls and numeric sed -n ranges over multiple files. It rejects arbitrary scripts and writers.
- Exact replacement is a standalone write. [Read the file safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)

Use `jutils replace < edits.json` for multiple files. Input example
`[{"path":"a","edits":[{"old":"first","new":"second"}]},{"path":"b","edits":[{"old":"red","new":"blue"}]}]`.
Each old value must appear exactly once in the original and spans cannot overlap. Locks and all matches are checked before publication. Each file is exchanged atomically. An interruption or I/O failure during publication can leave a completed prefix. Inspect the files before retrying. Success prints new lines with two lines of context. CLI only.

In a trusted checkout use `jutils changes` for branch, HEAD, five commits, porcelain v2 status, staged and unstaged diffs. Use the indicated Git command to expand shortened patches. Untracked files appear by name. MCP exposes `jutils_changes` with an optional relative root only on a trusted Git server.

On macOS use `jutils wait [--timeout MS] file PATH`, `text PATH LITERAL` for a growing log, or `pid PID` for process exit. The default timeout is 30 seconds. Status 0 means ready, 124 means timeout and 2 means error. Uses kqueue and rescans text on changes, including rewrites and rotation. CLI only.

Use `jutils failures LOG` or MCP `jutils_failures` with a physical relative path for Jest, Playwright, pytest, cargo and Gradle text logs. This returns failure headings, nearby diagnostics and summaries. Exit 2 indicates an unreadable or unrecognized log. Error lines printed by a test are left out once the final summary of that runner follows. Use the runner status as the result. Logs can contain sensitive data, so only use approved test logs.
