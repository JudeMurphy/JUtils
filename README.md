![JUtils, fast file tools for macOS by Jude Murphy](docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Get [21 numbered lines from the middle of a 32 MiB log](bench/utility-results.json#L64): **JUtils 9.1 ms** · uutils 27 ms · GNU 81 ms · macOS 1,106 ms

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

# Change lines in one or more files: all blocks fit exactly once, or nothing changes
jutils edit <<'EOF'
src/main.rs
<<<<<<< SEARCH
    let limit = 10;
=======
    let limit = 20;
>>>>>>> REPLACE
EOF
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

Speed is one half, measured [below](#how-it-compares). The other half is work that an agent no longer has to do itself. We checked each case against ripgrep 16.0.0, GNU grep 3.12, GNU sed 4.10, Coreutils 9.13, uutils 0.13.0 and fd 10.5.2.

|You need|JUtils|The others|
|---|---|---|
|**Many reads at once**|`batch` starts once for files, Git and ripgrep together|One start per command|
|**One read fails**|The rest still runs, the failed read is named, its exit code comes back|In Bash, `a; b` returns only the last code and `a && b` stops|
|**A hit with its function**|`grep --block`|ripgrep and GNU grep: a fixed number of lines|
|**A symbol, its callers and tests**|`understand`|None|
|**Run a test, short answer**|`run` keeps the full log and the exit code|`npm test \| tail` returns the code of `tail`|
|**Only the failures of a test run**|`failures` for five test runners|None|
|**Wait for a line in a log**|`wait`, then shows the end of the log|GNU `tail` waits for a process, not for text|
|**Replace one exact text**|`edit` and `replace` refuse if it occurs twice|GNU `sed -i` changes every matching line|
|**Leave out what Git ignores**|`search-many` and `understand`|ripgrep and fd do it too, GNU grep does not|
|**Answers as JSON**|`understand` and the worker|ripgrep with `--json`|
|**Reads without a shell**|Read-only MCP server|None|

**Where they win:** ripgrep and GNU grep take full regular expressions, and they run on Linux too, JUtils only on macOS. With `-P` they also take look-around and back references, JUtils passes such searches on. All searches against ripgrep, one by one, are in the [benchmarks](docs/benchmarks.md#every-kind-of-search-against-ripgrep).

## How it compares

The rolling macOS comparison across three tools has 76 wins, 18 ties, 17 losses and 9 open cases. JUtils losses include four Git status checkouts, two cat cases, sed ranges, head, the first and last lines of a large log, small-file line counts and one search-many tree. JBash loses two startup cases. JTerm loses startup and two job batches. The five real Git diff comparisons remain open.

The score combines measurements from different runs. The tables below show individual workloads. A median within 5% counts as a tie. Otherwise at least three quarters of the pairs must agree for a win or loss.

**Time** is the median for the whole command, startup included. **Speed** is how often it finishes per second. The last column compares each tool with JUtils.

macOS and GNU use their own `cat`, `sed`, `sort`, `grep` and `find`.

### [Get 21 numbered lines from a 32 MiB log](bench/utility-results.json#L64)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **9.1** | **109** | **Fastest** |
| macOS | 1,106 | 0.9 | 121× slower |
| GNU | 81 | 12 | 8.9× slower |
| uutils | 27 | 36 | 3.0× slower |

### [Search 4,096 files](bench/utility-results.json#L183)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **211** | **4.7** | Tied |
| macOS | 299 | 3.3 | 1.4× slower |
| GNU | 228 | 4.4 | tie |
| ripgrep | 287 | 3.5 | tie |

### [Sort 262,144 paths, keep unique ones](bench/utility-results.json#L98)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.3** | **160** | **Fastest** |
| macOS | 43 | 23 | 6.9× slower |
| GNU | 18 | 57 | 2.8× slower |
| uutils | 20 | 49 | 3.3× slower |

### [Count matches in a 32 MiB log](bench/utility-results.json#L149)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.1** | **141** | **Fastest** |
| macOS | 34 | 29 | 4.8× slower |
| GNU | 9.0 | 111 | 1.3× slower |
| ripgrep | 9.7 | 103 | 1.4× slower |

<details>
<summary><strong>Six more tasks, including the one macOS wins</strong></summary>

### [Get 21 plain lines from a 32 MiB log](bench/utility-results.json#L81)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.8** | **129** | **Fastest** |
| macOS | 54 | 19 | 6.9× slower |
| GNU | 52 | 19 | 6.6× slower |
| uutils | 24 | 41 | 3.1× slower |

### [Count all lines](bench/utility-results.json#L115)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **8.1** | **123** | **Fastest** |
| macOS | 35 | 28 | 4.3× slower |
| GNU | 10 | 100 | 1.2× slower |
| uutils | 13 | 80 | 1.5× slower |

### [Print numbered hits](bench/utility-results.json#L166)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **8.5** | **117** | **Fastest** |
| macOS | 34 | 29 | 4.0× slower |
| GNU | 13 | 78 | 1.5× slower |
| ripgrep | 12 | 85 | 1.4× slower |

### [List Rust files in order](bench/utility-results.json#L202)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **17** | **58** | Tied |
| macOS | 24 | 41 | 1.4× slower |
| GNU | 16 | 62 | tie |
| fd | 28 | 35 | 1.6× slower |
| ripgrep | 20 | 51 | tie |

### [Find every main.rs in a folder](bench/utility-results.json#L221)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **15** | **67** | Tied |
| macOS | 21 | 48 | 1.4× slower |
| GNU | 16 | 63 | tie |
| fd | 25 | 41 | 1.7× slower |
| ripgrep | 16 | 63 | tie |

### [Read the first line](bench/utility-results.json#L132)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.2** | **139** | Not first |
| macOS | 5.0 | 199 | 1.4× faster |
| GNU | 7.0 | 143 | tie |
| uutils | 13 | 74 | 1.9× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JUtils 2156e8d · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 16.0.0 · fd 10.5.2](bench/utility-results.json)

[31 randomized rounds](bench/utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](bench/README.md). Other work kept the Mac busy during this run (load average 51 on 32 cores at the start), so times are higher than on an idle Mac. All tools ran under the same conditions in shuffled order.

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
- `search-many`, measured under “Search 4,096 files”, is close to ripgrep: 211 and 287 ms here, but it led in only 20 of 31 rounds, too few to count as faster by our rule. In an earlier run ripgrep had the lower median. ugrep 7.8.5 was faster than both in a separate run with such files (165 ms, `search-many` 210 ms). `search-many` also leaves out files that Git ignores. If you want every file, use `jutils grep -rnF`.
- Other tools are still faster at some jobs: GNU `cut` at a column of a large file (19 and 50 ms), macOS `diff` at two files that differ (8 and 12 ms) and macOS `grep -C2` in four small files (7 and 8 ms).
- `search-many` and `understand` stay in one Git repository. They leave out other repositories below the folder, and say so. `impact` only works in the repository you are in.
- macOS head reads the first line faster, by about 2 ms.
- For standalone read-only `git status --porcelain`, JUtils declines private directories without opening them. Git handles the fallback and may read their ignore rules, but status prints no file contents.
- Unsupported forms may call the system utility. A batch only reads: it takes `git status`, `diff`, `log`, `show` and `rev-parse`, but no scripts and no commands that write.
- In a batch, uncommitted changes inside a Git submodule are left out without a message. A changed file that needs a clean filter, such as Git LFS, is an error. Use plain Git for both.
- `jutils run` starts one program without a shell. For pipes, `&&` or variables, run a script.
- `jutils failures` can miss a crash message it does not know. The exit status of the test runner decides.
- `jutils edit` and `jutils replace` write files. Each old text must match exactly once. [Read the safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
