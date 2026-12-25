# JUtils

**13 macOS utilities in one Rust binary for coding agents.** Count matching lines in a single scan. Batch independent reads to pay the process startup cost once.

[Quick start](#build-and-use) · [Command support](#compatibility) · [Agent setup](#git-and-agents) · [Benchmarks](#measurements) · [Reproduce the results](#how-to-reproduce)

![On an Apple M4, batched JUtils completed 3.17× as many nine-command sequences per second as BSD tools with Apple Git at one job, 1.86× at eight, 1.81× at sixteen and 1.74× at thirty.](bench/throughput.svg)

On an **M4 MacBook Air** with 30 concurrent jobs, JUtils completed **90.05 workflows per second** against **51.75** for the stock tools. Each workflow ran two Git commands and seven file operations on a generated repository. [See the complete comparison](#nine-command-sequence), including direct Xcode Git and unbatched JUtils.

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

The Rust paths below expect a single regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset. Text and directory operations require `LC_ALL=C` or `LC_ALL=POSIX`. The raw file commands `cat`, `head`, `tail`, and `wc` also work without that override.

| Command form | What runs in Rust |
| --- | --- |
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. The `-F`, `-Fn`, `-Fc` forms require bounded text. |
| `cut -d : -f 2 FILE` | One single-byte delimiter other than LF, one field from 1 through 2048 |
| `head [-n N] FILE`, `tail [-n N] FILE` | Positive decimal counts, default 10. Tail scans backward. |
| `cat FILE` | Byte copy |
| `sed -n 30,100p FILE` | Inclusive positive ascending line range. Reads to EOF to catch errors. |
| `ls -1 DIR` | Visible names in byte order, no color environment overrides |
| `find DIR -maxdepth 1 -type f -print` | Direct regular children, including dotfiles, without following symlinks |
| `wc -l FILE` | Also `-c`, `-lc`, `-cl` and `wc -l < FILE`. Uses BSD column spacing. |
| `sort [-r] FILE` | Bounded text, at most 500,000 LF bytes, bytewise order |
| `uniq [-c] FILE` | Adjacent equal lines in bounded text |
| `tr : , < FILE` | Single literal byte to byte with regular stdin. No sets, ranges, or escapes. |
| `awk '{print $1}' FILE` | Exact field-print form for fields 1 through 99 with default separators on bounded text |

**Bounded text** means at most 8 MiB with no NUL bytes. These commands decide whether to delegate before emitting output. Directory listings accept up to 65,536 selected names. Non-UTF-8 arguments and special inputs generally use native tools.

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

Single-byte `tr` translates 64 bytes at a time and handles the remainder byte by byte. The M4 build uses four 16-byte NEON selections per group. Each Rust invocation uses one worker. Delegated tools control their own parallelism.

</details>

## Measurements

**Test machine** · Apple M4 MacBook Air (Mac16,13) · 10 cores · 24 GiB · macOS 26.6.2 (25G83) · Xcode 26.4 · SDK 26.4

The universal binary ran natively on ARM64 on December 24, 2026. The tests used generated fixtures. The [previous build](https://github.com/JudeMurphy/JUtils/commit/59859f62f76ccb3628b1df193745f276565cee0f) ran alongside this one. These results describe specific workloads on one machine.

| Workload | Main finding | Tradeoff |
| --- | --- | --- |
| Seven file operations, 30 jobs | **4.12×** previous throughput with batching | Adding two Git calls reduced the gain to **7.5%**. |
| Nine commands, 16 jobs | **14%** more sequences per second than the previous build | p95 latency rose from 261 to 284 ms. |
| Single-byte `tr`, 28 MiB | **2.06×** the previous build, **1.88×** uutils and **236.70×** BSD | This result applies to translating `:` to `,` from a regular file. |

The nine-command sequence cleared the 2× goal against BSD plus Apple Git at one job. It fell short at 8, 16 and 30 jobs. Standalone `head`, `tail` and `cat` were faster with BSD at all four concurrency levels.

[Full matrix](bench/m4.csv) · [Large files](bench/m4-large.csv) · [Startup](bench/m4-startup.csv) · [16-job repeat](bench/m4-tr-repeat.csv)

<!-- results -->

### Nine-command sequence

Rates are complete sequences per second. All JUtils variants use `apple-git`. The last three columns show p95 latency, mean CPU time and peak child RSS for the batched sequence.

| Jobs | BSD + Apple Git | BSD + Xcode Git | Previous | Separate | Batch | vs Apple | vs previous | p95 | CPU | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 12.38 | 14.03 | 29.53 | 29.14 | 39.24 | 3.17× | 1.33× | 26.2 ms | 22.2 ms | 13.5 MiB |
| 8 | 43.09 | 48.28 | 73.47 | 72.11 | 80.11 | 1.86× | 1.09× | 106.4 ms | 91.9 ms | 13.5 MiB |
| 16 | 48.27 | 56.00 | 76.16 | 77.03 | 87.14 | 1.81× | 1.14× | 284.4 ms | 105.7 ms | 13.6 MiB |
| 30 | 51.75 | 58.62 | 83.76 | 84.44 | 90.05 | 1.74× | 1.08× | 505.9 ms | 98.9 ms | 13.5 MiB |

### Changes since 59859f6

Each ratio compares current throughput with the previous binary in the same benchmark run. The file rows isolate the seven commands that run after Git. The translation rows use the same `tr : ,` invocation on both versions.

| Workload | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: |
| File reads, separate | 1.02× | 1.00× | 1.03× | 1.03× |
| File reads, batch | 4.54× | 4.03× | 4.14× | 4.12× |
| Nine commands, separate | 0.99× | 0.98× | 1.01× | 1.01× |
| Nine commands, batch | 1.33× | 1.09× | 1.14× | 1.08× |
| tr, 1.75 MiB | 1.16× | 1.19× | 4.64× | 1.07× |
| tr, 28 MiB | 2.06× | — | — | — |

The 16-job `tr` ratio above was an outlier. A [longer repeat](bench/m4-tr-repeat.csv) with 1,120 invocations per variant measured **1.26×**. Use the repeat for that case.

### Utility throughput

The first five result columns are invocations per second at one job. Ratios compare JUtils to BSD at each concurrency. The search column uses ripgrep for grep and fd for find. A dash means no comparable measurement.

| Tool | BSD | JUtils | GNU | uutils | Search | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 112.2 | 735.6 | 726.6 | — | 378.2 | 6.55× | 6.76× | 6.29× | 5.97× |
| cut | 43.9 | 586.5 | 405.8 | 242.6 | — | 13.37× | 13.23× | 13.47× | 12.41× |
| head | 1,068.0 | 739.1 | 799.0 | 284.2 | — | 0.69× | 0.71× | 0.77× | 0.73× |
| tail | 1,042.4 | 739.5 | 789.0 | 288.9 | — | 0.71× | 0.76× | 0.75× | 0.77× |
| cat | 989.2 | 712.2 | 782.5 | 279.2 | — | 0.72× | 0.74× | 0.75× | 0.75× |
| sed | 292.2 | 717.0 | 312.2 | — | — | 2.45× | 2.51× | 2.55× | 2.47× |
| ls | 739.3 | 652.0 | 651.3 | 252.5 | — | 0.88× | 1.01× | 1.02× | 1.01× |
| find | 776.3 | 658.0 | 649.5 | — | 260.7 | 0.85× | 1.08× | 1.09× | 1.11× |
| wc | 112.5 | 530.1 | — | — | — | 4.71× | 4.04× | 3.78× | 3.73× |
| sort | 118.7 | 270.0 | 137.8 | 168.4 | — | 2.27× | 2.37× | 2.41× | 2.51× |
| uniq | 255.8 | 576.0 | 260.3 | 234.3 | — | 2.25× | 2.23× | 2.22× | 2.13× |
| tr | 20.2 | 690.2 | 432.8 | 274.5 | — | 34.25× | 29.23× | 29.30× | 15.72× |
| awk | 32.4 | 554.4 | 109.5 | — | — | 17.10× | 14.68× | 15.14× | 15.81× |
| pipeline | 94.6 | 688.2 | — | — | — | 7.27× | 7.33× | 7.60× | 7.66× |

### Git throughput

All five rates are invocations per second at one job. Apple is the system launcher. Xcode and Homebrew are direct invocations. The two JUtils modes run the corresponding native Git.

| Read | Apple | Xcode | apple-git | Homebrew | git | vs Apple | vs Xcode | vs Homebrew |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| status | 62.9 | 105.7 | 93.9 | 114.9 | 95.6 | 1.49× | 0.89× | 0.83× |
| diff | 62.5 | 97.0 | 84.5 | 105.8 | 90.4 | 1.35× | 0.87× | 0.85× |
| log | 107.9 | 264.6 | 189.9 | 232.8 | 171.1 | 1.76× | 0.72× | 0.74× |
| show | 91.8 | 187.8 | 159.8 | 195.7 | 145.4 | 1.74× | 0.85× | 0.74× |
| grep | 94.2 | 197.2 | 153.2 | 198.8 | 151.9 | 1.63× | 0.78× | 0.76× |
| cat-file | 101.3 | 229.2 | 172.7 | 206.0 | 155.7 | 1.71× | 0.75× | 0.76× |

### Large file

The same operations on 28 MiB with one job, in invocations per second.

| Tool | BSD | JUtils | GNU | uutils | ripgrep | vs BSD |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 7.7 | 277.8 | 674.5 | — | 187.7 | 35.92× |
| cut | 2.8 | 130.1 | 45.7 | 70.6 | — | 46.37× |
| tr | 1.2 | 286.4 | 51.4 | 152.7 | — | 236.70× |
| sed | 23.9 | 313.8 | 30.1 | — | — | 13.12× |

### Startup

Median wall time in milliseconds for an empty-file copy. Fresh uses a newly written executable for each wave. Repeat immediately reuses that path. The installed columns use the main matrix.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm |
| --- | ---: | ---: | ---: | ---: |
| 1 | 944.831 | 7.399 | 0.855 | 1.470 |
| 8 | 931.208 | 6.130 | 1.391 | 1.777 |
| 16 | 914.558 | 6.246 | 2.510 | 3.306 |
| 30 | 956.924 | 6.992 | 4.152 | 5.822 |

<!-- end results -->

## How to reproduce

Use Python 3.10 or newer and build the universal binary with the [release instructions](#build-and-use).

```sh
cargo build --locked --release --example measure
export JUTILS="$PWD/dist/jutils"
baseline=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive 59859f6 | tar -xf - -C "$baseline"
(cd "$baseline" && ./scripts/release.sh && cd dist && shasum -a 256 -c ../bench/m4-SHA256SUMS)
python3 bench/run.py --baseline "$baseline/dist/jutils" --out target/bench.csv
python3 bench/run.py --baseline "$baseline/dist/jutils" --large --jobs 1 --out target/large.csv
python3 bench/startup.py > target/startup.csv
python3 bench/run.py --only tr --jobs 16 --batches 7 --rounds 10 --baseline "$baseline/dist/jutils" --out target/tr-repeat.csv
```

Omit `--baseline` to measure only current tools. The [driver](bench/run.py) discovers optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or locally extracted bottles under `target/competitors/FORMULA/VERSION/bin`. Match versions for comparable runs. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

1. A seeded fixture duplicates 16,384 source-like records in pairs, matches every 127th pair, and appends one changed line after a Git commit. The tree has 512 files. The large case repeats the original 1.75 MiB file 16 times. The count fixture uses ten million newline bytes to exercise wide columns. GNU and uutils counts are excluded because their padding differs.
2. The sequence runs Git status and diff, grep, head, sed, cut, tail, find, then a cat/grep/wc pipeline. The batch variant keeps both Git calls separate and groups the remaining seven file commands. The separate variant launches each JUtils command individually. Each sequence must match the concatenated BSD output and all commands must exit successfully. The direct control uses Xcode Git plus BSD tools. The standalone Git comparisons also time Homebrew Git. Git system and global configuration are isolated, with optional locks disabled for all variants. No live working tree is modified.
3. A first observation precedes output validation. Warm samples follow byte and exit checks. Find compares the same pathname multiset because fd traversal order differs. All runs use the C locale and identical input for each case. The [timing harness](examples/measure.rs) starts jobs at a barrier, runs fresh commands without a shell and sends final stdout to `/dev/null`. A null sink can enable shortcuts in some tools, so these timings do not predict terminal or downstream pipe costs. Three shuffled batches each run at least two rounds per job and ten operations in total.
4. Throughput divides total completions by combined elapsed batch time. Speedup divides JUtils throughput by the reference rate. p95 uses nearest rank. Darwin `wait4` supplies user plus system CPU and the maximum RSS of any one child, excluding harness and aggregate concurrent memory. The first observation is repeated across job rows for context. Small differences may be noise.
5. The [startup experiment](bench/startup.py) runs 20 pairs per concurrency using fresh executable copies written with `F_NOCACHE`, then the same paths warm. This is a cold-executable proxy for JUtils and may include macOS security checks. macOS terminated a fresh copy of the system cat executable, so only installed BSD timings are shown. System, dyld and storage caches remain uncontrolled. No reboot or system-wide cache purge was performed.

After repeating the full M4 protocol, update all four linked CSVs and run `python3 bench/report.py` to regenerate the chart and tables. Review the highlights against the new results. Keep other machines' measurements separate.

## Verification

Run from the checkout after building `dist/jutils` with the release script.

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
JUTILS=dist/jutils FUZZ=125 SEED=4903 python3 tests/differential.py
```

Rust tests exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [differential suite](tests/differential.py) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.
