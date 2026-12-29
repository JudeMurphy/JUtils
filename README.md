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

**[Set up all three tools on a new Mac](docs/agent-setup.md)**. The guide covers installation, JCore, Codex and Claude Code skills, project-scoped MCP and a check for warm searches.

Agents read files all day, and every read normally starts a new program. JUtils does many reads in one: **seven reads take 2.2 ms instead of 48 ms** with separate macOS tools ([measured on an M4 MacBook Air](docs/benchmarks.md#agent-workflows)).

```sh
LC_ALL=C jutils batch grep -nF 'fn main' src/main.rs ::: sed -n 1,40p Cargo.toml ::: wc -l src/main.rs
```

With a matching [JBash](https://github.com/JudeMurphy/JBash) build, a batch can stay inside the shell even when a single-file `grep` or `cat` feeds `:: head` or `:: tail`. Try this from the JUtils checkout.

```sh
LC_ALL=C jutils batch grep -nF "fn main" src/main.rs :: head -n 2 ::: cat README.md :: tail -n 3
```

To preview a search, run `LC_ALL=C jutils batch rg -n 'error|warning' log :: head -5`. In `jutils_read`, send `["rg","-n","-m","5","error|warning","log"]`. Both approaches check through EOF. They stop keeping lines after the fifth hit.

With **30 readers** looking for the last five lines of a cold 4 MiB file, median time fell from 12.19 to **10.65 ms**. Ripgrep 16 took 19.51 ms and macOS grep took 70.08 ms. When the first five lines matched, grep finished in 8.95 ms, ripgrep in 8.89 ms and JUtils in 8.99 ms. Those results are too close to rank. The other tools can stop reading early. [Reproduce the 21 rounds](bench/README.md#first-and-last-matches).

For wide log lines, try `LC_ALL=C jutils batch tail -5 log :: cut -c1-20`. In a test with 30 clients, each batch repeated that preview four times on four 2 MiB lines. Median peak RSS per client fell from **41.55 to 3.45 MiB**, a 12× reduction. Median time for the group fell from **46.06 to 39.24 ms**, with 31 wins in 31 pairs. A 4 KiB file showed no clear timing gain. [Reproduce the measurement](docs/guide.md#wide-log-benchmark).

In `jutils_read` and JCore, request `["preview","tail","5","200","log"]` to see up to 200 bytes from each of the last five lines. Use `"head"` for the first five. This can fit under the 256 KiB reply limit even when a single line is larger. It counts bytes, so a split character can return `out_hex`. For character positions, use the CLI in a UTF-8 locale.

These commands combine several steps.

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

For a log of 32,768 passing Rust tests, `jutils failures` took **3.96 ms**, down from 20.59 ms. With colored test results it took **4.81 ms**, down from 20.62 ms. A log of eight tests showed no clear speedup. [See the paired runs and summary-only comparisons](docs/guide.md#test-log-benchmark).

Paste this into your `AGENTS.md` or `CLAUDE.md`:

```text
Use JUtils for read-only file work, always with LC_ALL=C in front.
- One read: jutils grep -nF text file
- Several reads: one call, jutils batch <read> ::: <read> ::: <read>
- Part of a large log: jutils pipe cat -n file :: sed -n 40,60p
- Test or build: jutils run <command>, without LC_ALL=C and without a pipe to tail
- Log of an earlier run: jutils failures run.log
- Waiting for a job: jutils wait --timeout 600000 --tail 20 text run.log 'EXIT'
Use the normal tool for unsupported syntax. Respect permission and private-path refusals.
```

### Read-only MCP for Codex and Claude Code

[Connect the server](docs/worker.md#codex-and-claude-code) once per project and permission scope. It sends guidance when the client connects. The [agent skill](.agents/skills/jutils/SKILL.md) covers both MCP and the CLI.

- Read the start of a file and count its lines with `jutils_read`
  `{"reads":[["head","-n","5","README.md"],["wc","-l","README.md"]]}`
- Preview the first five matching lines in one file with `jutils_read`
  `{"reads":[["rg","-nF","-m","5","JUtils","README.md"]]}`
- Find related symbols, callers and likely tests with `jutils_understand`
  `{"root":"src","query":["main","request"]}`
- Search project files for several strings with `jutils_search_many`
  `{"root":"src","terms":["fn main","fn request"]}`

Keep the connection open to reuse the project readers. The server groups up to four compatible queued reads without waiting for more. Each request gets its own reply. If you already know all the reads, send one `reads` array.

On an M3 Ultra, starting a fresh native MCP worker and reading one line took **1.49 ms**, down from 2.01 ms. The next read on that connection took **0.033 ms**. With 30 workers the first replies arrived in 7.65 ms for the group, down from 8.12 ms. Peak memory rose by 40–48 KiB per worker across the tested group sizes. [31 randomized pairs, launch methods and CPU measurements](docs/guide.md#first-worker-request).

When only five hits were needed from 2,048 matching lines, `-m 5` reduced the median MCP reply from **144,422 to 461 bytes**. One open client took **0.151 ms** instead of 0.349 ms. With 30 clients the group took 1.184 ms instead of 2.169 ms. These measure a warm connection on an M3 Ultra, including pipe traffic. [Reproduce the comparison and the separate fresh-process runs](bench/README.md#five-matches-over-mcp).

The `jutils_understand` example above returns one result per symbol, in order. Check each `status`, then look in `context.snippets` for definitions, callers and likely tests. Each snippet gives the path, matching line and up to two lines of code on either side. Check `clipped` before relying on a long line.

After an edit, repeat the query on the same connection. JUtils lists eligible files again and verifies their bytes before reusing results. In each result’s `context.index`, `reused` counts verified matches and misses, `rescanned` counts fresh text scans and `parsed` counts new syntax parses. [How freshness checks and limits work](docs/worker.md).

The server cannot edit files or open a shell. In a trusted checkout, `--mcp --trusted-git` also enables `jutils_changes` and `jutils_impact`.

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

The macOS comparison across three tools before the [Rust changes below](#rust-and-blood) recorded 76 wins, 18 ties, 17 losses and 9 open cases. JUtils losses include four Git status checkouts, two cat cases, sed ranges, head, the first and last lines of a large log, small-file line counts and one search-many tree. JBash loses two startup cases. JTerm loses startup and two job batches. The five real Git diff comparisons remain open.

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

This earlier run used a different path list. See [Rust and Blood](#rust-and-blood) for the new `C.UTF-8` results.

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

This earlier run used `wc -l`. The [new test](#rust-and-blood) counts both lines and bytes with `wc -lc`.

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

### Read the first and last lines together

In `jutils_read`, send `[["head","-5","build.log"],["tail","-5","build.log"]]` as the `reads` array. With 30 persistent MCP clients reading one cached 4 MiB file, the median fell from **1.42 to 0.93 ms**. For the equivalent `-n 5` requests it fell from **2.11 to 0.95 ms**. On a 4 KiB file the short form improved, while `-n 5` was about even. [Reproduce the paired previews](docs/guide.md#paired-head-and-tail).

### Read several sections from one log

Use `jutils sed -n '1,3p;20,22p' build.log` for two sections in one pass. Overlapping ranges repeat each matching line in file order. The reader checks through EOF before writing.

For nine lines spread across a cached 48 MiB file, one client took **8.23 ms** instead of 80.66 ms. With 30 clients the group took **28.52 ms** instead of 507.81 ms. The fastest rival, mawk, took 95.34 ms at 30 clients. Peak memory per process rose from 1.78 to 2.95 MiB on this file because the previous build used macOS sed. At 16 MiB it fell from **19.05 to 2.95 MiB**. macOS sed won at 4 KiB with 1 and 10 clients.

[Reproduce the range comparison](bench/README.md#several-sections-of-a-log) on macOS. Medians cover 11 shuffled rounds per group on an Apple M3 Ultra.

With **cold input pages** on a shared 48 MiB file, 30 fresh CLI processes took **25.57 ms** with read-ahead, down from 166.39 ms without it. On the same input mawk took 100.63 ms and macOS sed took 1,436.08 ms. Cached CLI reads showed no consistent gain.

With **30 persistent MCP workers**, checking disk activity and requesting the next section earlier cut the median from 25.79 to **23.99 ms** on cold pages and from 21.77 to **20.57 ms** on cached pages compared with the timer in `da23185`. [Compare both runs and cache states](docs/guide.md#cold-and-warm-range-reads).

### Count matches in large logs

On a cached 48 MiB log, `jutils rg -cF needle log` used **3.25 MiB** of peak memory per process, down from **51.34 MiB**. The reader works on complete lines in blocks. A long line crossing blocks needs extra space.

With one match every 64 lines, 30 clients finished in **25.02 ms**, down from 46.45 ms. GNU grep took 28.77 ms, ripgrep 38.73 ms and macOS grep 476.14 ms. For a single client JUtils’ parallel grep was faster, 5.10 ms against 8.64 ms for JUtils rg, with 10.44 MiB of peak memory. Small files showed no consistent gain.

[Reproduce the dense and sparse log runs](bench/README.md#large-log-counts) on macOS. These medians cover 15 shuffled rounds per group on an Apple M3 Ultra.

### Count matching lines

In the earlier eabe87d build, `jutils rg -cF x log` counted 2,097,152 matching lines in **3.17 ms**, down from 16.99 ms. Peak memory fell from **41.30 to 7.30 MiB**. That build removed the list of match positions and could check eight bytes at a time for frequent single-byte literals.

This was a dense 4 MiB stress test. GNU grep took 22.62 ms, ripgrep 34.02 ms and macOS grep 93.53 ms. All three used less peak memory. On 4 KiB, macOS grep was slightly faster than JUtils rg for a single client. See [positive and inverted counts at 1, 10 and 30 clients](bench/README.md#count-matching-lines) for 21 shuffled rounds on an Apple M3 Ultra with macOS 27.0.1.

### First five matches in one file

`jutils batch rg -nF needle log :: head -5` now saves only the matches needed for the preview. It still reads the file to check for binary data. Counts, folders and searches across multiple files keep their previous behavior.

On a cached 4 MiB text file where every line matched, one fresh client took **2.51 ms**, down from 5.10 ms. Median peak memory fell from **18.22 to 7.36 MiB**. The 4 KiB case showed no consistent gain.

With 30 clients the median fell from 13.31 to 10.17 ms. Direct macOS grep and ripgrep could stop at five matches on this input and finished in 8.88 and 8.90 ms. See [all three client counts and the commands](bench/README.md#first-five-matches) for the 31 shuffled CLI rounds on an Apple M3 Ultra with macOS 27.0.1 and `en_US.UTF-8`.

### Last five matches in one file

Use `LC_ALL=C jutils batch rg -n 'error|warning' log :: tail -5`. To limit each hit to 200 bytes, add `:: cut -c1-200` before or after tail. In `jutils_read` or JCore send `["preview","rg","200","-n","tail","5","error|warning","log"]`. Choose 1 to 128 hits in file order. The reader checks through EOF and keeps a bounded set of matches.

On a warm 64 MiB log where every 64-byte line matched, a fresh process took **8.68 ms**, down from 1,178.01 ms. Peak memory fell from 156.44 to 3.38 MiB. The previous build passed all numbered hits to a pipeline. Ripgrep with GNU tail took 95.27 ms. On a 4 KiB file macOS awk won at 1.72 ms versus 2.34 ms for JUtils.

On a cold 4 MiB file with 512-byte lines, 30 readers clipping each hit finished in **12.42 ms**, down from 15.29 ms. With 30 warm MCP clients and a 128 KiB log, returning five hits took 1.40 ms and 476 bytes per client. Returning all 2,048 hits took 2.60 ms and 144,422 bytes. [Commands and paired results](bench/README.md#last-matching-lines).

### Clip numbered hits while searching

Use `LC_ALL=C jutils batch rg -n 'error|warning' log :: cut -c1-200 :: head -5` to see up to 200 bytes from the first five hits. In `jutils_read` or JCore use `["preview","rg","200","-n","-m","5","error|warning","log"]`. The number and colon count toward the limit. Omit `"-m","5"` to get every hit. A split UTF-8 character can return `out_hex`.

On a warm 4 MiB log with matches on every line, one client took **2.60 ms**, down from 4.17 ms. Peak RSS fell from **17.20 to 3.27 MiB**. macOS awk exited after five hits in 1.76 ms. JUtils still checks through EOF. With 30 readers and the only five hits at the end of a cold file, JUtils took **10.74 ms**, down from 12.59 ms. The fastest external command was mawk at 11.60 ms.

For every numbered match on a 4 MiB multilingual log, keeping 200 characters in a UTF-8 locale took 4.37 ms, down from 11.48 ms. With 30 clients it took 13.73 ms, down from 26.88 ms. [Reproduce the CLI and MCP runs](bench/README.md#clipping-numbered-hits).

### Grep previews in JBash

The embedded reader now checks the shell's output limit after each block of matches. For `grep -n entry log | head -5 | cut -c1-20` on a cached 8 MiB file with every line matching, ten shells running four previews each finished in **17.51 ms**, down from 35.14 ms. At 30 shells, median peak memory per shell fell from **44.42 to 6.62 MiB**. Sparse searches showed no consistent speedup.

[Reproduce the 22 shuffled pairs](https://github.com/JudeMurphy/JBash#previewing-frequent-grep-matches) on the paired shell and reader. The baseline used JUtils `fad4e47` and JBash `9f15e60`. This result covers the shell pipeline on an Apple M3 Ultra running macOS 27.0.1. The standalone CLI and MCP have separate output limits.

### Byte previews in MCP and the CLI

On a 4 MiB log with 32 KiB lines, `["preview","tail","5","200","log"]` returned **1,136 bytes** over MCP. Asking for all five lines returned 163,971 bytes. For 30 persistent clients, the previous full request took 2.855 ms, the new full request 2.770 ms and the shorter preview **1.351 ms**. These are medians over 51 shuffled rounds.

In the CLI, 30 fresh clients each requested four `tail -5 log :: cut -c1-200` previews in one `jutils batch` on a 4 MiB log with four equal lines. With identical output to `d8d9c93`, median time fell from 54.97 to **15.90 ms** starting cold and from 29.64 to **20.69 ms** with a warm file. The cold comparison reduced CPU time per client from 26.50 to 4.36 ms. Direct mawk was faster on single cold reads. [Reproduce the benchmarks and compare the alternatives](bench/README.md#byte-previews-of-long-lines).

### Trimming long log lines

Thirty clients each ran `tail -5 log :: cut -c1-200` four times in one batch on a cached 4 MiB file with four long lines. The median time for the group fell from **265.19 to 34.77 ms** compared with `17c1c11`. Median peak memory per client fell from 14.48 to 13.61 MiB. At 1 and 10 clients, the group took 4.32 and 9.74 ms, down from 7.08 and 82.88 ms. On the 4 KiB control there was no consistent gain.

[Reproduce the comparison](bench/columns.py) with `python3 bench/columns.py /path/to/old/jutils target/release/jutils --jutils --seed 381402` and seed `481402`. The 22 shuffled pairs ran on an Apple M3 Ultra with macOS 27.0.1 in the C locale. Each timed group starts fresh processes and includes the last exit. The benchmark checks every output, stderr and exit status.

## Rust and Blood

On 27 December 2026 we tested [Blood v0.0.25](https://github.com/anomalyco/blood/releases/tag/v0.0.25) on an Apple M3 Ultra running macOS 27.0.1. The Rust baseline and release used rustc 1.100.0. The Blood comparison used rustc 1.101.0 and JUtils at `35c6b6cf`.
The SHA-256 of `blood-0.0.25-macos-arm64.tar.gz` was `d480f13c805a11a829297fd5dcc9cb0cef71fbcbbacae87725dd3edaabdbe566`.

**Whole commands.** Median milliseconds including startup, 30 pairs per case. Differences under 5% count as ties. The three sizes are 1, 17 and 100 MiB, in that order.

|Command|Blood|JUtils before this change|
|---|---:|---:|
|Literal grep|5.14 / 6.86 / 11.70|4.68 / 6.18 / 9.86|
|Diff|4.82 / 8.75 / 29.73|4.69 / 7.49 / 23.02|
|Grep, 500 files each, one private project per run|16.62 / 15.62|16.60 / 15.54|
|`wc -lc`, 17 MiB|5.93|6.30|
|Sort, 1 MiB|5.33|5.16|
|Sed, 1 MiB|4.49|4.33|

Blood won the 17 MiB count. Rust won five cases and five tied. We excluded `wc -l` because spacing differed and larger sed runs because Blood stopped reading early and could miss a late error.

**Kernels.** Median milliseconds for 100 MiB of ASCII except the last row. Each cell gives Blood / Rust. The first pair uses matching loops. The second uses optimized Blood and the fastest Rust implementation we tested.

|Work|Same algorithm|Optimized|
|---|---:|---:|
|Literal search|52.72 / 52.00|12.29 / 2.47|
|Ignore ASCII case|60.38 / 54.06|13.95 / 10.18|
|Index newlines|30.40 / 30.43|12.18 / 12.42|
|Find JSON token starts|175.97 / 63.60|175.97 / 63.60|
|Match `*a?b*`|43.88 / 44.12|43.88 / 18.91|
|Check multibyte UTF-8|44.59 / 45.46|6.08 / 13.31|

Blood checked multibyte text faster, but the gain in real commands stayed below 5%. A checked three-byte call took 8–9 ns. The original linked probe, including thread and error checks, grew by 244 KB. The smaller call-only example here grew by 42 KB. The host could only cancel after a call returned. Given these results, Blood’s pre-alpha status and the static library’s requirement for Apple silicon and macOS 15 or later, JUtils stays in Rust. This decision applies to these workloads and this version.

**What changed in Rust.** Compared with `35c6b6cf`, `sort -u` in `C.UTF-8` took 11.8% less time on 56,000 paths and 9.1% less with 30 processes at once. Peak memory on a separate 600,000-row input fell from 87.6 to 62.2 MiB. On 100 MiB, `wc -lc` took 7.3% less time alone. At 30 processes we found no clear gain. Tiny inputs showed no measurable change. The Intel build compiled but we did not run it.

Run `python3 bench/release50.py` from a full clone on macOS with Python 3.10+, Cargo and the pinned Rust toolchain. It generates inputs and reports median paired changes over two sets of 30 pairs. For the optional comparison, add `--blood blood-0.0.25-macos-arm64.tar.gz source.tar.gz` using the release archive and the [tagged source](https://codeload.github.com/anomalyco/blood/tar.gz/refs/tags/v0.0.25). The script checks both hashes and runs Blood in a temporary folder without installing it. It omits the private project searches.

## Install

Follow the [combined setup guide](docs/agent-setup.md) for agent work. Then verify that the MCP worker returns definitions, callers and code snippets. The check repeats a lookup in a two-file project and requires zero new scans or parses.

```sh
python3 -I "$HOME/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py"
```

### Install the standalone CLI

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
