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

<!-- headline -->

On an M4 MacBook Air, JUtils ran **39.1 nine-command workflows per second** at one job and **94.2** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.18× at one job** and **1.81× at 30 jobs**. [See the workloads](#agent-workflows) or [compare all 13 tools](#utility-throughput).

<!-- end headline -->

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

For both architectures, install the two Rust targets and run the release script. Cargo builds both slices together. A [Rust helper](scripts/build_id.rs) sets reproducible Mach-O identifiers before signing.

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

The [JUtils skill](.agents/skills/jutils/SKILL.md) helps Codex and Claude Code count records, extract fields and batch compatible reads. Use [JBash](https://github.com/JudeMurphy/JBash#agent-skill) for shell control flow and [JTerm](https://github.com/JudeMurphy/JTerm#agent-skill) for a visible session. Both agents share the same skill in this checkout.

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

Use `apple-git` only when `xcrun --find git` returns `/Applications/Xcode.app/Contents/Developer/usr/bin/git` and the agent permits it. See the [Git benchmarks](#git-throughput) for the cost of each route. Git handles history, filters, attributes, hooks, repository discovery, index updates and errors.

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

**M4 MacBook Air** · 10 cores · 24 GiB · macOS 26.6.2 (25G83) · December 25, 2026

The [universal binary](bench/m4-SHA256SUMS) ran natively on Apple Silicon. The chart shows how many 1.75 MiB source files each tool can count per second with `awk 'END {print NR}'`. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counting throughput compared with GNU awk and macOS awk. At 1 job, 3.96× GNU awk and 22.04× macOS awk. At 8 jobs, 3.57× GNU awk and 17.89× macOS awk. At 16 jobs, 2.98× GNU awk and 13.52× macOS awk. At 30 jobs, 3.67× GNU awk and 18.58× macOS awk.](bench/counts.svg)

<!-- results -->

### Agent workflows

Completed workflows per second. One file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The nine-command workflow adds Git status and diff. JUtils calls `apple-git` for those reads. The ratio compares the full JUtils workflow with BSD and Apple Git. The p95 column shows JUtils latency for all nine commands.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 20.6 | 449.4 | 12.3 | 14.1 | 39.1 | 3.18× | 26.4 ms |
| 8 | 105.7 | 2,034.4 | 43.2 | 48.7 | 81.1 | 1.88× | 105.8 ms |
| 16 | 109.9 | 2,359.4 | 50.3 | 53.2 | 89.6 | 1.78× | 283.1 ms |
| 30 | 114.6 | 2,430.5 | 52.2 | 60.3 | 94.2 | 1.81× | 521.7 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 747.7 | 109.7 | 741.0 | — | 354.7 | 1.01× |
| `cut -d : -f 2 code` | 555.0 | 43.8 | 380.1 | 223.4 | — | 1.46× |
| `head -n 100 code` | 736.0 | 1,072.4 | 823.2 | 281.6 | — | 0.69× |
| `tail -n 100 code` | 743.9 | 1,078.3 | 800.1 | 285.5 | — | 0.69× |
| `cat code` | 717.7 | 1,011.4 | 799.3 | 278.9 | — | 0.71× |
| `sed -n 30,100p code` | 727.3 | 289.6 | 312.2 | — | — | 2.33× |
| `ls -1 tree` | 658.5 | 748.6 | 644.1 | 248.6 | — | 0.88× |
| `find tree -maxdepth 1 -type f -print` | 622.4 | 718.2 | 589.3 | — | 223.8 | 0.87× |
| `wc -l lines` | 524.7 | 111.8 | — | — | — | 4.69× |
| `sort code` | 333.6 | 116.4 | 137.7 | 165.8 | — | 2.01× |
| `uniq code` | 570.6 | 252.6 | 257.5 | 228.4 | — | 2.22× |
| `tr : , < code` | 697.3 | 20.3 | 430.7 | 273.8 | — | 1.62× |
| `awk '{print $1}' code` | 554.4 | 31.8 | 107.3 | — | — | 5.16× |

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` file contains 28 MiB. The `lines` stress test contains ten million empty lines.

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 749.2 | 34.0 | 189.1 | — | 3.96× |
| `sed -n '$=' code` | 668.8 | 209.6 | 261.9 | — | 2.55× |
| `grep -c '^' code` | 668.7 | 361.6 | 454.2 | 282.7 | 1.47× |
| `awk 'END {print NR}' lines` | 491.4 | 2.0 | 6.7 | — | 73.37× |
| `sed -n '$=' lines` | 481.7 | 1.0 | 4.0 | — | 119.21× |
| `grep -c '^' lines` | 508.3 | 2.8 | 6.2 | 6.9 | 73.83× |
| `grep -i NeEDLe code` | 628.1 | 33.7 | 486.8 | 314.9 | 1.29× |
| `grep -ic NeEDLe large` | 219.9 | 2.3 | 102.9 | 133.9 | 1.64× |

### Git throughput

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac.

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 66.5 | 110.5 | 92.6 | 118.6 | 97.2 |
| `diff -- code` | 61.6 | 93.7 | 83.1 | 103.7 | 87.8 |
| `log -1 --format=%s` | 109.1 | 271.4 | 194.5 | 237.7 | 170.9 |
| `show HEAD:code` | 99.5 | 222.8 | 169.6 | 202.5 | 150.6 |
| `grep -F needle -- code` | 91.7 | 193.0 | 153.0 | 194.2 | 147.0 |
| `cat-file -p HEAD:code` | 99.9 | 222.8 | 170.1 | 203.7 | 147.9 |

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 123.832 | 4.714 | 0.865 | 1.280 | 487.9 | 465.5 |
| 8 | 126.980 | 5.711 | 1.552 | 2.163 | 1,774.5 | 1,775.9 |
| 16 | 129.864 | 4.697 | 2.717 | 3.560 | 1,829.8 | 1,824.6 |
| 30 | 133.533 | 6.846 | 4.182 | 5.865 | 1,879.7 | 1,863.0 |

<!-- end results -->

[Tools and workflows](bench/m4-tools.csv) · [Counts and excerpts](bench/m4-counts.csv) · [Stress tests](bench/m4-dense.csv) · [Startup](bench/m4-counts-startup.csv)

## How to reproduce

Build the [universal binary](#build-and-use), then run these commands from the project root. The Rust driver generates fixtures, checks results and times commands in one process. Use `--only` to run selected cases.

```sh
cargo build --locked --release --example benchmark
bench=target/release/examples/benchmark
export JUTILS="$PWD/dist/jutils"
"$bench" --out target/m4-tools.csv
"$bench" --counters --out target/m4-counts.csv \
  --only awk-code sed-code grep-code fold-code head-batch tail-batch
"$bench" --counters --out target/m4-dense.csv \
  --only awk-lines sed-lines grep-lines fold-large --jobs 1
"$bench" --startup --out target/m4-counts-startup.csv
```

For a benchmark refresh, replace the four matching CSVs in `bench/` together, update the machine details and binary hashes, then run `target/release/examples/benchmark --report`. The [report generator](bench/report.rs) updates the headline, chart and tables in place. `cargo test --locked --example benchmark` checks them against the CSVs.

<details>
<summary>Inputs, timing and competitor versions</summary>

The published CSVs used a separate timing executable. The [Rust runner](bench/main.rs) uses the same seeded inputs, shuffled order and sampling rules. When comparing builds, measure them together with `--baseline PATH`.

1. The [default suite](bench/plans.rs) creates a temporary Git repository with 512 files in `tree` and 16,384 pairs of generated records in `code`. Every 127th pair matches. It commits the fixture and adds one changed line. Git uses isolated configuration and disables optional locks for every variant.
2. The runner checks output, diagnostics and exit codes before timing. For `find` it compares the same pathnames with duplicates, allowing different traversal orders. GNU and uutils `wc` use different count padding and are excluded.
3. The [timing harness](bench/measure.rs) starts jobs together without a shell and uses the C locale. Each variant runs in three shuffled batches with at least two rounds per job and ten operations per batch. The counter suite drains stdout through a pipe. Other tests use `/dev/null`, which can allow shortcuts.
4. Rates divide completed operations by total elapsed batch time. p95 uses nearest rank. The CSVs include elapsed time, mean child CPU time and maximum single-child RSS. Small differences can reflect noise.
5. The [startup test](bench/main.rs) runs 20 pairs per concurrency, first on a fresh copy written with `F_NOCACHE` and then on the same path. This approximates a cold executable. System caches remain in place.

The driver finds optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or under `target/competitors/FORMULA/VERSION/bin`. The build used Xcode 26.4 and SDK 26.4. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

</details>

## Verification

Run from the checkout after building `dist/jutils` with the release script.

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --bin jutils --examples
JUTILS=dist/jutils FUZZ=125 SEED=4903 cargo test --locked --test differential
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 cargo test --locked --test differential
```

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [differential suite](tests/differential.rs) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

### Check all three tools together

With a logged-in Mac desktop and trusted builds of [JTerm](https://github.com/JudeMurphy/JTerm) and [JBash](https://github.com/JudeMurphy/JBash), run this optional check from the JUtils root. Adjust the two paths for your checkouts.

```sh
JUTILS=dist/jutils JTERM_APP=../JTerm/.build/JTerm.app JBASH=../JBash/target/universal/jbash \
  cargo test --locked --test mac_suite -- --ignored
```

The [test](tests/mac_suite.rs) opens a temporary copy of JTerm with isolated startup files. It runs JBash on a real PTY, checks a `case` filter and verifies the exact bytes of a five-command JUtils batch. It leaves the original app and shell configuration in place.

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <a href="https://github.com/JudeMurphy/JBash">JBash</a> ·
  <strong>JUtils</strong>
</p>
