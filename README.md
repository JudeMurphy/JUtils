<h1 align="center">
  <img src="docs/images/jutils.webp" width="100%" alt="JUtils — 13 CLI tools for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#build-and-use">Get started</a> ·
  <a href="#compatibility">Commands</a> ·
  <a href="#measurements">Benchmarks</a> ·
  <a href="#verification">Verify</a>
</p>

**JUtils bundles 13 command-line tools in one Rust binary for Intel and Apple Silicon Macs.** Count matching lines in a single scan or [set up your coding agent](#git-and-agents) to batch independent file reads in one process.

On an M4 MacBook Air, `awk 'END {print NR}'` counted records in a 1.75 MiB generated source file at **22.67×** the previous JUtils rate and **3.96×** the rate of GNU awk, the fastest measured rival. On a stress file of ten million empty lines the gain over the previous build was **239.26×**. [See the measurements](#measurements) or [compare all 13 tools on an earlier build](#utility-throughput).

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

**Standalone commands fall back to the macOS utility** when JUtils cannot handle the requested form. This includes most nonliteral regular expressions, complex programs and most terminal formatting. Delegation adds startup time. For GNU behavior, `jutils --gnu sort ...` runs `gsort` from PATH. The same prefix rule applies to the other utilities. A missing executable returns 127.

The Rust paths below expect a single regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset. Text and directory operations require `LC_ALL=C` or `LC_ALL=POSIX`. Byte copies, line numbering, `head`, `tail` and `wc` counts that omit words also work without that override.

| Command form | What runs in Rust |
| --- | --- |
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. The `-F`, `-Fn`, `-nF`, `-Fc` and `-cF` forms require bounded text. |
| `grep -c '^' FILE` | Count records on bounded text. Also `-c '$'` and `-c ''`. An empty input prints zero with status 1. |
| `grep TEXT FILE` | Also `-n` and `-c`. Invert the match with `-v`, `-vn`, `-nv`, `-vc`, `-cv`, `-vF` or `-Fv`. On bounded text, a nonempty literal can contain ASCII letters, digits, spaces, underscores and hyphens, with no leading hyphen. For literals of at most 64 bytes, use `-i`, `-in`, `-ni`, `-ic` or `-ci` for ASCII case-insensitive matching. |
| `cut -d : -f 2 FILE` | One non-LF byte delimiter, one field from 1 through 2048. Also `-d: -f2`, `-f 2` and `-f2` (default tab). |
| `cut -b 8-19 FILE` | One byte, bounded range or suffix (`8`, `8-19`, `8-`). Positions 1 through 2048. Also attached flags and `-c` in the C or POSIX locale. |
| `head FILE`, `tail FILE` | Default 10 lines. Use `-n N` for lines or `-c N` for bytes with positive decimal counts. Tail delegates leading zeros because BSD interprets them as octal. |
| `cat [-n] FILE` | Byte copy or BSD line numbering, including blank lines |
| `sed -n '$=' FILE` | Total record count on bounded text. No output on empty input. |
| `sed -n 30,100p FILE` | One positive line number (`30p`) or an inclusive ascending range. Reads to EOF to catch errors. |
| `sed 's/old/new/g' FILE` | Global literal substitution on bounded text. ASCII letters, digits, spaces, underscores and hyphens. Search length 1–128 bytes, replacement may be empty. |
| `ls -1 DIR` | Visible names in byte order. `-1A` and `-A1` include dotfiles. No color environment overrides. |
| `find DIR -maxdepth 1 -type f [-print]` | Direct regular children, including dotfiles, without following symlinks |
| `wc -l FILE` | Also `-c`, `-lc`, `-cl` and `wc -l < FILE`. In the C or POSIX locale, `wc FILE` and `wc -w FILE` also count words. |
| `sort FILE`, `sort -r FILE`, `sort -u FILE` | Bounded text, at most 1,000,000 LF bytes, bytewise order |
| `uniq [-c] FILE` | Adjacent equal lines in bounded text |
| `tr : , < FILE` | Single literal byte to byte, or the exact ASCII pairs `a-z A-Z` and `A-Z a-z`, with regular stdin. |
| `tr -d '\r' < FILE` | Delete one literal byte or `\r`, `\n`, `\t` or `\000` from regular stdin. Ranges and character classes use native tr. |
| `awk 'END {print NR}' FILE` | Count records on bounded text. Also `END{print NR}` and `END { print NR }`. Empty input prints zero. |
| `awk '{print $1}' FILE` | Exact field-print form for fields 1 through 99 on bounded text. Default whitespace or a single explicit `-F` separator from colon, comma, semicolon, vertical bar, slash or equals. Both `-F:` and `-F :` work. |

**Bounded text** means at most 32 MiB with no NUL bytes. These commands can buffer the whole input per process to decide whether to delegate before emitting output. The record counters in grep, sed and awk check for NULs as they scan and wait for EOF before printing. Sort also allocates a line index. Directory listings accept up to 65,536 selected names. Non-UTF-8 arguments and special inputs generally use native tools.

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

Streaming normally uses 128 KiB blocks. Line excerpts through line 128 and the last 128 lines or fewer use 8 KiB windows. [memchr](https://docs.rs/memchr/) selects supported SIMD implementations for byte and substring searches, including runtime AVX2 detection on Intel, baseline NEON on Apple Silicon and portable fallbacks. Search and cut retain a split record across reads, so memory can grow with the longest line.

Literal substitution scans for non-overlapping matches across the file and copies the gaps directly to the output buffer. Delimited `awk` and `cut` share a byte scanner but handle missing fields differently. Unique sorting skips adjacent repeats before sorting and removes the remaining duplicates afterwards.

For deep ranges, `head`, `tail` and `sed` count newlines in whole blocks and locate individual line breaks at the boundaries. When neighboring lines frequently match in a sample, `sort` sorts repeated runs together and emits every original copy.

Word counting tracks the whitespace boundary between blocks and counts newlines in the same pass. It uses NEON on ARM64, SSE2 on x86_64 and a scalar loop for remaining bytes.

Inverted grep copies consecutive nonmatching lines together. The numbered form visits each output line. Numbered output in `grep`, `cat` and `uniq` shares one decimal formatter. It preserves BSD spacing as counts grow past the minimum field width. For case-insensitive literals of 2–64 bytes, NEON or SSE2 checks the first and last bytes of 16 possible starts together. JUtils verifies the whole candidate with ASCII case folding. A scalar path handles the remaining starts.

Single-byte `tr` translates 64 bytes at a time and handles the remainder byte by byte. The M4 build uses four 16-byte NEON selections per group. Each Rust invocation uses one worker. Delegated tools control their own parallelism.

</details>

## Measurements

![Record counts on Apple M4. JUtils and the fastest measured competitor using awk on source at 1, 8, 16 and 30 jobs.](bench/counts.svg)

**Test machine** · Apple M4 MacBook Air (Mac16,13) · 10 cores · 24 GiB · macOS 26.6.2 (25G83) · Xcode 26.4 · SDK 26.4

Both universal builds ran natively on this Mac on December 25, 2026. The [previous build](https://github.com/JudeMurphy/JUtils/commit/d76c37b) matched its published SHA-256 and delegated these three record counts to macOS. The speedups include the avoided launch. The 3× and 100× targets apply to specific workloads and many commands fall short.

### Startup and short reads

Each of the two excerpt batches opens 64 distinct 256 KiB files, reads ten lines per file and checks the concatenated result against BSD before timing. The separate head and tail cases read 100 lines. The seven-command batch includes search, excerpts, a field, a directory scan and a pipeline. Throughput is completed invocations or full batches per second. Ratios compare with d76c37b at the same job count.

| Workload | Previous at 1 | Current at 1 | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Empty cat | 743.6 | 763.7 | 1.03× | 1.07× | 0.82× | 0.85× |
| Single head | 733.6 | 741.7 | 1.01× | 0.97× | 1.04× | 1.00× |
| Single tail | 744.7 | 729.7 | 0.98× | 0.98× | 1.08× | 0.98× |
| Batch of 64 heads | 401.3 | 487.9 | 1.22× | 1.05× | 1.05× | 1.07× |
| Batch of 64 tails | 392.4 | 465.5 | 1.19× | 1.10× | 1.07× | 1.06× |
| Seven-command batch | 462.0 | 467.0 | 1.01× | 1.01× | 1.00× | 1.00× |

The 64-file batches improved at every job count. A single `tail` was 2% slower at one job. Empty `cat` fell to 0.82× at 16 jobs and 0.85× at 30. BSD still wins all three standalone tests at one job. At 30 jobs the seven-command batch processed **2,470 sequences per second**, essentially level with the previous 2,465. Launching each JUtils tool separately delivered 562 sequences per second. Running the same seven operations with BSD tools delivered 119.

For an already installed executable, median empty-file read time at one job fell from 1.35 to 1.30 ms, including startup. In a [separate startup test](bench/m4-counts-startup.csv), median launch and empty-file read time was **123.83 ms** on a newly written executable and **4.71 ms** on its immediate repeat. At 30 jobs the medians were 133.53 and 6.85 ms. This approximates a cold executable. System caches stayed in place.

### Record counting and case-insensitive search

On ten million empty lines, `sed -n '$='` processed **484.63×** as many files per second as the previous build and **119.21×** as many as GNU sed. On the generated source file, the gains were 4.06× and 2.55× respectively.

The three counters scan blocks for LF and NUL. They count a final unterminated record once and wait for EOF before writing. `wc -l` still counts only LF. The 28 MiB case-insensitive count improved **1.51×** over the previous Rust search. A dash marks an unmeasured case. Ratios below 1× indicate a slowdown.

Rates are files per second at one job. **vs best** uses the fastest measured rival at one job. The final four columns compare with d76c37b. The `code` fixture contains 1.75 MiB of generated source-like records. The `lines` fixture contains ten million newline bytes and stresses per-record overhead.

The runner drains a pipe for every record count, folded search and 64-file batch so the tools must produce their full output. Other cases retain their original `/dev/null` sink. [Short reads](bench/m4-basic.csv) · [Source and batch data](bench/m4-counts.csv) · [Stress tests](bench/m4-dense.csv) · [Reproduce](#how-to-reproduce)

<!-- results -->

| Command | BSD | GNU | rg | Previous | JUtils | vs best | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 34.0 | 189.1 | — | 33.0 | 749.2 | 3.96× | 22.67× | 17.92× | 15.90× | 18.27× |
| `sed -n '$=' code` | 209.6 | 261.9 | — | 164.9 | 668.8 | 2.55× | 4.06× | 3.91× | 4.08× | 4.01× |
| `grep -c '^' code` | 361.6 | 454.2 | 282.7 | 248.9 | 668.7 | 1.47× | 2.69× | 2.74× | 2.60× | 2.60× |
| `awk 'END {print NR}' lines` | 2.0 | 6.7 | — | 2.1 | 491.4 | 73.37× | 239.26× | — | — | — |
| `sed -n '$=' lines` | 1.0 | 4.0 | — | 1.0 | 481.7 | 119.21× | 484.63× | — | — | — |
| `grep -c '^' lines` | 2.8 | 6.2 | 6.9 | 2.8 | 508.3 | 73.83× | 179.21× | — | — | — |
| `grep -i NeEDLe code` | 33.7 | 486.8 | 314.9 | 578.7 | 628.1 | 1.29× | 1.09× | 1.04× | 1.02× | 1.08× |
| `grep -ic NeEDLe large` | 2.3 | 102.9 | 133.9 | 146.1 | 219.9 | 1.64× | 1.51× | — | — | — |

## Earlier measurements at d76c37b

These [byte ranges and filters](https://github.com/JudeMurphy/JUtils/blob/d76c37b/README.md#measurements) compare d76c37b with 99627ec. Timed output went to `/dev/null`. The ratios in the last four columns use 99627ec as the baseline.

![Extracting bytes 8 to 19 at 1, 8, 16 and 30 jobs.](bench/slices.svg)

[Source file data](bench/m4-slices.csv) · [Large file data](bench/m4-fields-large.csv)

| Command | BSD | GNU | uutils | rg | Previous | JUtils | vs best | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -v needle code` | 98.4 | 647.9 | — | 253.9 | 83.7 | 578.3 | 0.89× | 6.91× | 6.62× | 6.77× | 6.85× |
| `grep -vc needle code` | 104.4 | 665.0 | — | 318.8 | 95.2 | 651.3 | 0.98× | 6.84× | 6.76× | 6.89× | 7.13× |
| `grep -vn needle code` | 82.5 | 682.3 | — | 243.8 | 75.4 | 529.2 | 0.78× | 7.02× | 6.76× | 6.84× | 7.25× |
| `cut -b 8-19 code` | 33.8 | 455.9 | 254.3 | — | 31.7 | 558.7 | 1.23× | 17.61× | 15.99× | 17.23× | 17.87× |
| `cut -c 8- code` | 23.9 | 469.7 | 255.6 | — | 22.4 | 601.9 | 1.28× | 26.83× | 23.51× | 27.16× | 24.76× |
| `cut -d: -f2 code` | 43.4 | 397.4 | 245.9 | — | 582.7 | 587.6 | 1.48× | 1.01× | 1.08× | 1.01× | 1.03× |
| `head -c 4096 code` | 1,084.4 | 809.2 | 287.3 | — | 450.2 | 737.6 | 0.68× | 1.64× | 1.62× | 1.67× | 1.73× |
| `tail -c 4096 code` | 988.1 | 828.7 | 284.2 | — | 432.6 | 757.0 | 0.77× | 1.75× | 1.61× | 1.68× | 1.66× |
| `sed -n 16000p code` | 288.6 | 311.9 | — | — | 208.9 | 699.0 | 2.24× | 3.35× | 3.35× | 3.38× | 3.10× |
| `awk -F: '{print $2}' code` | 35.4 | 94.3 | — | — | 516.0 | 544.7 | 5.78× | 1.06× | 1.00× | 0.96× | 0.91× |
| `cut -d: -f2 large` | 2.8 | 45.9 | 70.4 | — | 128.1 | 128.5 | 1.82× | 1.00× | 0.98× | 1.05× | 1.03× |
| `awk -F: '{print $2}' large` | 2.3 | 10.9 | — | — | 97.9 | 97.0 | 8.86× | 0.99× | 1.03× | 0.97× | 1.07× |

## Earlier measurements at 99627ec

The next table compares [99627ec](https://github.com/JudeMurphy/JUtils/commit/99627ec) with 9a52469. The final four columns are relative to 9a52469. Both tr tests use regular files on stdin, including a 1.78 MiB CRLF copy. GNU and uutils uniq use different count padding and were excluded.

[Filter results](bench/m4-filters.csv) · [Carriage return chart](bench/filters.svg)

| Command | BSD | GNU | uutils | rg | Previous | JUtils | vs best | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -i NeEDLe code` | 34.3 | 627.5 | — | 293.8 | 31.5 | 506.9 | 0.81× | 16.09× | 14.80× | 16.53× | 14.85× |
| `grep -ic NeEDLe code` | 33.8 | 589.2 | — | 312.1 | 34.2 | 583.8 | 0.99× | 17.05× | 17.76× | 16.39× | 15.98× |
| `grep -in NeEDLe code` | 33.6 | 624.9 | — | 297.2 | 33.0 | 533.2 | 0.85× | 16.14× | 15.20× | 14.84× | 15.42× |
| `grep -n module code` | 131.7 | 648.2 | — | 211.9 | 430.4 | 475.0 | 0.73× | 1.10× | 1.07× | 1.11× | 1.07× |
| `cat -n code` | 18.2 | 317.4 | 220.8 | — | 439.5 | 518.3 | 1.63× | 1.18× | 1.19× | 1.21× | 1.17× |
| `uniq -c code` | 209.5 | — | — | — | 479.2 | 544.2 | 2.60× | 1.14× | 1.10× | 1.18× | 1.15× |
| `tr -d :` | 18.0 | 384.3 | 226.6 | — | 17.8 | 585.4 | 1.52× | 32.89× | 28.54× | 31.30× | 27.28× |
| `tr -d '\r'` | 17.9 | 388.6 | 220.9 | — | 17.4 | 578.4 | 1.49× | 33.31× | 28.32× | 32.67× | 28.94× |

## Earlier measurements at 9a52469

The next table compares [9a52469](https://github.com/JudeMurphy/JUtils/commit/9a52469) with 06f9721. The last four columns report throughput relative to 06f9721. The 112 MiB log ran at one job only. Only BSD wc matched the output padding.

[Search](bench/m4-scans.csv) · [Parallel search](bench/m4-scans-parallel.csv) · [Word counts](bench/m4-words.csv) · [Parallel word counts](bench/m4-words-parallel.csv) · [Chart](bench/search.svg)

| Command | BSD | GNU | rg | Previous | JUtils | vs best | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep needle code` | 107.5 | 634.5 | 338.7 | 94.2 | 625.9 | 0.99× | 6.65× | 6.26× | 6.88× | 6.59× |
| `grep -n needle code` | 105.1 | 637.9 | 296.8 | 92.0 | 610.9 | 0.96× | 6.64× | 6.59× | 6.57× | 6.91× |
| `grep -c needle code` | 111.5 | 654.8 | 319.6 | 94.4 | 636.6 | 0.97× | 6.74× | 7.39× | 7.42× | 7.32× |
| `grep -Fc needle large` | 7.6 | 661.4 | 171.1 | 150.5 | 254.9 | 0.39× | 1.69× | 2.52× | 2.43× | 2.55× |
| `grep -Fn needle large` | 7.3 | 663.5 | 149.0 | 138.6 | 151.3 | 0.23× | 1.09× | 1.05× | 1.05× | 1.04× |
| `grep -aF needle large` | 8.0 | 674.3 | 193.9 | 276.5 | 275.9 | 0.41× | 1.00× | 1.00× | 1.00× | 0.98× |
| `wc -w code` | 210.2 | — | — | 430.9 | 470.1 | 2.24× | 1.09× | 1.16× | 1.17× | 1.20× |
| `wc -w large` | 17.5 | — | — | 93.6 | 168.0 | 9.62× | 1.79× | 2.25× | 2.23× | 2.03× |
| `wc -w logs` | 6.0 | — | — | 29.8 | 82.0 | 13.67× | 2.75× | — | — | — |
| `wc code` | 303.5 | — | — | 542.1 | 678.8 | 2.24× | 1.25× | 1.19× | 1.23× | 1.19× |
| `wc large` | 25.6 | — | — | 99.9 | 222.2 | 8.69× | 2.22× | 2.35× | 2.31× | 2.23× |
| `wc logs` | 6.4 | — | — | 28.3 | 83.9 | 13.02× | 2.96× | — | — | — |

## Earlier measurements at 06f9721

The chart and tables below compare [06f9721](https://github.com/JudeMurphy/JUtils/commit/06f9721) with 39e70c5 and the tools available on the same M4. They predate the search and word counting changes above.

![JUtils batch throughput versus BSD tools and Apple Git at 1, 8, 16 and 30 jobs.](bench/throughput.svg)

[Full matrix](bench/m4.csv) · [Additional forms](bench/m4-extra.csv) · [Parallel runs](bench/m4-parallel.csv) · [Large files](bench/m4-large.csv) · [Records](bench/m4-records.csv) · [Startup](bench/m4-startup.csv)

### Nine-command sequence

Rates are complete sequences per second. All JUtils variants use `apple-git`. The last three columns show p95 latency, mean CPU time and peak child RSS for the batched sequence.

| Jobs | BSD + Apple Git | BSD + Xcode Git | Previous batch | Separate | Batch | vs Apple | vs previous | p95 | CPU | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 11.61 | 12.88 | 34.99 | 27.60 | 37.39 | 3.22× | 1.07× | 27.6 ms | 23.5 ms | 13.5 MiB |
| 8 | 31.55 | 32.55 | 54.29 | 46.33 | 61.42 | 1.95× | 1.13× | 265.3 ms | 92.0 ms | 13.5 MiB |
| 16 | 46.69 | 47.19 | 80.35 | 72.66 | 80.94 | 1.73× | 1.01× | 277.4 ms | 109.8 ms | 13.5 MiB |
| 30 | 50.18 | 58.46 | 84.76 | 83.96 | 83.08 | 1.66× | 0.98× | 480.8 ms | 109.9 ms | 13.5 MiB |

### Seven file operations without Git

The same workflow with both Git reads removed. One batch contains grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. Rates count complete workflows per second. The comparison uses the stock macOS utilities.

| Jobs | BSD | Separate | Batch | Batch vs BSD | Batch vs previous |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 18.05 | 93.10 | 419.30 | 23.23× | 1.00× |
| 8 | 89.12 | 446.11 | 1,807.75 | 20.28× | 1.00× |
| 16 | 103.35 | 524.46 | 2,171.97 | 21.02× | 1.01× |
| 30 | 105.84 | 511.69 | 2,169.90 | 20.50× | 1.05× |

### Literal substitutions, delimited fields and unique sorting

Rates are invocations per second at one job on the 1.75 MiB fixture. Ratios compare JUtils with the fastest available competitor at **each** job count. The previous JUtils release delegated all three forms to macOS.

| Command | BSD | GNU | uutils | JUtils | vs previous | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `sed s/needle/ready/g code` | 72.2 | 183.8 | — | 626.2 | 9.62× | 3.41× | 3.16× | 3.23× | 3.09× |
| `awk -F: '{print $2}' code` | 35.5 | 99.7 | — | 549.7 | 15.88× | 5.51× | 5.16× | 4.90× | 5.07× |
| `sort -u code` | 119.0 | 141.2 | 156.1 | 352.7 | 3.53× | 2.26× | 2.38× | 2.26× | 2.24× |

### Changes since 39e70c5

Each ratio divides current throughput by previous JUtils throughput for **identical arguments and invocation modes**. A ratio below 1.00× is a regression in this run. Small differences can reflect noise. The Git rows use the Xcode and PATH wrappers respectively.

| Workload | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: |
| startup | 1.03× | 0.92× | 0.98× | 0.99× |
| grep | 0.98× | 1.05× | 1.00× | 1.05× |
| cut | 1.01× | 1.04× | 1.01× | 0.99× |
| head | 0.99× | 1.06× | 1.03× | 1.00× |
| tail | 1.00× | 0.97× | 0.98× | 1.01× |
| cat | 1.01× | 1.01× | 0.99× | 1.02× |
| sed | 1.00× | 0.93× | 0.99× | 0.97× |
| ls | 0.99× | 0.99× | 1.07× | 0.97× |
| find | 1.01× | 0.97× | 1.00× | 0.97× |
| wc | 0.95× | 1.02× | 1.00× | 1.03× |
| sort | 0.99× | 0.93× | 0.96× | 0.98× |
| uniq | 1.00× | 0.97× | 1.02× | 1.01× |
| tr | 1.02× | 0.95× | 0.33× | 1.07× |
| awk | 0.95× | 1.01× | 1.02× | 0.98× |
| pipeline | 1.01× | 0.99× | 0.97× | 1.00× |
| git-status | 0.99× | 1.00× | 1.03× | 1.01× |
| git-status (PATH) | 1.01× | 1.00× | 0.99× | 0.97× |
| git-diff | 0.95× | 1.00× | 1.01× | 0.97× |
| git-diff (PATH) | 1.01× | 1.04× | 0.99× | 0.96× |
| git-log | 0.97× | 1.01× | 1.03× | 1.08× |
| git-log (PATH) | 0.96× | 1.09× | 1.09× | 0.98× |
| git-show | 1.02× | 1.05× | 0.97× | 1.01× |
| git-show (PATH) | 0.96× | 0.98× | 1.03× | 1.01× |
| git-grep | 1.02× | 0.97× | 1.00× | 1.02× |
| git-grep (PATH) | 0.94× | 1.07× | 0.99× | 1.05× |
| git-cat-file | 1.02× | 1.01× | 1.00× | 1.01× |
| git-cat-file (PATH) | 1.04× | 1.00× | 1.04× | 1.02× |
| files | 1.02× | 1.00× | 1.00× | 1.03× |
| files (batch) | 1.00× | 1.00× | 1.01× | 1.05× |
| sequence | 1.05× | 0.71× | 0.98× | 1.02× |
| sequence (batch) | 1.07× | 1.13× | 1.01× | 0.98× |
| large-grep | 1.03× | — | — | — |
| large-cut | 0.99× | — | — | — |
| large-tr | 1.01× | — | — | — |
| large-sed | 1.00× | — | — | — |
| substitute | 9.62× | 8.13× | 8.96× | 8.32× |
| column | 15.88× | 13.59× | 14.38× | 14.87× |
| unique | 3.53× | 3.61× | 3.68× | 3.58× |

Two measurements fell well below the previous release. In longer repeats, [`tr` at 16 jobs](bench/m4-tr16-repeat.csv) reached 0.86× the previous throughput over 1,120 invocations per variant. The [unbatched sequence at 8 jobs](bench/m4-sequence8-repeat.csv) reached 0.99× over 280 sequences per variant. The table retains the original runs.

### Additional command forms

The three rates and peak RSS use one job. The ratios compare current throughput with previous JUtils at each job count. The last three rows stress line counting with a newline-only file.

| Command | BSD/s | Previous/s | JUtils/s | 1 job | 8 jobs | 16 jobs | 30 jobs | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -Fc needle large` | 7.6 | 159.6 | 163.3 | 1.02× | 1.00× | 1.07× | 0.97× | 29.7 MiB |
| `cut -d: -f2 code` | 42.7 | 564.3 | 566.9 | 1.00× | 0.98× | 0.93× | 1.00× | 1.8 MiB |
| `head -n 450000 large` | 52.5 | 302.5 | 303.4 | 1.00× | 0.96× | 0.98× | 0.99× | 1.7 MiB |
| `tail -n 450000 large` | 22.3 | 230.7 | 237.5 | 1.03× | 1.13× | 1.01× | 1.05× | 1.8 MiB |
| `cat -n code` | 20.9 | 467.4 | 468.7 | 1.00× | 0.95× | 0.97× | 0.97× | 1.8 MiB |
| `sed -n 450000,450001p large` | 24.5 | 310.7 | 310.6 | 1.00× | 1.00× | 1.04× | 1.02× | 1.7 MiB |
| `ls -1A wide` | 118.0 | 234.5 | 240.0 | 1.02× | 1.04× | 1.02× | 1.03× | 2.1 MiB |
| `find wide -maxdepth 1 -type f` | 165.9 | 244.5 | 257.2 | 1.05× | 1.01× | 0.97× | 1.01× | 2.1 MiB |
| `wc -w code` | 303.9 | 555.0 | 556.0 | 1.00× | 1.00× | 1.01× | 1.00× | 1.6 MiB |
| `wc code` | 305.1 | 548.6 | 549.5 | 1.00× | 0.95× | 1.01× | 1.03× | 1.6 MiB |
| `sort large` | 5.7 | 23.9 | 23.8 | 0.99× | 0.99× | 0.94× | 0.97× | 35.7 MiB |
| `uniq large` | 21.4 | 120.3 | 120.0 | 1.00× | 1.04× | 1.03× | 0.99× | 29.7 MiB |
| `tr a-z A-Z < code` | 19.3 | 703.0 | 699.2 | 0.99× | 1.03× | 1.00× | 0.95× | 1.7 MiB |
| `awk '{print $1}' large` | 2.0 | 111.0 | 111.5 | 1.00× | 1.01× | 0.97× | 0.96× | 29.7 MiB |
| `head -n 9000000 lines` | 3.7 | 516.5 | 514.8 | 1.00× | 0.98× | 0.92× | 0.98× | 1.7 MiB |
| `tail -n 9000000 lines` | 68.0 | 474.4 | 472.7 | 1.00× | 1.06× | 0.99× | 1.03× | 1.8 MiB |
| `sed -n 9000000,9000100p lines` | 1.6 | 520.6 | 508.8 | 0.98× | 0.97× | 0.92× | 1.03× | 1.7 MiB |

### Utility throughput

The first five result columns are invocations per second at one job. The first ratio compares JUtils with the fastest listed rival at one job. The last four compare JUtils with BSD at each concurrency. The search column uses ripgrep for grep and fd for find. A dash means no comparable measurement.

| Tool | BSD | JUtils | GNU | uutils | Search | vs best | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 109.5 | 680.0 | 677.2 | — | 350.1 | 1.00× | 6.21× | 6.74× | 6.71× | 6.72× |
| cut | 42.2 | 589.6 | 386.9 | 232.3 | — | 1.52× | 13.98× | 13.27× | 13.42× | 13.21× |
| head | 1,061.7 | 735.8 | 807.1 | 278.2 | — | 0.69× | 0.69× | 0.76× | 0.75× | 0.73× |
| tail | 1,031.8 | 731.2 | 792.4 | 280.1 | — | 0.71× | 0.71× | 0.72× | 0.73× | 0.82× |
| cat | 923.6 | 652.5 | 712.1 | 219.9 | — | 0.71× | 0.71× | 0.76× | 0.75× | 0.76× |
| sed | 294.6 | 713.2 | 311.8 | — | — | 2.29× | 2.42× | 2.28× | 2.43× | 2.57× |
| ls | 725.2 | 647.8 | 644.6 | 250.4 | — | 0.89× | 0.89× | 1.06× | 1.06× | 0.98× |
| find | 767.2 | 665.4 | 651.4 | — | 261.9 | 0.87× | 0.87× | 1.09× | 1.08× | 0.99× |
| wc | 106.4 | 471.0 | — | — | — | 4.43× | 4.43× | 3.85× | 3.69× | 3.74× |
| sort | 118.7 | 333.5 | 137.2 | 163.6 | — | 2.04× | 2.81× | 2.92× | 2.98× | 2.97× |
| uniq | 250.3 | 571.7 | 255.4 | 226.5 | — | 2.24× | 2.28× | 2.26× | 2.40× | 2.23× |
| tr | 19.0 | 681.0 | 406.0 | 240.3 | — | 1.68× | 35.84× | 33.08× | 11.07× | 34.93× |
| awk | 32.1 | 537.4 | 109.8 | — | — | 4.89× | 16.74× | 15.51× | 16.33× | 16.11× |
| pipeline | 99.2 | 688.4 | — | — | — | 6.94× | 6.94× | 7.67× | 7.26× | 7.80× |

### Git throughput

All five rates are invocations per second at one job. Apple is the system launcher. Xcode and Homebrew are direct invocations. The two JUtils modes run the corresponding native Git.

| Read | Apple | Xcode | apple-git | Homebrew | git | vs Apple | vs Xcode | vs Homebrew |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| status | 67.7 | 105.9 | 94.5 | 117.6 | 98.2 | 1.40× | 0.89× | 0.83× |
| diff | 53.9 | 86.7 | 74.2 | 99.6 | 86.1 | 1.38× | 0.86× | 0.87× |
| log | 95.0 | 254.2 | 173.6 | 211.0 | 153.3 | 1.83× | 0.68× | 0.73× |
| show | 88.4 | 192.3 | 150.0 | 178.1 | 131.6 | 1.70× | 0.78× | 0.74× |
| grep | 84.2 | 178.4 | 138.0 | 186.6 | 137.1 | 1.64× | 0.77× | 0.73× |
| cat-file | 90.3 | 209.3 | 155.0 | 197.1 | 141.4 | 1.72× | 0.74× | 0.72× |

### Large file

The same operations on 28 MiB with one job, in invocations per second.

| Tool | BSD | JUtils | GNU | uutils | ripgrep | vs BSD | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 7.2 | 280.7 | 630.4 | — | 183.5 | 38.95× | 0.45× |
| cut | 2.7 | 127.7 | 45.2 | 70.2 | — | 46.48× | 1.82× |
| tr | 1.2 | 296.1 | 51.5 | 160.0 | — | 236.92× | 1.85× |
| sed | 24.8 | 363.7 | 30.7 | — | — | 14.67× | 11.86× |

### Startup

Median wall time in milliseconds for an empty-file copy. Fresh uses a newly written executable for each wave. Repeat immediately reuses that path. The installed columns use the main matrix.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm |
| --- | ---: | ---: | ---: | ---: |
| 1 | 144.033 | 4.290 | 1.069 | 1.478 |
| 8 | 142.875 | 4.258 | 1.374 | 1.804 |
| 16 | 153.467 | 4.961 | 2.528 | 3.298 |
| 30 | 153.163 | 6.777 | 4.142 | 5.515 |

<!-- end results -->

## How to reproduce

Use Python 3.10 or newer and build the universal binary with the [release instructions](#build-and-use).

```sh
cargo build --locked --release --example measure
export JUTILS="$PWD/dist/jutils"
baseline=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive d76c37b | tar -xf - -C "$baseline"
(cd "$baseline" && ./scripts/release.sh && cd dist && shasum -a 256 -c ../bench/m4-SHA256SUMS)
python3 bench/run.py --counters --baseline "$baseline/dist/jutils" --out target/counts.csv \
  --only awk-code sed-code grep-code fold-code head-batch tail-batch
python3 bench/run.py --counters --baseline "$baseline/dist/jutils" --out target/dense.csv \
  --only awk-lines sed-lines grep-lines fold-large --jobs 1
python3 bench/run.py --baseline "$baseline/dist/jutils" --out target/basic.csv \
  --only startup head tail files
python3 bench/startup.py > target/counts-startup.csv
```

See [d76c37b](https://github.com/JudeMurphy/JUtils/blob/d76c37b/README.md#how-to-reproduce) for the earlier slice tests. See [99627ec](https://github.com/JudeMurphy/JUtils/blob/99627ec/README.md#how-to-reproduce) for the earlier filter suite. The [9a52469 instructions](https://github.com/JudeMurphy/JUtils/blob/9a52469/README.md#how-to-reproduce) reproduce the earlier search and word counts.

<details>
<summary>Reproduce the earlier 13-tool matrix</summary>

Use a separate checkout at `06f9721` and build its universal binary before running these commands.

```sh
cargo build --locked --release --example measure
export JUTILS="$PWD/dist/jutils"
baseline=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive 39e70c5 | tar -xf - -C "$baseline"
(cd "$baseline" && ./scripts/release.sh && cd dist && shasum -a 256 -c ../bench/m4-SHA256SUMS)
python3 bench/run.py --baseline "$baseline/dist/jutils" --out target/bench.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --large --jobs 1 --out target/large.csv
python3 bench/startup.py > target/startup.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --extra --jobs 1 --out target/extra.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --extra --jobs 8 16 30 --out target/parallel.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --records --out target/records.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --only tr --jobs 16 --batches 7 --rounds 10 --out target/tr16-repeat.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --only sequence --jobs 8 --batches 7 --rounds 5 --out target/sequence8-repeat.csv
```

</details>

Omit `--baseline` to measure only current tools. Run the two extra suites separately to reproduce the recorded shuffle order. The [driver](bench/run.py) discovers optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or locally extracted bottles under `target/competitors/FORMULA/VERSION/bin`. Match versions for comparable runs. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

1. A seeded fixture duplicates 16,384 source-like records in pairs, matches every 127th pair, and appends one changed line after a Git commit. The main tree has 512 files. The additional forms use `wide` with 8,192 files, `code` with 1.75 MiB of source, `large` with 16 copies of the original source (28 MiB), and `lines` with ten million newline bytes for wide count columns and dense line scans. The wc comparisons exclude GNU and uutils because their count padding differs. The same applies to `uniq -c`.
2. The sequence runs Git status and diff, grep, head, sed, cut, tail, find, then a cat/grep/wc pipeline. The batch variant keeps both Git calls separate and groups the remaining seven file commands. The separate variant launches each JUtils command individually. Each sequence must match the concatenated BSD output and all commands must exit successfully. The direct control uses Xcode Git plus BSD tools. The standalone Git comparisons also time Homebrew Git. Git system and global configuration are isolated, with optional locks disabled for all variants. No live working tree is modified.
3. A first observation precedes output validation. Warm samples follow byte and exit checks. Find compares the same pathname multiset because fd traversal order differs. All runs use the C locale and identical input for each case. The [timing harness](examples/measure.rs) starts jobs at a barrier, runs fresh commands without a shell and drains final stdout through a pipe for `--counters`. Other suites send it to `/dev/null`. A null sink can enable shortcuts in some tools, so these timings do not predict terminal or downstream pipe costs. Three shuffled batches each run at least two rounds per job and ten operations in total.
4. Throughput divides total completions by combined elapsed batch time. Speedup divides JUtils throughput by the reference rate. p95 uses nearest rank. Darwin `wait4` supplies user plus system CPU and the maximum RSS of any one child, excluding harness and aggregate concurrent memory. The first observation is repeated across job rows for context. Small differences may be noise.
5. The [startup experiment](bench/startup.py) runs 20 pairs per concurrency using fresh executable copies written with `F_NOCACHE`, then the same paths warm. This is a cold-executable proxy for JUtils and may include macOS security checks. macOS terminated a fresh copy of the system cat executable, so only installed BSD timings are shown. System, dyld and storage caches remain uncontrolled. No reboot or system-wide cache purge was performed.

To refresh the counter chart and table, copy `target/counts.csv` and `target/dense.csv` to `bench/m4-counts.csv` and `bench/m4-dense.csv`, then run `python3 bench/report.py`. Update the short-read summary against those data and `target/basic.csv`.

## Verification

Run from the checkout after building `dist/jutils` with the release script.

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
JUTILS=dist/jutils FUZZ=125 SEED=4903 python3 tests/differential.py
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 python3 tests/differential.py
```

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [differential suite](tests/differential.py) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

### Check all three tools together

With a logged-in Mac desktop and trusted builds of [JTerm](https://github.com/JudeMurphy/JTerm) and [JBash](https://github.com/JudeMurphy/JBash), run this optional check from the JUtils root. Adjust the two paths for your checkouts.

```sh
JUTILS=dist/jutils python3 tests/mac_suite.py ../JTerm/.build/JTerm.app ../JBash/target/universal/jbash
```

The [test](tests/mac_suite.py) opens a temporary copy of JTerm with isolated startup files. It runs JBash on a real PTY, checks a `case` filter and verifies the exact bytes of a five-command JUtils batch. It leaves the original app and shell configuration in place.

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <a href="https://github.com/JudeMurphy/JBash">JBash</a> ·
  <strong>JUtils</strong>
</p>
