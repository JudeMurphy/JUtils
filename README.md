![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Get [21 numbered lines from the middle of a 32 MiB log](bench/utility-results.json#L64): **JUtils 11 ms** · uutils 60 ms · GNU 168 ms · macOS 1,488 ms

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

Some commands exist only here. Each one replaces several calls:

```sh
# Many reads in one call: files, Git, ripgrep, with filters after ::
jutils batch git diff --stat ::: rg -nF TODO src ::: cat run.log :: rg '^FAIL' :: tail -n 8

# Run a test: failures, last lines and time, with the exit code of the test
jutils run npm test

# Wait for a job and see the end of its log
jutils wait --timeout 600000 --tail 20 text run.log 'EXIT'

# Only the failures of a Jest, Playwright, pytest, cargo or Gradle log
jutils failures run.log

# Each hit with the function around it
jutils grep -nF --block parse_config src/main.rs

# Find a symbol, its callers and likely tests
jutils understand --root src parse_config

# Several words in one pass, without the files Git ignores
jutils search-many --root src -- TODO FIXME

# Branch, recent commits, status and diffs of a checkout
jutils changes

# Replace exact text and see the changed lines
jutils replace src/main.rs --show < edits.json
```

A batch runs every read. A miss or a missing file is named on stderr, and the first non-zero status comes back at the end.

Paste this into your `AGENTS.md` or `CLAUDE.md`:

```text
Use JUtils for read-only file work, always with LC_ALL=C in front.
- One read: jutils grep -nF text file
- Several reads: one call, jutils batch <read> ::: <read> ::: <read>
- Part of a large log: jutils pipe cat -n file :: sed -n 40,60p
- Test or build: jutils run <command>, without LC_ALL=C and without a pipe to tail
- Log of an earlier run: jutils failures run.log
- Waiting for a job: jutils wait --timeout 600000 --tail 20 text run.log 'EXIT'
Use the normal tool when JUtils refuses a command.
```

The [read-only MCP server](docs/worker.md#codex-and-claude-code) adds `jutils_read` for grouped reads and `jutils_understand` to find a symbol, its callers and likely tests. It also offers `jutils_search_many` and, for a trusted checkout launched with `--mcp --trusted-git`, `jutils_impact`. It cannot edit files or open a shell. There is also a [skill](.agents/skills/jutils/SKILL.md) for Codex and Claude Code.

## Why it beats the others

Speed is one half, measured [below](#how-it-compares). The other half is work that an agent no longer has to do itself. We checked each case against ripgrep 15.2.0, GNU grep 3.12, GNU sed 4.10, Coreutils 9.13, uutils 0.13.0 and fd 10.5.2.

|You need|JUtils|The others|
|---|---|---|
|**Many reads at once**|`batch` starts once for files, Git and ripgrep together|One start per command|
|**One read fails**|The rest still runs, the failed read is named, its exit code comes back|In Bash, `a; b` returns only the last code and `a && b` stops|
|**A hit with its function**|`grep --block`|ripgrep and GNU grep: a fixed number of lines|
|**A symbol, its callers and tests**|`understand`|None|
|**Run a test, short answer**|`run` keeps the full log and the exit code|`npm test \| tail` returns the code of `tail`|
|**Only the failures of a test run**|`failures` for five test runners|None|
|**Wait for a line in a log**|`wait`, then shows the end of the log|GNU `tail` waits for a process, not for text|
|**Replace one exact text**|`replace` refuses if it occurs twice|GNU `sed -i` changes every matching line|
|**Leave out what Git ignores**|`search-many` and `understand`|ripgrep and fd do it too, GNU grep does not|
|**Answers as JSON**|`understand` and the worker|ripgrep with `--json`|
|**Reads without a shell**|Read-only MCP server|None|

**Where they win:** ripgrep and GNU grep searched thousands of small files faster than `search-many`, and both take full regular expressions. They also run on Linux, JUtils only on macOS.

## How it compares

**Time** is the median for the whole command, startup included. **Speed** is how often it finishes per second. The last column compares each tool with JUtils.

macOS and GNU use their own `cat`, `sed`, `sort`, `grep` and `find`.

### [Get 21 numbered lines from a 32 MiB log](bench/utility-results.json#L64)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **11** | **90** | **Fastest** |
| macOS | 1,488 | 0.7 | 134× slower |
| GNU | 168 | 5.9 | 15× slower |
| uutils | 60 | 17 | 5.4× slower |

### [Search 4,096 files](bench/utility-results.json#L183)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **243** | **4.1** | Not first |
| macOS | 166 | 6.0 | 1.5× faster |
| GNU | 143 | 7.0 | 1.7× faster |
| ripgrep | 159 | 6.3 | 1.5× faster |

### [Sort 262,144 paths, keep unique ones](bench/utility-results.json#L98)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **12** | **85** | **Fastest** |
| macOS | 56 | 18 | 4.7× slower |
| GNU | 32 | 31 | 2.7× slower |
| uutils | 50 | 20 | 4.2× slower |

### [Count matches in a 32 MiB log](bench/utility-results.json#L149)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **10** | **99** | Tied |
| macOS | 40 | 25 | 4.0× slower |
| GNU | 10 | 96 | tie |
| ripgrep | 12 | 83 | 1.2× slower |

<details>
<summary><strong>Six more tasks, including the one macOS wins</strong></summary>

### [Get 21 plain lines from a 32 MiB log](bench/utility-results.json#L81)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **12** | **82** | **Fastest** |
| macOS | 69 | 15 | 5.6× slower |
| GNU | 69 | 15 | 5.6× slower |
| uutils | 62 | 16 | 5.1× slower |

### [Count all lines](bench/utility-results.json#L115)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **15** | **68** | **Fastest** |
| macOS | 44 | 23 | 3.0× slower |
| GNU | 19 | 51 | 1.3× slower |
| uutils | 21 | 47 | 1.5× slower |

### [Print numbered hits](bench/utility-results.json#L166)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **12** | **83** | Tied |
| macOS | 43 | 23 | 3.6× slower |
| GNU | 18 | 56 | 1.5× slower |
| ripgrep | 16 | 63 | tie |

### [List Rust files in order](bench/utility-results.json#L202)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **11** | **92** | Tied |
| macOS | 16 | 64 | 1.4× slower |
| GNU | 10 | 99 | tie |
| fd | 22 | 46 | 2.0× slower |
| ripgrep | 14 | 70 | 1.3× slower |

### [Find every main.rs in a folder](bench/utility-results.json#L221)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **12** | **84** | Tied |
| macOS | 16 | 62 | 1.3× slower |
| GNU | 11 | 91 | tie |
| fd | 22 | 46 | 1.8× slower |
| ripgrep | 15 | 68 | tie |

### [Read the first line](bench/utility-results.json#L132)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.6** | **151** | Not first |
| macOS | 5.0 | 200 | 1.3× faster |
| GNU | 6.5 | 154 | tie |
| uutils | 13 | 79 | 1.9× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JUtils fa72594 · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 15.2.0 · fd 10.5.2](bench/utility-results.json)

[31 randomized rounds](bench/utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](bench/README.md). Other work kept the Mac busy during this run (load average 52 on 32 cores at the start), so times are higher than on an idle Mac. All tools ran under the same conditions in shuffled order.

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
- `search-many`, measured under “Search 4,096 files”, was slower than GNU grep, macOS grep and ripgrep. It also leaves out files that Git ignores. If you want every file, `jutils grep -rnF` took 140 ms in the same run, level with ripgrep (159 ms) and GNU grep (143 ms).
- macOS head reads the first line faster, by about 2 ms.
- Unsupported forms may call the system utility. A batch only reads: it takes `git status`, `diff`, `log`, `show` and `rev-parse`, but no scripts and no commands that write.
- In a batch, uncommitted changes inside a Git submodule are left out without a message. A changed file that needs a clean filter, such as Git LFS, is an error. Use plain Git for both.
- `jutils run` starts one program without a shell. For pipes, `&&` or variables, run a script.
- `jutils failures` can miss a crash message it does not know. The exit status of the test runner decides.
- `jutils replace` writes files. Each old text must match exactly once. [Read the safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
