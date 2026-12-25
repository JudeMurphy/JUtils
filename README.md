<h1 align="center">
  <img src="docs/images/jutils.webp" width="100%" alt="JUtils — 21 CLI tools for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#build-and-use">Get started</a> ·
  <a href="#inspect-a-checkout">Inspect files</a> ·
  <a href="#deduplicate-a-path-list">Deduplicate paths</a> ·
  <a href="#git-and-agents">Agent skill</a> ·
  <a href="#compatibility">Commands</a> ·
  <a href="#measurements">Benchmarks</a> ·
  <a href="#verification">Verify</a>
</p>

**JUtils packs 21 command-line tools into one Rust binary for Intel and Apple Silicon Macs.** Check a file’s size, preview its contents and count its lines in one process with [`batch`](#inspect-a-checkout). Extract a numbered excerpt from a large log with [`pipe`](#pipeline-grammar). The [command guide](docs/agent-commands.md) shows when to use each with Codex and Claude Code.

| M4 MacBook Air | JUtils | Relative throughput |
| --- | ---: | --- |
| [Number a 21-line excerpt in 112 MiB](#repository-traversal) | **88.9 files/s** | 335.36× macOS cat + sed · 18.56× GNU cat + sed |
| [Deduplicate 1.2M paths, cycling](#filtering-and-deduplication) | **212.7 files/s** | 56.83× macOS sort · 11.66× GNU sort |
| [Deduplicate 1.2M paths, shuffled](#filtering-and-deduplication) | **48.3 files/s** | 10.70× macOS sort · 3.39× GNU sort |
| [Six path checks, 30 jobs](#path-checks-in-one-process) | **3,940.4 runs/s** | 4.08× macOS utilities |
| [Seven file reads, 30 jobs](#agent-workflows) | **2,342.4 runs/s** | 20.94× macOS utilities |
| [Inspect files and Git, 30 jobs](#agent-workflows) | **246.4 runs/s** | 3.61× macOS tools and Apple Git |

The first three rows use one job. The last three show total throughput across 30 jobs. Both `sort -u` tests use the same paths in different orders.

Adding `git status` and `git diff` to the seven file reads reduced the speedup from **20.94×** to **3.61×** in an existing checkout and [**1.82× in a fresh checkout**](#agent-workflows). For a single short read, [macOS head, tail and cat were faster](#utility-throughput).

## Build and use

JUtils is experimental. It runs only when you call it. It installs no hooks, changes no global settings, and keeps no background process or cached Git results.

Install rustup and Xcode or the Command Line Tools on macOS. The checkout pins [Rust 1.100.0](rust-toolchain.toml).

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo build --locked --release
./target/release/jutils --help
```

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

### Inspect a checkout

Run these examples from the JUtils checkout. The physical walk includes hidden and ignored files and skips symlink targets. For an ignore-aware list, use `rg --files -g '*.rs' src` instead.

```sh
J=./target/release/jutils

# Save all Rust source paths, including names with spaces or newlines.
LC_ALL=C "$J" find src -name '*.rs' -type f -print0 > target/rust-files.nul

# Print 21 lines with their original numbers.
LC_ALL=C "$J" pipe cat -n src/main.rs :: sed -n 40,60p

# Count lines containing the literal text "fn ".
LC_ALL=C "$J" pipe grep -aF 'fn ' src/main.rs :: wc -l

# Collect the working directory, file size, first five lines and line count.
LC_ALL=C "$J" batch pwd -P ::: stat -f '%N %z' src/main.rs \
  ::: head -n 5 src/main.rs ::: wc -l src/main.rs > target/summary.txt
```

Use **`::`** between [pipeline stages](#pipeline-grammar) and **`:::`** between [batch commands](#batch-short-reads). A batch joins stdout in order and stops at the first nonzero status. A search with no matches can therefore skip later checks. Use separate calls when every check must run.

Redirect or capture stdout for standalone Rust commands and batches. Keep your usual locale for language-sensitive matching.

### Deduplicate a path list

Suppose a build reports `src/main.rs`, `src/lib.rs` and `src/main.rs` again. Keep the log order when investigating failures. Sort the names when comparing inventories across builds.

```sh
J=./target/release/jutils
printf '%s\n' src/main.rs src/lib.rs src/main.rs > target/paths.txt

# First appearance, main.rs then lib.rs
LC_ALL=C "$J" awk '!seen[$0]++' target/paths.txt > target/first-seen.txt

# Byte order, lib.rs then main.rs
LC_ALL=C "$J" sort -u target/paths.txt > target/sorted.txt
```

Both commands handle nonadjacent duplicates. Use them for **one path per line**. If a filename can contain a newline, keep the NUL separators from `find -print0` and use a NUL-aware consumer.

## Compatibility

**Standalone commands fall back to the macOS utility** when JUtils cannot handle the requested form. This includes most nonliteral regular expressions, complex programs and most terminal formatting. Delegation adds startup time. For GNU behavior, `jutils --gnu sort ...` runs `gsort` from PATH. The prefix applies to BSD utilities. `jutils rg` uses ripgrep on PATH for fallback and has no GNU mode. A missing executable returns 127.

The Rust paths below normally expect one regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset. Text, path and directory operations require `LC_ALL=C` or `LC_ALL=POSIX`. Byte copies, `cat -n`, `head`, `tail` and `wc` counts that omit words also work without that override.

| Command form | What runs in Rust |
| --- | --- |
| `pwd`, `pwd -P`, `pwd -L` | Physical directory. Logical forms delegate when `PWD` differs. |
| `basename PATH [SUFFIX]`, `dirname PATH...` | Also `basename -a PATH...` and `basename -s SUFFIX PATH...`. Use nonempty paths shorter than the system path limit. |
| `realpath PATH`, `readlink [-n] PATH` | Resolve one existing path where macOS provides realpath, or read a symlink target without resolving it. |
| `stat -f FORMAT PATH...` | Inspect the link itself. Use `%z`, `%m`, `%i`, `%N`, `%N %z` or `%N %z %m`. |
| `rg -nF TEXT FILE` | One explicit text file, ASCII literal up to 128 bytes. Also `-Fn`, `-F`, separate flags and simple literals with or without `-n`. Use a batch or redirect stdout to a regular file. Standalone pipes, binary files, BOMs, recursion and configured searches delegate to ripgrep. A leading `--no-config` disables configuration. |
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. Use `-F`, `-Fn` or `-nF` on bounded text or for sparse output. `-Fc` and `-cF` stream counts. |
| `grep -c '^' FILE` | Stream record counts. Also `-c '$'` and `-c ''`. An empty input prints zero with status 1. |
| `grep -c '^$' FILE` | Count empty lines. Use `-c '.'` or `-c '^.'` for nonempty lines. `-vc` and `-cv` invert these three patterns. A zero count returns 1. |
| `grep -c '^error' FILE` | Match a literal at the start, end (`error$`) or on its own (`^error$`). Also plain `grep` and `-n`. `-F` treats the anchors as literal characters. |
| `grep -Fx TEXT FILE` | Match an entire literal line. Also `-xF`, `-Fxc`, `-Fcx`, `-Fxn`, `-Fnx`. Use `-x`, `-nx`, `-xn`, `-xc` or `-cx` for a simple literal with optional anchors. |
| `grep TEXT FILE` | Also `-n` and `-c`. Invert the match with `-v`, `-vn`, `-nv`, `-vc`, `-cv`, `-vF` or `-Fv`. A nonempty literal can contain ASCII letters, digits, spaces, underscores and hyphens, with no leading hyphen. For literals of at most 64 bytes, use `-i`, `-in`, `-ni`, `-ic` or `-ci` for ASCII case-insensitive matching. Count forms stream. Inverted output requires bounded input. Other forms can also stream larger files when results fit the output limit. |
| `cut -d : -f 2 FILE` | One non-LF byte delimiter, one field from 1 through 2048. Also `-d: -f2`, `-f 2` and `-f2` (default tab). |
| `cut -b 8-19 FILE` | One byte, bounded range or suffix (`8`, `8-19`, `8-`). Positions 1 through 2048. Also attached flags and `-c` in the C or POSIX locale. |
| `head FILE`, `tail FILE` | Default 10 lines. Use `-n N` for lines or `-c N` for bytes with positive decimal counts. Tail delegates leading zeros because BSD interprets them as octal. |
| `cat [-n] FILE` | Byte copy or BSD line numbering, including blank lines |
| `nl FILE`, `nl -ba FILE` | Number nonempty lines or all lines on bounded text. Also `-b a`. Files containing `\:` use native page handling. |
| `sed -n '$p' FILE` | Print the final record with its original line ending. Empty input produces no output. |
| `sed -n '/^error/=' FILE` | Print the line number of each match, starting at 1. |
| `sed -n '/^error/p' FILE` | Filter records with the same ASCII literals and optional anchors as the awk filters. Preserve a missing final newline. |
| `sed -n '$=' FILE` | Stream the total record count. No output on empty input. |
| `sed -n 30,100p FILE` | One positive line number (`30p`) or an inclusive ascending range. Reads to EOF to catch errors. |
| `sed 's/old/new/g' FILE` | Global literal substitution on bounded text. ASCII letters, digits, spaces, underscores and hyphens. Search length 1–128 bytes, replacement may be empty. |
| `ls [DIR]` | One name per line in byte order. `-A` includes hidden names and `-a` adds `.` and `..`. Either can combine with `-1`. Root defaults to `-A`. No color or block size overrides. |
| `find DIR [-maxdepth N] [-name PATTERN] [-type KIND] [-print]` | Physical walk, including hidden names. Use a positive depth, `f`, `d` or `l` and either order of name and type. Names allow ASCII letters, digits, spaces, `._+-` and an optional leading `*`. Use `-print0` for NUL separators. |
| `wc -l FILE` | Also `-c`, `-lc`, `-cl` and `wc -l < FILE`. In the C or POSIX locale, `wc FILE` and `wc -w FILE` also count words. |
| `sort FILE`, `sort -r FILE`, `sort -u FILE` | Bytewise order on bounded text up to 1,000,000 LF bytes. `-u` also handles larger sets with repeated lines under the limits below. |
| `uniq [-c] FILE` | Adjacent equal lines in bounded text |
| `tr : , < FILE` | Single literal byte to byte, or the exact ASCII pairs `a-z A-Z` and `A-Z a-z`, with regular stdin. |
| `tr -d '\r' < FILE` | Delete one literal byte or `\r`, `\n`, `\t` or `\000` from regular stdin. Ranges and character classes use native tr. |
| `awk 'NR>=20 && NR<=40' FILE` | Extract an inclusive range. Also `NR==20,NR==40`, `NR==20` and `NR<=40`. Use positive, ascending decimal numbers without leading zeros. Optionally append `{print}`, `{print $0}` or a single field as below. |
| `awk 'END {print $0}' FILE` | Print the last record followed by a newline, including on empty input. Also `END {print}`. |
| `awk '{n+=NF} END {print n+0}' FILE` | Sum fields with the default space, tab and newline delimiters. Empty input prints zero. Also `{ n += NF } END { print n + 0 }`. |
| `awk 'length($0)>120 {print NR}' FILE` | Select records longer than a byte limit. Also `length>120`. Use 0 or a positive decimal without leading zeros, up to 2,147,483,647. Supports the same actions and separators as literal filters. |
| `awk '{if(length>max)max=length} END {print max+0}' FILE` | Maximum record length in bytes. Counts CR and excludes LF. Empty input prints zero. |
| `awk '{n+=length($0)} END {print n+0}' FILE` | Total bytes across records, excluding LF. Empty input prints zero. |
| `awk 'END {print NR}' FILE` | Stream record counts. Also `END{print NR}` and `END { print NR }`. Empty input prints zero. |
| `awk '$1 == "error" {print $2}' FILE` | Compare one field (1–99) with an ASCII string that starts with a letter and contains up to 128 letters, digits, spaces, underscores or hyphens. Accepts the same actions and separators as the literal filters. |
| `awk '/error/ {print NR}' FILE` | Print each matching line number. Use `{print NR ":" $0}` to include the matching record. |
| `awk '/error/' FILE` | Match 1–128 ASCII letters, digits, spaces, underscores or hyphens with optional `^` and `$` anchors. Print records by default, with `{print}` or with `{print $0}`. Also supports a single field such as `/error/ {print $2}` and the field separators below. |
| `awk '/error/ {n++} END {print n+0}' FILE` | Count matching records once each. With no matches, print zero and exit successfully. |
| `awk '!seen[$0]++' FILE` | Emit each distinct record once in first-seen order. |
| `awk '{print $1}' FILE` | Exact field-print form for fields 1 through 99 on bounded text. Default whitespace or a single explicit `-F` separator from colon, comma, semicolon, vertical bar, slash or equals. Both `-F:` and `-F :` work. |

**Bounded text** means at most 32 MiB with no NUL bytes. These commands can buffer the whole input per process to decide whether to delegate before emitting output. Sort also allocates a line index. Single-directory listings accept up to 65,536 selected names. Recursive walks buffer up to 32 MiB of output and descend up to 64 directory levels. They discard pending results on unsupported entries or filesystem errors before standalone fallback. Non-UTF-8 arguments and special inputs generally use native tools.

**Streaming counts** in `grep`, `sed` and `awk` accept files larger than 32 MiB. They wait for EOF before printing. Standalone commands delegate on a NUL byte or a record over 32 MiB including its newline. The limit of 2,147,483,647 applies to matches for literal searches and input records for line counters. Field and byte totals delegate above 2⁵³. Explicit `grep -aF` variants treat binary data as text and skip these limits.

**Filtered awk and sed output** uses the same record checks and delays writes until EOF. The same applies to non-inverted grep output on files larger than 32 MiB. Up to 32 MiB of results can be returned, with a limit of 2,147,483,647 input records for numbered results. Numeric awk ranges buffer only the selected records, up to 32 MiB. This keeps native fallback possible even if binary data appears late in a file.

**Deduplication** with `awk '!seen[$0]++'` or large `sort -u` streams complete records, retaining at most 262,144 distinct lines and 16 MiB of key bytes. Each record must fit within 32 MiB and contain no NUL. Larger sets delegate when invoked separately.

### Batch short reads

In `batch`, each command opens its named input afresh and shares one output buffer. JUtils concatenates the results byte for byte without adding separators. A nonzero status stops the batch, like shell `&&`. For example, a grep with no matches returns 1. Earlier output stays visible. Commands that read stdin advance the same stream.

Batch accepts UTF-8 arguments, the Rust forms above, and the `pipe` grammar below. An empty stage, an unsupported standalone form, or an unavailable input for that form stops the batch with status 2. Use separate invocations for Git, GNU tools, broader BSD flags or operations that require separate approvals.

### Pipeline grammar

```sh
LC_ALL=C jutils pipe grep -aF needle code :: wc -l
LC_ALL=C jutils pipe cat code :: grep -aF needle
LC_ALL=C jutils pipe cat code :: grep -aF needle :: wc -l
LC_ALL=C jutils pipe nl -ba code :: sed -n 40,60p
LC_ALL=C jutils pipe cat -n code :: sed -n 40p
```

JUtils reads literal arguments without evaluating a shell. For supported regular files, it scans once. A search with no matches returns 1 on its own. A final count prints a BSD-formatted zero and returns 0.

For numbered excerpts, request one positive decimal line or an ascending inclusive range without leading zeros. JUtils counts newlines in blocks, copies only the requested lines and formats their original numbers. It still reads to EOF. Binary data, records or selections over 32 MiB and possible `nl` page delimiters use native stages.

For the shapes above, other locales, missing inputs and special files use native stages and the final stage’s status. Invalid shapes return 2. Keep ordinary shell pipelines for `pipefail`, per-stage statuses, option-like operands or other stages. Fused paths report midstream I/O failures directly, so their diagnostics or status can differ from a shell pipeline.

### Git and agents

The [JUtils skill](.agents/skills/jutils/SKILL.md) helps Codex and Claude Code inspect directories, extract numbered source and batch compatible reads. See the [command guide](docs/agent-commands.md) for common tasks. Use [JBash](https://github.com/JudeMurphy/JBash#agent-skill) for shell control flow and [JTerm](https://github.com/JudeMurphy/JTerm#agent-skill) for a visible session. Both agents share the same skill in this checkout.

| Agent | Example prompt |
| --- | --- |
| Claude Code | `/jutils Count lines containing "fn " in src/main.rs and show the first five lines.` |
| Codex | `$jutils Count lines containing "fn " in src/main.rs and show the first five lines.` |

To adopt JUtils in another project, make the trusted binary available to the agent. Copy the [skill folder](.agents/skills/jutils) to `.claude/skills/jutils` for Claude Code or `.agents/skills/jutils` for Codex. For both, keep the Codex folder and the relative symlink `.claude/skills/jutils` → `../../.agents/skills/jutils` used here. Copying the link alone leaves it without a target. Remove the project skill entries to opt out.

#### Git routing

| Invocation | Git executable |
| --- | --- |
| `jutils git ...` | Git from PATH with the original arguments |
| `jutils apple-git ...` | Xcode Git for `status`, `diff`, `log`, `show`, `grep`, `cat-file`, `rev-parse`, `ls-files`, `ls-tree` or `blame`, optionally after `-C PATH` or `--no-pager` |
| `jutils apple-git ...` with other global options, mutations, other commands, missing Xcode Git or `DEVELOPER_DIR` set | `/usr/bin/git` |

Use `apple-git` only when `xcrun --find git` returns `/Applications/Xcode.app/Contents/Developer/usr/bin/git` and the agent permits it. See the [Git benchmarks](#git-throughput) for the cost of each route. Git handles history, filters, attributes, hooks, repository discovery, index updates and errors.

1. **Claude Code and Codex** — Request the exact executable and arguments in the project session. Preserve approval rules for every underlying operation. A blanket allow rule would also permit delegated Git mutations and awk programs.
2. **JBash** — From this checkout, run `jbash -c 'LC_ALL=C ./target/release/jutils wc -l src/main.rs'`.
3. **RTK** — Run `LC_ALL=C rtk run ./target/release/jutils grep -aF name Cargo.toml`. Call JUtils directly when comparing exact bytes.
4. **Rollback** — Remove your own JUtils copy and any opt-in project instructions. System binaries, PATH and global agent settings remain untouched.

<details>
<summary><strong>How the Rust paths handle data</strong></summary>

Streaming normally uses 128 KiB blocks. For `head`, `tail` and numeric `sed` ranges, short reads through line 128 or from the last 128 lines use 8 KiB windows. [memchr](https://docs.rs/memchr/) selects supported SIMD implementations for byte and substring searches, including runtime AVX2 detection on Intel, baseline NEON on Apple Silicon and portable fallbacks. Search and cut retain a split record across reads, so memory can grow with the longest line.

Literal substitution scans for non-overlapping matches across the file and copies the gaps directly to the output buffer. Delimited `awk` and `cut` share a byte scanner but handle missing fields differently. For adjacent duplicates, `uniq` and `sort` compare progressively larger groups of identical records, then narrow down where each run ends. For `cat -n` and `nl`, JUtils initializes a decimal counter once and advances the digits in place. Most lines need only the final digit to change.

For `sort -u` and `awk '!seen[$0]++'`, JUtils looks for a repeating group of whole lines. Before skipping any copies, it checks the entire overlapping byte range, including the last line. If a single byte differs, it processes the full input span. For large blocks of interleaved names, a 2,048-slot table uses the last eight bytes to locate a candidate. Only a full byte match can skip a lookup. The table expires at the end of the block. The streaming deduplicator keeps one copy of each distinct key and preserves first appearance for awk and byte order for sort.

On macOS, `ls` and `find` read directory entries in libc’s buffered order and pack file names into one allocation that grows with the listing. `ls` sorts offsets into that buffer. `find` checks the file type on each entry. Recursive searches open child directories relative to the parent descriptor without following symlinks. An unknown type during recursion triggers standalone fallback.

For sparse matches, `awk` searches for the requested text before splitting any fields. It checks the specified field only in candidate rows and copies the requested result directly. Line numbering counts newlines across each skipped region.

To locate lines longer than a limit, `awk` searches backward for the last newline within that limit. Every record up to that newline fits, so one search can skip several records. The maximum-length scan raises the limit as it encounters longer lines. Byte totals subtract the block’s newline count from its size.

For deep ranges, `head`, `tail`, `sed` and `awk` count newlines in whole blocks and locate individual line breaks at the boundaries. Once an `awk` range is complete, the scanner still checks the rest of the file for binary data, oversized records and read errors. When neighboring lines frequently match in a sample, `sort` sorts repeated runs together and emits every original copy.

To count empty lines, JUtils checks adjacent newline bytes in groups of 16 with NEON or SSE2. It carries the final byte across reads and counts an initial newline as an empty line.

Word counting tracks the whitespace boundary between blocks and counts newlines in the same pass. The `awk` field counter uses the same scanner with its narrower set of separators. It uses NEON on ARM64, SSE2 on x86_64 and a scalar loop for remaining bytes.

For anchored literals, `grep`, `sed` and `awk` find candidate rows with a substring search and check the requested boundaries. Inverted grep copies consecutive nonmatching lines together. The numbered form visits each output line. Numbered output in `grep`, `cat` and `uniq` shares one decimal formatter. It preserves BSD spacing as counts grow past the minimum field width. For case-insensitive literals of 2–64 bytes, NEON or SSE2 checks the first and last bytes of 16 possible starts together. JUtils verifies the whole candidate with ASCII case folding. A scalar path handles the remaining starts.

Single-byte `tr` translates 64 bytes at a time and handles the remainder byte by byte. The M4 build uses four 16-byte NEON selections per group. Each Rust invocation uses one worker. Delegated tools control their own parallelism.

</details>

## Measurements

**M4 MacBook Air** · 10 cores · 24 GiB · macOS 26.6.2 (25G83) · December 25, 2026

<!-- headline -->

On an M4 MacBook Air, JUtils ran **47.2 nine-command workflows per second** at one job and **246.4** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.62× at one job** and **3.61× at 30 jobs**. [See the workloads](#agent-workflows) or [compare traversal commands](#repository-traversal).

<!-- end headline -->

The [universal binary](bench/m4-SHA256SUMS) ran natively on Apple Silicon. The bars measure `awk 'END {print NR}'` on 1.75 MiB of generated source. The panels compare numbered excerpts from 112 MiB of source. Each command selects lines 1,900,000 through 1,900,020 using `cat -n` or `nl -ba` followed by `sed -n`. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk. At 1 job, 3.71× GNU awk and 19.71× macOS awk. At 8 jobs, 3.49× GNU awk and 17.11× macOS awk. At 16 jobs, 3.12× GNU awk and 18.06× macOS awk. At 30 jobs, 3.84× GNU awk and 19.51× macOS awk. 21 numbered lines in 112 MiB at one job, 88.9 files per second, 18.56× GNU cat + sed and 335.36× macOS cat + sed. 21 numbered lines in 112 MiB at one job, 73.7 files per second, 27.18× GNU nl + sed and 24.68× macOS nl + sed.](bench/counts.svg)

<!-- results -->

### Agent workflows

The [workflow benchmark](bench/m4-tools.csv) measures how much batching saves on file reads and how that changes when Git runs alongside them. It models an existing checkout with one tracked edit and three untracked files. In the [freshly created checkout](bench/m4-git-created.csv), `git status` took longer for every Git variant. At 30 jobs the full workflow reached **94.0 runs/s** with JUtils and **51.7 runs/s** with macOS utilities and Apple Git, a **1.82×** speedup.

Each file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The first two rate columns cover these seven operations. The remaining rates include the two Git reads, which JUtils runs through `apple-git`. Rates are completed workflows per second. The last column shows p95 latency for all nine operations.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 20.1 | 460.0 | 13.1 | 15.2 | 47.2 | 3.62× | 23.5 ms |
| 8 | 98.0 | 2,052.6 | 61.8 | 75.6 | 227.4 | 3.68× | 38.4 ms |
| 16 | 106.6 | 2,306.5 | 66.8 | 80.6 | 245.8 | 3.68× | 87.5 ms |
| 30 | 111.8 | 2,342.4 | 68.2 | 84.5 | 246.4 | 3.61× | 192.8 ms |

### Path checks in one process

Each run calls `pwd -P`, `realpath`, `readlink`, `stat`, `dirname` and `basename` in order. JUtils runs one batch. The other columns use six separate executables, including external `pwd`. For a single working-directory check, use the shell builtin. Rates are completed sets per second and p95 is in milliseconds.

| Jobs | JUtils | BSD | GNU | uutils | vs best | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 706.2 | 175.3 | 137.4 | 47.0 | 4.03× | 1.49 ms |
| 8 | 3,153.0 | 801.9 | 662.3 | 246.2 | 3.93× | 3.39 ms |
| 16 | 3,626.4 | 971.7 | 802.1 | 286.1 | 3.73× | 5.79 ms |
| 30 | 3,940.4 | 965.3 | 789.4 | 276.5 | 4.08× | 10.19 ms |

### Repository traversal

One job, in operations per second. The first six rows are the individual checks in the batch above. `code.link` points to `code` (1.75 MiB). GNU and uutils use `stat -c %s` for the same byte count. For single path checks, macOS frequently wins on launch time.

The [directory benchmarks](bench/m4-discovery.csv) use a small tree of 512 files and a larger one with 16,384 files across 16 workspaces and 128 crates. The larger tree contains 4,096 Rust files and 128 manifests. **Search** uses single-threaded fd with hidden entries, no ignore rules and case-sensitive filename filters. It uses ripgrep for the numbered literal search on `logs` (112 MiB), with configuration, color, headings and filename prefixes disabled. That row compares one explicit JUtils batch stage with ripgrep and BSD and GNU grep. The last two rows compare fused excerpts with two-process pipelines using the same flags and full input. All results are checked before timing.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `pwd -P` | 739.8 | 1,058.6 | 822.5 | 291.5 | — | 0.70× |
| `realpath code.link` | 722.0 | 1,089.4 | 831.4 | 287.1 | — | 0.66× |
| `readlink code.link` | 741.6 | 1,023.4 | 829.1 | 287.1 | — | 0.72× |
| `stat -f %z code` | 725.5 | 979.2 | 755.5 | 266.9 | — | 0.74× |
| `dirname tree/file123.rs` | 735.7 | 1,097.6 | 842.7 | 292.1 | — | 0.67× |
| `basename -s .rs tree/file123.rs` | 738.4 | 1,092.5 | 836.7 | 291.2 | — | 0.68× |
| `ls -a tree` | 592.9 | 622.0 | 575.5 | 217.9 | — | 0.95× |
| `nl -ba code` | 472.5 | 149.9 | 135.8 | 197.6 | — | 2.39× |
| `batch rg -nF needle logs` | 68.1 | 1.978 | 19.3 | — | 58.6 | 1.16× |
| `find tree -type f -name '*.rs'` | 577.9 | 627.5 | 565.1 | — | 213.7 | 0.92× |
| `find project -name '*.rs' -type f` | 137.4 | 53.2 | 103.3 | — | 71.8 | 1.33× |
| `find project -type f -name Cargo.toml` | 141.8 | 60.0 | 109.8 | — | 77.5 | 1.29× |
| `pipe cat -n logs :: sed -n 1900000,1900020p` | 88.9 | 0.265 | 4.788 | — | — | 18.56× |
| `pipe nl -ba logs :: sed -n 1900000,1900020p` | 73.7 | 2.985 | 2.710 | — | — | 24.68× |

### Pipeline throughput

The runner compares `cat code | grep -aF needle | wc -l` with `jutils pipe cat code :: grep -aF needle :: wc -l` on the same 1.75 MiB file. Both return the same count. JUtils handles all three stages in one process. The p95 columns show the time to finish one pipeline.

| Jobs | BSD runs/s | JUtils runs/s | vs BSD | BSD p95 | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 100.8 | 685.2 | 6.80× | 14.82 ms | 1.60 ms |
| 8 | 435.2 | 3,104.7 | 7.13× | 22.01 ms | 2.91 ms |
| 16 | 486.5 | 3,585.7 | 7.37× | 48.01 ms | 5.99 ms |
| 30 | 485.6 | 3,755.6 | 7.73× | 99.53 ms | 11.40 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 712.7 | 112.6 | 709.0 | — | 371.6 | 1.01× |
| `cut -d : -f 2 code` | 584.7 | 43.8 | 402.1 | 244.7 | — | 1.45× |
| `head -n 100 code` | 730.7 | 1,068.1 | 811.9 | 285.2 | — | 0.68× |
| `tail -n 100 code` | 728.8 | 1,038.7 | 791.1 | 289.1 | — | 0.70× |
| `cat code` | 688.3 | 993.0 | 780.7 | 275.0 | — | 0.69× |
| `sed -n 30,100p code` | 689.4 | 289.6 | 311.2 | — | — | 2.22× |
| `ls -1 tree` | 656.7 | 727.8 | 645.0 | 256.1 | — | 0.90× |
| `find tree -maxdepth 1 -type f -print` | 658.0 | 777.5 | 639.6 | — | 256.6 | 0.85× |
| `wc -l lines` | 515.9 | 111.7 | — | — | — | 4.62× |
| `sort code` | 321.4 | 111.1 | 127.3 | 150.5 | — | 2.14× |
| `uniq code` | 546.6 | 254.9 | 260.1 | 232.4 | — | 2.10× |
| `tr : , < code` | 669.5 | 19.5 | 412.6 | 282.7 | — | 1.62× |
| `awk '{print $1}' code` | 545.6 | 32.4 | 108.6 | — | — | 5.02× |

### Filtering and deduplication

Files per second at one job. The filter scans 112 MiB of source (`logs`), with 16,640 matching records out of 2,097,152. The line numbering tests print all 524,288 lines in 28 MiB of source (`large`). The runner checks output against macOS before timing and drains stdout during timing.

Each list has 1.2 million paths and 512 distinct names. The [fixture generator](bench/plans.rs) groups consecutive copies in runs of 256 in `paths`. In `cycling`, it repeats the same 512 names in a fixed order. In `shuffled`, it redistributes the exact same entries with a seeded shuffle. Compare the cycling and shuffled rows for each tool to see how input order affects throughput.

The [first-seen example](#deduplicate-a-path-list) streams the list with awk. On these inputs `sort -u` reads the whole file into memory. The final column shows JUtils peak resident memory across [ten runs](bench/m4-selectors.csv).

| Command | JUtils | BSD | GNU | uutils | vs best | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '/needle/' logs` | 81.4 | 0.446 | 6.295 | — | 12.93× | 2.70 |
| `awk '/needle/ {print $2}' logs` | 82.2 | 0.427 | 6.283 | — | 13.08× | 2.09 |
| `awk '/needle/ {n++} END {print n+0}' logs` | 81.6 | 0.434 | 6.388 | — | 12.78× | 1.73 |
| `awk '!seen[$0]++' paths` | 277.7 | 2.313 | 10.7 | — | 26.00× | 1.92 |
| `sort -u paths` | 155.4 | 7.751 | 26.1 | 34.6 | 4.50× | 22.30 |
| `sort -u cycling` | 212.7 | 3.742 | 18.2 | 16.8 | 11.66× | 22.05 |
| `awk '!seen[$0]++' cycling` | 206.9 | 2.130 | 8.596 | — | 24.07× | 1.92 |
| `sort -u shuffled` | 48.3 | 4.520 | 14.3 | 13.6 | 3.39× | 22.31 |
| `awk '!seen[$0]++' shuffled` | 55.8 | 2.235 | 8.199 | — | 6.81× | 1.92 |
| `cat -n large` | 86.7 | 1.301 | 35.7 | 61.5 | 1.41× | 1.78 |
| `nl -ba large` | 65.2 | 11.8 | 10.1 | 38.4 | 1.70× | 29.75 |
| `uniq -c paths` | 211.6 | 16.4 | — | — | 12.92× | 22.06 |

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` and `logs` files repeat that source to reach 28 MiB and 112 MiB. The `lines` and `dense-log` stress tests contain 10,000,000 and 41,943,040 empty lines respectively.

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 662.8 | 33.6 | 178.6 | — | 3.71× |
| `sed -n '$=' code` | 679.7 | 208.3 | 265.3 | — | 2.56× |
| `grep -c '^' code` | 671.7 | 362.4 | 472.3 | 289.8 | 1.42× |
| `awk 'END {print NR}' lines` | 454.0 | 2.055 | 6.513 | — | 69.71× |
| `sed -n '$=' lines` | 465.3 | 1.005 | 4.066 | — | 114.45× |
| `grep -c '^' lines` | 467.4 | 2.751 | 6.300 | 6.740 | 69.35× |
| `grep -i NeEDLe code` | 615.7 | 32.9 | 482.6 | 320.5 | 1.28× |
| `grep -ic NeEDLe large` | 207.5 | 2.389 | 100.5 | 131.4 | 1.58× |
| `awk 'END {print NR}' logs` | 87.7 | 0.549 | 11.4 | — | 7.71× |
| `sed -n '$=' logs` | 88.6 | 4.104 | 6.174 | — | 14.36× |
| `grep -Fc needle logs` | 82.9 | 2.024 | 28.1 | 71.2 | 1.16× |
| `grep -c '^$' lines` | 427.2 | 2.778 | 6.452 | 6.876 | 62.13× |
| `sed -n '$=' dense-log` | 197.8 | 0.229 | 0.949 | — | 208.47× |

### Record excerpts and anchors

Files per second at one job. The 112 MiB log has 2,097,152 records. The 28 MiB file (`large`) repeats the source fixture 16 times. The final-line test uses 10 million blank lines (`lines`). All variants read through EOF.

| Command | JUtils | BSD | GNU | ripgrep | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'NR>=1900000 && NR<=1900020' logs` | 90.2 | 0.508 | 7.006 | — | 12.88× |
| `awk 'NR==30000 {print $2}' code` | 670.8 | 33.5 | 159.8 | — | 4.20× |
| `awk '{n+=NF} END {print n+0}' large` | 246.9 | 2.206 | 14.9 | — | 16.57× |
| `awk 'END {print $0}' large` | 305.7 | 2.176 | 39.0 | — | 7.85× |
| `sed -n '$p' lines` | 502.5 | 0.976 | 4.061 | — | 123.74× |
| `sed -n '/^needle/p' large` | 249.8 | 9.934 | 21.9 | — | 11.41× |
| `grep -c '^needle' logs` | 83.8 | 3.708 | 32.6 | 71.3 | 1.18× |

### Field lookups and line numbers

Operations per second at one job. Input sizes are 112 MiB for `logs`, 28 MiB for `large`, 1.2 million entries for `paths` and 8,192 files for the directory `wide`. The search column compares against ripgrep for grep and fd for find. The runner drains stdout for every variant.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '$1 == "needle" {print $2}' logs` | 81.3 | 0.535 | 4.772 | — | — | 17.04× |
| `awk '$1 == "needle" {n++} END {print n+0}' large` | 212.0 | 2.169 | 17.3 | — | — | 12.26× |
| `awk '/needle/ {print NR}' large` | 195.2 | 1.774 | 22.1 | — | — | 8.85× |
| `sed -n '/^needle/=' large` | 207.6 | 9.696 | 21.6 | — | — | 9.61× |
| `grep -n needle logs` | 69.0 | 1.906 | 19.0 | — | 58.1 | 1.19× |
| `grep -Fxc src/module_7.rs paths` | 279.7 | 3.450 | 150.1 | — | 177.1 | 1.58× |
| `ls -1A wide` | 264.7 | 122.8 | 185.7 | 118.7 | — | 1.43× |
| `find wide -maxdepth 1 -type f -print` | 284.4 | 153.0 | 229.6 | — | 119.8 | 1.24× |

### Record lengths

Files per second at one job. The `diagnostics` fixture contains 1,048,576 generated rows, including empty lines, UTF-8 messages and 4,096 lines over 120 bytes. The last three rows repeat the byte total on the standard 1.75 MiB, 28 MiB and 112 MiB source files to show how startup affects throughput. All variants read to EOF. The runner checks each answer against macOS awk and drains stdout during timing.

| Command | JUtils | BSD | GNU | vs best |
| --- | ---: | ---: | ---: | ---: |
| `awk 'length($0)>120 {print NR}' diagnostics` | 186.0 | 2.412 | 11.9 | 15.60× |
| `awk 'length>120 {n++} END {print n+0}' diagnostics` | 196.1 | 2.428 | 11.7 | 16.76× |
| `awk '{if(length>max)max=length} END {print max+0}' diagnostics` | 250.3 | 2.361 | 11.6 | 21.49× |
| `awk '{n+=length($0)} END {print n+0}' diagnostics` | 262.2 | 2.365 | 13.0 | 20.22× |
| `awk '{n+=length($0)} END {print n+0}' code` | 629.8 | 33.7 | 137.0 | 4.60× |
| `awk '{n+=length($0)} END {print n+0}' large` | 239.0 | 2.144 | 20.6 | 11.60× |
| `awk '{n+=length($0)} END {print n+0}' logs` | 85.6 | 0.534 | 5.658 | 15.13× |

### Git throughput

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac. Both wrappers add launch overhead. Direct Xcode Git beat the `apple-git` wrapper on all ten single-job reads. If the project already uses the intended Git executable, call it directly.

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 99.1 | 231.8 | 168.3 | 202.0 | 150.7 |
| `diff -- code` | 61.7 | 95.3 | 83.9 | 105.4 | 89.1 |
| `log -1 --format=%s` | 110.6 | 280.2 | 197.5 | 241.1 | 174.0 |
| `show HEAD:code` | 100.5 | 226.9 | 168.7 | 202.4 | 151.1 |
| `grep -F needle -- code` | 93.0 | 197.9 | 153.3 | 196.8 | 149.5 |
| `cat-file -p HEAD:code` | 101.5 | 230.1 | 171.9 | 207.0 | 152.5 |
| `-C tree rev-parse --show-toplevel` | 117.8 | 328.3 | 225.3 | 286.3 | 194.8 |
| `-C tree ls-files` | 116.0 | 317.1 | 215.6 | 273.8 | 191.5 |
| `--no-pager ls-tree --name-only HEAD` | 110.7 | 283.6 | 201.8 | 243.6 | 174.7 |
| `blame -L 1,20 HEAD -- code` | 93.6 | 198.4 | 155.2 | 178.8 | 140.0 |

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 134.654 | 7.025 | 0.833 | 1.228 | 482.9 | 472.1 |
| 8 | 134.924 | 7.357 | 1.361 | 1.879 | 1,881.9 | 1,860.3 |
| 16 | 139.559 | 7.805 | 2.624 | 3.439 | 1,938.4 | 1,909.1 |
| 30 | 141.338 | 6.827 | 4.244 | 5.618 | 1,916.7 | 1,891.9 |

<!-- end results -->

[Tools and workflows](bench/m4-tools.csv) · [Path checks](bench/m4-navigation.csv) · [Recursive discovery](bench/m4-discovery.csv) · [Numbered output](bench/m4-numbered.csv) · [Counts and excerpts](bench/m4-counts.csv) · [Filters and paths](bench/m4-selectors.csv) · [Record excerpts](bench/m4-excerpts.csv) · [Lookups](bench/m4-lookups.csv) · [Record lengths](bench/m4-lengths.csv) · [Byte totals by size](bench/m4-length-scale.csv) · [Directories](bench/m4-directories.csv) · [Stress tests](bench/m4-dense.csv) · [Streaming counts](bench/m4-stream.csv) · [Startup](bench/m4-counts-startup.csv)

## How to reproduce

Build the [universal binary](#build-and-use), then run these commands from the project root. The Rust driver generates fixtures, checks results and times commands in one process. Use `--only` to run selected cases.

```sh
cargo build --locked --release --example benchmark
bench=target/release/examples/benchmark
export JUTILS="$PWD/dist/jutils"
"$bench" --out target/m4-tools.csv
"$bench" --traversal --out target/m4-navigation.csv \
  --only pwd realpath readlink stat dirname basename nl inspect
"$bench" --traversal --jobs 1 --batches 5 --rounds 2 --out target/m4-discovery.csv \
  --only find-small find-source find-manifest ls-all
"$bench" --traversal --jobs 1 --batches 5 --rounds 1 --out target/m4-numbered.csv \
  --only rg cat-window nl-window
"$bench" --counters --out target/m4-counts.csv \
  --only awk-code sed-code grep-code fold-code head-batch tail-batch
"$bench" --counters --out target/m4-dense.csv \
  --only awk-lines sed-lines grep-lines fold-large --jobs 1 --batches 1
"$bench" --counters --jobs 1 --batches 1 --out target/m4-stream.csv \
  --only awk-logs sed-logs grep-logs blank-lines sed-dense-log
"$bench" --selectors --jobs 1 --batches 5 --rounds 2 --out target/m4-selectors.csv
"$bench" --excerpts --jobs 1 --batches 1 --out target/m4-excerpts.csv
"$bench" --lookups --jobs 1 --batches 10 --rounds 1 --out target/m4-lookups.csv \
  --only awk-key awk-key-count awk-locations sed-locations grep-locations grep-whole
"$bench" --lookups --jobs 1 --batches 10 --out target/m4-directories.csv --only ls-wide find-wide
"$bench" --lengths --jobs 1 --batches 10 --rounds 1 --out target/m4-lengths.csv \
  --only awk-long awk-long-count awk-max awk-bytes
"$bench" --lengths --jobs 1 --batches 10 --rounds 1 --out target/m4-length-scale.csv \
  --only awk-bytes-code awk-bytes-large awk-bytes-logs
"$bench" --startup --out target/m4-counts-startup.csv
```

For a benchmark refresh, replace the fourteen report CSVs in `bench/` together, update machine details and binary hashes, then run `target/release/examples/benchmark --report`. The [report generator](bench/report.rs) updates the opening comparisons, workflow summary, chart and tables under [Measurements](#measurements). `cargo test --locked --example benchmark` checks them against the CSVs.

<details>
<summary>Inputs, timing and competitor versions</summary>

The [Rust runner](bench/main.rs) uses seeded inputs and shuffles variant order. For the `previous` rows in the selector CSV, add `--baseline "$CONTROL"` to the `--selectors` command. Set `CONTROL` to the path of the universal binary built from [8effe73](https://github.com/JudeMurphy/JUtils/commit/8effe7395d624dca3fb673cec5d381e6592e6336). Three regression checks use the same control. Their measurements stay separate from the comparison tables.

```sh
"$bench" --baseline "$CONTROL" --jobs 1 --out target/m4-controls.csv \
  --only grep cut head tail cat sed ls find wc sort uniq tr awk
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only grep --out target/m4-grep-check.csv
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only awk --out target/m4-awk-check.csv
```

[Utility controls](bench/m4-controls.csv) · [Fixed-string search check](bench/m4-grep-check.csv) · [First-field extraction check](bench/m4-awk-check.csv)

1. The [default suite](bench/plans.rs) creates a temporary Git repository with 512 files in `tree` and 16,384 pairs of generated records in `code`. Every 127th pair matches. It dates the 512 unchanged files to January 1, 2025 UTC before indexing, commits the fixture and appends one line to `code`. The untracked inputs are `empty`, `large` and `lines`. Git uses isolated configuration and disables optional locks for every variant.
2. The runner checks output, diagnostics and exit codes before timing. For `find` it compares the same pathnames with duplicates, allowing different traversal orders. GNU and uutils versions of `wc` and `uniq -c` use different count padding and are excluded.
3. The [timing harness](bench/measure.rs) starts jobs together without a shell and uses the C locale. Each variant normally runs in three batches with at least two rounds per job and ten operations per batch. The dense, streaming and excerpt CSVs use one batch of ten launches each. The lookup and both record length CSVs use ten shuffled batches of one launch. The directory CSV uses ten batches of ten launches. An explicit `--rounds` sets the launches per job in each batch. Discovery and selector cases use five shuffled batches of two launches each. Numbered excerpts use five batches of one launch. The counter, selector, excerpt, lookup, traversal and record length suites drain stdout through a pipe. Other tests use `/dev/null`, which can allow shortcuts.
4. Rates divide completed operations by total elapsed batch time. Ratios use the CSV rates before display rounding. p95 uses nearest rank. The CSVs include elapsed time, mean child CPU time and maximum single-child RSS. Small differences can reflect noise.
5. The [startup test](bench/main.rs) runs 20 pairs per concurrency, first on a fresh copy written with `F_NOCACHE` and then on the same path. This approximates a cold executable. System caches remain in place.

Git may check file contents again when a file and the index share a timestamp. The [creation-time control](bench/m4-git-created.csv) retains all `git-status` and `sequence` rows from a run without the fixed file times. To reproduce that condition, omit the `file.set_modified` call in the benchmark generator and run the default suite. Whether the timestamps coincide depends on when the run starts. JUtils leaves repository timestamps alone.

The driver finds optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or under `target/competitors/FORMULA/VERSION/bin`. The build used Xcode 26.4 and SDK 26.4. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

</details>

## Verification

Run from the checkout after building `dist/jutils` with the release script.

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --bin jutils --examples
JUTILS=dist/jutils FUZZ=125 SEED=4903 cargo test --locked --test differential --test directory
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 cargo test --locked --test differential --test directory
```

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They check adjacent newline counts against a scalar loop at every vector alignment, including short reads and dense inputs. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [directory tests](tests/directory.rs) check traversal order, hidden entries, broken links, permission errors, symlink cycles and a directory move between reads. Generated paths exercise BSD basename and dirname behavior. Numbered excerpts cover page breaks across reads and transitions past six digits. The counter tests check every decimal width up to 20 digits. Deduplication tests include paths with matching suffixes, mutations at block boundaries and partial final repetitions. The [differential suite](tests/differential.rs) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, unterminated duplicates, anchored matches, record ranges, byte lengths, field totals, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

### Check all three tools together

With a logged-in Mac desktop and trusted builds of [JTerm](https://github.com/JudeMurphy/JTerm) and [JBash](https://github.com/JudeMurphy/JBash), run this optional check from the JUtils root. Adjust the two paths for your checkouts.

```sh
JUTILS=dist/jutils JTERM_APP=../JTerm/.build/JTerm.app JBASH=../JBash/target/universal/jbash \
  cargo test --locked --test mac_suite -- --ignored
```

The [test](tests/mac_suite.rs) opens a temporary copy of JTerm with isolated startup files. It runs JBash on a real PTY, checks pathname expansion, a `case` filter, string appends, substring expansion, pattern trimming and array slicing, then verifies the exact bytes of a 16-command JUtils batch including field selection, line numbers and length filters. It leaves the original app and shell configuration in place.

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <a href="https://github.com/JudeMurphy/JBash">JBash</a> ·
  <strong>JUtils</strong>
</p>
