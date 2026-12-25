# JUtils

**13 macOS utilities in one Rust binary for coding agents.** Count matching lines in a single scan. Batch independent reads to pay the process startup cost once.

[Quick start](#build-and-use) · [Command support](#compatibility) · [Agent setup](#git-and-agents) · [Benchmarks](#measurements) · [Reproduce the results](#how-to-reproduce)

![On Apple M4, batched JUtils completed 3.03× as many sequences per second as BSD tools with Apple Git at one job, 1.82× at eight, 1.61× at sixteen and 1.66× at thirty.](bench/throughput.svg)

On an **M4 MacBook Air** at 30 concurrent jobs, JUtils completed **87.53 workflows per second** against **52.78** for the stock tools and **91.33** for the previous JUtils batch. Each workflow runs two Git commands and seven file operations. [Compare the workflows](#nine-command-sequence) or [see which commands improved](#additional-command-forms).

## Build and use

JUtils is experimental. It runs only when you call it. It installs no hooks, changes no global settings, and keeps no background process or cached Git results.

From the repository root on macOS, use rustup and Xcode or Command Line Tools. The checkout pins Rust 1.100.0.

```sh
cargo build --locked --release
J=./target/release/jutils

# Count matching lines without launching cat, grep and wc separately.
LC_ALL=C "$J" pipe cat src/main.rs :: grep -aF 'fn ' :: wc -l

# Collect the first and last five lines, then the line count, in one process.
LC_ALL=C "$J" batch head -n 5 src/main.rs ::: tail -n 5 src/main.rs \
  ::: wc -l src/main.rs > target/summary.txt
```

Use **`::`** for data flowing through a pipeline and **`:::`** between independent commands. For standalone commands and batches, redirect output or capture it in your agent to use the Rust fast paths. Keep your usual locale for language-sensitive matching.

<details>
<summary><strong>Install locally or build a universal binary</strong></summary>

The native build above is ready to use. To install it under an unused name in your own bin directory, run the following commands. The copy skips existing files.

```sh
mkdir -p "$HOME/.local/bin"
cp -n target/release/jutils "$HOME/.local/bin/jutils"
```

For both architectures, install the two Rust targets and run the release script with Python 3 available.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/release.sh
(cd dist && shasum -a 256 -c SHA256SUMS)
```

| File | Architecture | Validation |
| --- | --- | --- |
| `dist/jutils` | Universal Mach-O | Both slices and signatures checked. Executed on M4. |
| `dist/jutils-aarch64` | Apple Silicon | Executed on M4. |
| `dist/jutils-x86_64` | Intel | Cross-built and signature checked. Intel execution pending. |

Both slices target macOS 11.0 or newer without Rosetta. Testing covered macOS 26.6.2 on an M4 MacBook Air. Older systems, M3 Ultra, other Apple Silicon and Intel Macs remain unverified.

The [release script](scripts/release.sh) remaps build paths and sets a content-derived Mach-O UUID before local signing. Two build directories on the same toolchain produced identical [hashes](bench/m4-SHA256SUMS). Ad-hoc signatures provide no developer identity or notarization.

</details>

## Compatibility

**Standalone commands fall back to the macOS utility** when JUtils cannot handle the requested form. This includes regular expressions, complex programs and most terminal formatting. Delegation adds startup time. For GNU behavior, `jutils --gnu sort ...` runs `gsort` from PATH. The same prefix rule applies to the other utilities. A missing executable returns 127.

The Rust paths below expect a single regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset. Text and directory operations require `LC_ALL=C` or `LC_ALL=POSIX`. Byte copies, line numbering, `head`, `tail` and `wc` counts that omit words also work without that override.

| Command form | What runs in Rust |
| --- | --- |
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. The `-F`, `-Fn`, `-Fc` forms require bounded text. |
| `cut -d : -f 2 FILE` | One non-LF byte delimiter, one field from 1 through 2048. Also `-d: -f2`, `-f 2` and `-f2` (default tab). |
| `head [-n N] FILE`, `tail [-n N] FILE` | Positive decimal counts, default 10. Tail scans backward. Both count blocks for deep ranges. |
| `cat [-n] FILE` | Byte copy or BSD line numbering, including blank lines |
| `sed -n 30,100p FILE` | Inclusive positive ascending line range. Reads to EOF to catch errors. |
| `ls -1 DIR` | Visible names in byte order. `-1A` and `-A1` include dotfiles. No color environment overrides. |
| `find DIR -maxdepth 1 -type f [-print]` | Direct regular children, including dotfiles, without following symlinks |
| `wc -l FILE` | Also `-c`, `-lc`, `-cl` and `wc -l < FILE`. In the C or POSIX locale, `wc FILE` and `wc -w FILE` also count words. |
| `sort [-r] FILE` | Bounded text, at most 1,000,000 LF bytes, bytewise order |
| `uniq [-c] FILE` | Adjacent equal lines in bounded text |
| `tr : , < FILE` | Single literal byte to byte, or the exact ASCII pairs `a-z A-Z` and `A-Z a-z`, with regular stdin. |
| `awk '{print $1}' FILE` | Exact field-print form for fields 1 through 99 with default separators on bounded text |

**Bounded text** means at most 32 MiB with no NUL bytes. These commands can buffer the whole input per process to decide whether to delegate before emitting output. Sort also allocates a line index. Directory listings accept up to 65,536 selected names. Non-UTF-8 arguments and special inputs generally use native tools.

### Batch short reads

In `batch`, each command opens its named input afresh and shares one output buffer. JUtils concatenates the results byte for byte without adding separators. A nonzero status stops the batch, like shell `&&`. For example, a grep with no matches returns 1. Earlier output stays visible. Commands that read stdin advance the same stream.

Batch accepts UTF-8 arguments, the Rust forms above, and the `pipe` grammar below. An empty stage, an unsupported standalone form, or an unavailable input for that form stops the batch with status 2. Use separate invocations for Git, GNU tools, broader BSD flags or operations that require separate approvals.

### Pipeline grammar

```sh
LC_ALL=C jutils pipe grep -aF needle code :: wc -l
LC_ALL=C jutils pipe cat code :: grep -aF needle
LC_ALL=C jutils pipe cat code :: grep -aF needle :: wc -l
```

JUtils reads literal arguments without evaluating a shell. For supported regular files, it scans once. A search with no matches returns 1 on its own. A final count prints a BSD-formatted zero and returns 0.

For the shapes above, other locales, missing inputs and special files use native stages and the final stage’s status. Invalid shapes return 2. Keep ordinary shell pipelines for `pipefail`, per-stage statuses, option-like operands or other stages. Fused paths report midstream I/O failures directly, so their diagnostics or status can differ from a shell pipeline.

### Git and agents

The [JUtils agent skill](.agents/skills/jutils/SKILL.md) teaches agents when to batch reads, fuse searches, or keep commands separate. Both agents use the same instructions in this checkout.

| Agent | Example prompt |
| --- | --- |
| Claude Code | `/jutils Count lines containing "fn " in src/main.rs and show the first five lines.` |
| Codex | `$jutils Count lines containing "fn " in src/main.rs and show the first five lines.` |

To adopt JUtils in another project, make the trusted binary available to the agent. Copy the [skill folder](.agents/skills/jutils) to `.claude/skills/jutils` for Claude Code or `.agents/skills/jutils` for Codex. For both, keep the Codex folder and the relative symlink `.claude/skills/jutils` → `../../.agents/skills/jutils` used here. Copying the link alone leaves it without a target. Remove the project skill entries to opt out.

#### Git routing

| Invocation | Git executable |
| --- | --- |
| `jutils git ...` | Git from PATH with the original arguments |
| `jutils apple-git ...` | Xcode Git for direct `status`, `diff`, `log`, `show`, `grep` and `cat-file` calls |
| `jutils apple-git ...` with global options, mutations, other commands, missing Xcode Git or `DEVELOPER_DIR` set | `/usr/bin/git` |

Use `apple-git` only when `xcrun --find git` returns `/Applications/Xcode.app/Contents/Developer/usr/bin/git` and the agent permits it. It saves Apple’s launcher overhead. Calling the Xcode binary directly was faster in the [Git benchmarks](#git-throughput). Git handles history, filters, attributes, hooks, repository discovery, index updates and errors.

1. **Claude Code and Codex** — Request the exact executable and arguments in the project session. Preserve approval rules for every underlying operation. A blanket allow rule would also permit delegated Git mutations and awk programs.
2. **JBash** — From this checkout, run `jbash -c 'LC_ALL=C ./target/release/jutils wc -l src/main.rs'`.
3. **RTK** — Run `LC_ALL=C rtk run ./target/release/jutils grep -aF name Cargo.toml`. Call JUtils directly when comparing exact bytes.
4. **Rollback** — Remove your own JUtils copy and any opt-in project instructions. System binaries, PATH and global agent settings remain untouched.

<details>
<summary><strong>How the Rust paths handle data</strong></summary>

Streaming uses 128 KiB blocks. [memchr](https://docs.rs/memchr/) selects supported SIMD implementations for byte and substring searches, including runtime AVX2 detection on Intel, baseline NEON on Apple Silicon and portable fallbacks. Search and cut retain a split record across reads, so memory can grow with the longest line.

For deep ranges, `head`, `tail` and `sed` count newlines in whole blocks and locate individual line breaks at the boundaries. When neighboring lines frequently match in a sample, `sort` sorts repeated runs together and emits every original copy.

Single-byte `tr` translates 64 bytes at a time and handles the remainder byte by byte. The M4 build uses four 16-byte NEON selections per group. Each Rust invocation uses one worker. Delegated tools control their own parallelism.

</details>

## Measurements

**Test machine** · Apple M4 MacBook Air (Mac16,13) · 10 cores · 24 GiB · macOS 26.6.2 (25G83) · Xcode 26.4 · SDK 26.4

The universal binary ran natively on ARM64 on December 24, 2026. The tests used generated fixtures. The previous build at `f0bd2ba` ran alongside this one. Its binary matches the [published checksums from 0eeb889](https://github.com/JudeMurphy/JUtils/blob/0eeb8896247f15f8a1c60dcf6484a18c8b0ed515/bench/m4-SHA256SUMS). These results describe specific workloads on one machine.

**The suite fell short of 2× across the board.** None of the 13 original utility cases or six Git reads doubled in throughput over the previous build at any tested job count. The biggest one-job gain in that set was `sort` at **1.23×**. For the nine-command batch at 30 jobs, throughput fell 4.2% while p95 latency fell from 470 to 460 ms.

Of 17 additional cases, **13 reached 2×** at one job and **12 reached 2×** at each higher job count. On 28 MiB, extracting the first field with `awk` reached **51.64×** and counting fixed-string matches with `grep -Fc` reached **16.98×**. Both now buffer the input and peaked near 30 MiB RSS each. Deep `head`, `tail` and `sed` reads gained **1.45–1.68×** on that source file and **4.76–7.62×** on the newline-only stress file.

[Per-command changes](#changes-since-f0bd2ba) · [Additional command forms](#additional-command-forms) · [Full matrix](bench/m4.csv) · [Additional forms, one job](bench/m4-extra.csv) · [Parallel runs](bench/m4-parallel.csv) · [Large files](bench/m4-large.csv) · [Startup](bench/m4-startup.csv)

<!-- results -->

### Nine-command sequence

Rates are complete sequences per second. All JUtils variants use `apple-git`. The last three columns show p95 latency, mean CPU time and peak child RSS for the batched sequence.

| Jobs | BSD + Apple Git | BSD + Xcode Git | Previous batch | Separate | Batch | vs Apple | vs previous | p95 | CPU | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 11.63 | 13.74 | 35.48 | 27.36 | 35.28 | 3.03× | 0.99× | 30.2 ms | 24.3 ms | 13.6 MiB |
| 8 | 41.40 | 46.00 | 74.84 | 68.16 | 75.34 | 1.82× | 1.01× | 112.5 ms | 95.0 ms | 13.5 MiB |
| 16 | 52.34 | 51.56 | 84.93 | 77.50 | 84.28 | 1.61× | 0.99× | 296.5 ms | 104.8 ms | 13.5 MiB |
| 30 | 52.78 | 60.12 | 91.33 | 82.52 | 87.53 | 1.66× | 0.96× | 460.3 ms | 105.8 ms | 13.5 MiB |

### Changes since f0bd2ba

Each ratio divides current throughput by previous JUtils throughput for **identical arguments and invocation modes**. A ratio below 1.00× is a regression in this run. Small differences can reflect noise. The Git rows use the Xcode and PATH wrappers respectively.

| Workload | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: |
| startup | 1.05× | 0.95× | 1.01× | 1.00× |
| grep | 1.00× | 1.04× | 0.99× | 0.90× |
| cut | 0.99× | 0.97× | 1.01× | 0.94× |
| head | 1.01× | 0.97× | 0.97× | 0.99× |
| tail | 1.03× | 1.00× | 1.06× | 1.05× |
| cat | 1.03× | 1.02× | 0.98× | 0.87× |
| sed | 1.08× | 1.02× | 1.01× | 0.98× |
| ls | 0.99× | 1.02× | 1.02× | 1.04× |
| find | 1.02× | 1.03× | 1.01× | 0.99× |
| wc | 1.11× | 0.97× | 1.01× | 1.06× |
| sort | 1.23× | 1.14× | 1.21× | 1.24× |
| uniq | 1.06× | 1.06× | 0.98× | 0.98× |
| tr | 1.01× | 0.97× | 1.04× | 1.02× |
| awk | 1.03× | 1.03× | 1.04× | 1.01× |
| pipeline | 1.04× | 1.04× | 0.99× | 0.98× |
| git-status | 0.97× | 0.98× | 1.00× | 1.00× |
| git-status (PATH) | 1.07× | 0.98× | 1.05× | 1.00× |
| git-diff | 1.00× | 1.05× | 0.98× | 1.00× |
| git-diff (PATH) | 1.00× | 1.01× | 0.99× | 0.98× |
| git-log | 1.01× | 0.98× | 1.07× | 1.01× |
| git-log (PATH) | 1.00× | 0.96× | 1.09× | 1.00× |
| git-show | 1.01× | 0.98× | 1.07× | 0.99× |
| git-show (PATH) | 1.01× | 1.01× | 1.02× | 1.00× |
| git-grep | 1.00× | 0.97× | 1.02× | 0.97× |
| git-grep (PATH) | 1.00× | 1.04× | 1.04× | 1.03× |
| git-cat-file | 1.00× | 0.96× | 1.01× | 1.01× |
| git-cat-file (PATH) | 1.01× | 1.01× | 1.09× | 0.97× |
| files | 1.01× | 1.00× | 1.01× | 1.01× |
| files (batch) | 0.99× | 0.99× | 0.94× | 1.01× |
| sequence | 1.05× | 1.02× | 1.02× | 0.96× |
| sequence (batch) | 0.99× | 1.01× | 0.99× | 0.96× |
| large-grep | 1.00× | — | — | — |
| large-cut | 1.00× | — | — | — |
| large-tr | 0.98× | — | — | — |
| large-sed | 1.00× | — | — | — |

The largest drops for individual utilities in the original 30-job run were `cat` and `grep`. A [longer run](bench/m4-repeat.csv) timed 2,100 invocations per build for each. It measured 0.99× for `cat` and 0.96× for `grep` relative to the previous build.

### Additional command forms

The three rates and peak RSS use one job. The ratios compare current throughput with previous JUtils at each job count. Most of these forms previously delegated to BSD. The last three rows stress line counting with a newline-only file.

| Command | BSD/s | Previous/s | JUtils/s | 1 job | 8 jobs | 16 jobs | 30 jobs | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -Fc needle large` | 7.4 | 7.5 | 127.1 | 16.98× | 8.33× | 9.53× | 11.18× | 29.7 MiB |
| `cut -d: -f2 code` | 43.4 | 40.2 | 552.9 | 13.74× | 12.41× | 14.66× | 13.86× | 1.8 MiB |
| `head -n 450000 large` | 52.1 | 169.0 | 284.5 | 1.68× | 1.46× | 1.36× | 1.37× | 1.7 MiB |
| `tail -n 450000 large` | 22.4 | 141.2 | 221.7 | 1.57× | 1.23× | 1.32× | 1.34× | 1.8 MiB |
| `cat -n code` | 21.3 | 20.0 | 449.6 | 22.51× | 21.72× | 19.74× | 21.40× | 1.8 MiB |
| `sed -n 450000,450001p large` | 17.1 | 96.8 | 140.0 | 1.45× | 1.26× | 1.53× | 1.38× | 1.7 MiB |
| `ls -1A wide` | 109.9 | 90.0 | 216.7 | 2.41× | 1.59× | 1.31× | 1.37× | 2.1 MiB |
| `find wide -maxdepth 1 -type f` | 157.8 | 78.5 | 244.7 | 3.12× | 1.84× | 1.53× | 1.44× | 2.1 MiB |
| `wc -w code` | 176.6 | 108.7 | 416.4 | 3.83× | 2.68× | 2.72× | 2.56× | 1.7 MiB |
| `wc code` | 237.1 | 187.0 | 369.5 | 1.98× | 2.65× | 2.55× | 2.47× | 1.7 MiB |
| `sort large` | 4.9 | 4.7 | 20.7 | 4.42× | 5.27× | 4.95× | 4.94× | 35.7 MiB |
| `uniq large` | 20.5 | 19.6 | 102.1 | 5.21× | 4.46× | 4.40× | 4.37× | 29.7 MiB |
| `tr a-z A-Z < code` | 19.5 | 19.3 | 610.1 | 31.65× | 3.72× | 35.43× | 31.92× | 1.7 MiB |
| `awk '{print $1}' large` | 2.1 | 2.0 | 105.5 | 51.64× | 37.95× | 37.33× | 38.71× | 29.7 MiB |
| `head -n 9000000 lines` | 3.8 | 61.1 | 465.6 | 7.62× | 8.69× | 8.31× | 7.86× | 1.7 MiB |
| `tail -n 9000000 lines` | 66.3 | 90.7 | 431.8 | 4.76× | 5.73× | 5.75× | 5.81× | 1.8 MiB |
| `sed -n 9000000,9000100p lines` | 1.6 | 61.8 | 466.8 | 7.55× | 7.84× | 7.94× | 8.39× | 1.7 MiB |

The eight-job uppercase `tr` result was unusually low. A [repeat with 560 invocations per variant](bench/m4-upper-repeat.csv) measured 34.94× the previous throughput. The table retains the first run.

### Utility throughput

The first five result columns are invocations per second at one job. Ratios compare JUtils to BSD at each concurrency. The search column uses ripgrep for grep and fd for find. A dash means no comparable measurement.

| Tool | BSD | JUtils | GNU | uutils | Search | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 112.3 | 701.4 | 683.7 | — | 340.2 | 6.25× | 6.76× | 6.71× | 5.64× |
| cut | 42.8 | 573.3 | 392.6 | 228.5 | — | 13.40× | 12.63× | 13.40× | 11.65× |
| head | 1,030.4 | 715.7 | 776.2 | 261.5 | — | 0.69× | 0.72× | 0.83× | 0.76× |
| tail | 1,016.8 | 708.9 | 773.8 | 262.3 | — | 0.70× | 0.70× | 0.77× | 0.79× |
| cat | 916.3 | 667.7 | 713.7 | 248.4 | — | 0.73× | 0.77× | 0.73× | 0.70× |
| sed | 260.7 | 604.7 | 281.3 | — | — | 2.32× | 2.34× | 2.54× | 2.41× |
| ls | 692.3 | 596.3 | 599.5 | 223.8 | — | 0.86× | 1.00× | 1.03× | 1.02× |
| find | 684.2 | 594.2 | 574.7 | — | 223.0 | 0.87× | 1.08× | 1.05× | 1.01× |
| wc | 109.5 | 465.3 | — | — | — | 4.25× | 3.78× | 3.90× | 3.76× |
| sort | 117.3 | 325.7 | 135.3 | 151.6 | — | 2.78× | 2.87× | 3.09× | 2.99× |
| uniq | 243.5 | 529.2 | 235.1 | 209.2 | — | 2.17× | 2.22× | 2.15× | 2.12× |
| tr | 19.8 | 619.3 | 391.5 | 223.4 | — | 31.20× | 29.27× | 31.32× | 30.85× |
| awk | 30.8 | 532.8 | 104.6 | — | — | 17.31× | 14.10× | 15.90× | 15.43× |
| pipeline | 90.7 | 627.3 | — | — | — | 6.92× | 6.52× | 7.51× | 7.74× |

### Git throughput

All five rates are invocations per second at one job. Apple is the system launcher. Xcode and Homebrew are direct invocations. The two JUtils modes run the corresponding native Git.

| Read | Apple | Xcode | apple-git | Homebrew | git | vs Apple | vs Xcode | vs Homebrew |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| status | 59.3 | 90.1 | 81.3 | 94.8 | 88.0 | 1.37× | 0.90× | 0.93× |
| diff | 57.5 | 91.0 | 78.5 | 96.0 | 83.7 | 1.36× | 0.86× | 0.87× |
| log | 101.0 | 240.2 | 176.1 | 210.0 | 153.5 | 1.74× | 0.73× | 0.73× |
| show | 87.3 | 194.1 | 147.4 | 171.6 | 132.6 | 1.69× | 0.76× | 0.77× |
| grep | 83.3 | 174.6 | 137.9 | 173.9 | 134.7 | 1.66× | 0.79× | 0.77× |
| cat-file | 92.8 | 203.7 | 158.2 | 184.1 | 137.4 | 1.70× | 0.78× | 0.75× |

### Large file

The same operations on 28 MiB with one job, in invocations per second.

| Tool | BSD | JUtils | GNU | uutils | ripgrep | vs BSD |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 7.7 | 262.7 | 643.9 | — | 174.7 | 34.31× |
| cut | 2.8 | 127.0 | 45.1 | 70.5 | — | 45.27× |
| tr | 1.3 | 276.5 | 50.2 | 144.7 | — | 218.43× |
| sed | 24.3 | 349.5 | 30.4 | — | — | 14.38× |

### Startup

Median wall time in milliseconds for an empty-file copy. Fresh uses a newly written executable for each wave. Repeat immediately reuses that path. The installed columns use the main matrix.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm |
| --- | ---: | ---: | ---: | ---: |
| 1 | 152.640 | 4.889 | 0.913 | 1.246 |
| 8 | 154.961 | 6.210 | 1.464 | 2.016 |
| 16 | 157.593 | 7.081 | 2.735 | 4.018 |
| 30 | 158.770 | 7.156 | 4.498 | 6.810 |

<!-- end results -->

## How to reproduce

Use Python 3.10 or newer and build the universal binary with the [release instructions](#build-and-use).

```sh
cargo build --locked --release --example measure
export JUTILS="$PWD/dist/jutils"
baseline=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive 0eeb889 | tar -xf - -C "$baseline"
(cd "$baseline" && ./scripts/release.sh && cd dist && shasum -a 256 -c ../bench/m4-SHA256SUMS)
python3 bench/run.py --baseline "$baseline/dist/jutils" --out target/bench.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --large --jobs 1 --out target/large.csv
python3 bench/startup.py > target/startup.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --extra --jobs 1 --out target/extra.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --extra --jobs 8 16 30 --out target/parallel.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --only grep cat --jobs 30 --batches 7 --rounds 10 --out target/repeat.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --extra --only tr-upper --jobs 8 --batches 7 --rounds 10 --out target/upper-repeat.csv
```

Omit `--baseline` to measure only current tools. Run the two extra suites separately to reproduce the recorded shuffle order. The [driver](bench/run.py) discovers optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or locally extracted bottles under `target/competitors/FORMULA/VERSION/bin`. Match versions for comparable runs. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

1. A seeded fixture duplicates 16,384 source-like records in pairs, matches every 127th pair, and appends one changed line after a Git commit. The main tree has 512 files. The additional forms use `wide` with 8,192 files, `code` with 1.75 MiB of source, `large` with 16 copies of the original source (28 MiB), and `lines` with ten million newline bytes for wide count columns and dense line scans. GNU and uutils counts are excluded because their padding differs.
2. The sequence runs Git status and diff, grep, head, sed, cut, tail, find, then a cat/grep/wc pipeline. The batch variant keeps both Git calls separate and groups the remaining seven file commands. The separate variant launches each JUtils command individually. Each sequence must match the concatenated BSD output and all commands must exit successfully. The direct control uses Xcode Git plus BSD tools. The standalone Git comparisons also time Homebrew Git. Git system and global configuration are isolated, with optional locks disabled for all variants. No live working tree is modified.
3. A first observation precedes output validation. Warm samples follow byte and exit checks. Find compares the same pathname multiset because fd traversal order differs. All runs use the C locale and identical input for each case. The [timing harness](examples/measure.rs) starts jobs at a barrier, runs fresh commands without a shell and sends final stdout to `/dev/null`. A null sink can enable shortcuts in some tools, so these timings do not predict terminal or downstream pipe costs. Three shuffled batches each run at least two rounds per job and ten operations in total.
4. Throughput divides total completions by combined elapsed batch time. Speedup divides JUtils throughput by the reference rate. p95 uses nearest rank. Darwin `wait4` supplies user plus system CPU and the maximum RSS of any one child, excluding harness and aggregate concurrent memory. The first observation is repeated across job rows for context. Small differences may be noise.
5. The [startup experiment](bench/startup.py) runs 20 pairs per concurrency using fresh executable copies written with `F_NOCACHE`, then the same paths warm. This is a cold-executable proxy for JUtils and may include macOS security checks. macOS terminated a fresh copy of the system cat executable, so only installed BSD timings are shown. System, dyld and storage caches remain uncontrolled. No reboot or system-wide cache purge was performed.

After repeating the full M4 protocol, update the seven linked CSVs and run `python3 bench/report.py` to regenerate the chart and tables. Review the highlights against the new results. The [older translation repeat](bench/m4-tr-repeat.csv) compares 0eeb889 with 59859f6 and is excluded from this report. Keep other machines' measurements separate.

## Verification

Run from the checkout after building `dist/jutils` with the release script.

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
JUTILS=dist/jutils FUZZ=125 SEED=4903 python3 tests/differential.py
```

Rust tests exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [differential suite](tests/differential.py) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, the 32 MiB limit, word boundaries across reads and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.
