<h1 align="center">
  <img src="docs/images/jutils.webp" width="100%" alt="JUtils — 21 CLI tools for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#build-and-use">Get started</a> ·
  <a href="#inspect-a-checkout">Inspect a checkout</a> ·
  <a href="#git-and-agents">Agent skill</a> ·
  <a href="#compatibility">Commands</a> ·
  <a href="#measurements">Benchmarks</a> ·
  <a href="#verification">Verify</a>
</p>

**JUtils packs 21 command-line tools into one Rust binary for Intel and Apple Silicon Macs.** Use `batch` to run several file checks in one process, or `pipe` to extract a numbered excerpt without formatting every line in the file. The [agent guide](docs/agent-commands.md) covers Codex and Claude Code.

| M4 MacBook Air | JUtils | Relative throughput |
| --- | ---: | --- |
| [Number a 21-line excerpt in 112 MiB](#repository-traversal) | **89.0 files/s** | 300.73× macOS cat + sed · 17.93× GNU cat + sed |
| [Six path checks, 30 jobs](#path-checks-in-one-process) | **3,921.4 runs/s** | 3.96× macOS utilities |
| [Inspect files and Git, 30 jobs](#agent-workflows) | **251.0 runs/s** | 3.64× macOS tools and Apple Git |

The first row uses one job. The others show combined throughput across 30 jobs. For short standalone reads, [macOS head, tail and cat were faster](#utility-throughput).

## Build and use

JUtils is experimental. It runs only when you call it. It installs no hooks, changes no global settings, and keeps no background process or cached Git results.

Install rustup and Xcode or the Command Line Tools on macOS. The checkout pins [Rust 1.100.0](rust-toolchain.toml).

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo build --locked --release
./target/release/jutils --help
```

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

Literal substitution scans for non-overlapping matches across the file and copies the gaps directly to the output buffer. Delimited `awk` and `cut` share a byte scanner but handle missing fields differently. For adjacent duplicates, `uniq` and `sort` compare progressively larger groups of identical records, then narrow down where each run ends. The streaming deduplicator keeps one copy of each distinct key. `awk` uses the original insertion order and `sort -u` uses byte order.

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

On an M4 MacBook Air, JUtils ran **48.9 nine-command workflows per second** at one job and **251.0** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.68× at one job** and **3.64× at 30 jobs**. [See the workloads](#agent-workflows) or [compare traversal commands](#repository-traversal).

<!-- end headline -->

The [universal binary](bench/m4-SHA256SUMS) ran natively on Apple Silicon. The bars measure `awk 'END {print NR}'` on 1.75 MiB of generated source. The panels compare numbered excerpts from 112 MiB of source. Each command selects lines 1,900,000 through 1,900,020 using `cat -n` or `nl -ba` followed by `sed -n`. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk. At 1 job, 3.73× GNU awk and 20.71× macOS awk. At 8 jobs, 3.50× GNU awk and 17.68× macOS awk. At 16 jobs, 3.29× GNU awk and 19.26× macOS awk. At 30 jobs, 3.61× GNU awk and 18.68× macOS awk. 21 numbered lines in 112 MiB at one job, 89.0 files per second, 17.93× GNU cat + sed and 300.73× macOS cat + sed. 21 numbered lines in 112 MiB at one job, 74.1 files per second, 27.28× GNU nl + sed and 24.20× macOS nl + sed.](bench/counts.svg)

<!-- results -->

### Agent workflows

At 30 jobs, JUtils completed **20.66× as many file batches per second** as separate macOS tools. Adding Git status and diff brought the [full workflow](bench/m4-tools.csv) to **3.64× stock macOS throughput**.

Each file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The first two rate columns cover these seven operations. The remaining rates include the two Git reads, which JUtils runs through `apple-git`. Rates are completed workflows per second. The last column shows p95 latency for all nine operations.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 20.4 | 471.7 | 13.3 | 15.0 | 48.9 | 3.68× | 21.4 ms |
| 8 | 97.0 | 1,958.3 | 61.4 | 76.1 | 229.6 | 3.74× | 37.4 ms |
| 16 | 104.7 | 2,250.5 | 66.1 | 80.6 | 255.1 | 3.86× | 86.6 ms |
| 30 | 107.7 | 2,225.6 | 68.9 | 82.5 | 251.0 | 3.64× | 182.4 ms |

### Path checks in one process

Each run calls `pwd -P`, `realpath`, `readlink`, `stat`, `dirname` and `basename` in order. JUtils runs one batch. The other columns use six separate executables, including external `pwd`. For a single working-directory check, use the shell builtin. Rates are completed sets per second and p95 is in milliseconds.

| Jobs | JUtils | BSD | GNU | uutils | vs best | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 708.7 | 180.6 | 137.5 | 49.7 | 3.93× | 1.50 ms |
| 8 | 3,283.6 | 865.6 | 686.9 | 256.2 | 3.79× | 3.10 ms |
| 16 | 3,746.8 | 985.7 | 806.0 | 293.7 | 3.80× | 5.09 ms |
| 30 | 3,921.4 | 990.2 | 772.8 | 290.8 | 3.96× | 11.60 ms |

### Repository traversal

One job, in operations per second. The first six rows are the individual checks in the batch above. `code.link` points to `code` (1.75 MiB). GNU and uutils use `stat -c %s` for the same byte count. For single path checks, macOS frequently wins on launch time.

On the [16,384-file tree](bench/m4-discovery.csv), JUtils found all 4,096 Rust files at **2.44× macOS find**, **1.87× single-threaded fd** and **1.30× GNU find** throughput. macOS find won on the 512-file tree.

The larger tree spans 16 workspaces and 128 crates with 128 manifests. **Search** uses single-threaded fd with hidden entries, no ignore rules and case-sensitive filename filters. It uses ripgrep for the numbered literal search on `logs` (112 MiB), with configuration, color, headings and filename prefixes disabled. That row compares one explicit JUtils batch stage with ripgrep and BSD and GNU grep. The last two rows compare fused excerpts with two-process pipelines using the same flags and full input. All results are checked before timing.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `pwd -P` | 764.2 | 1,116.9 | 850.2 | 300.9 | — | 0.68× |
| `realpath code.link` | 729.5 | 1,100.5 | 823.6 | 293.1 | — | 0.66× |
| `readlink code.link` | 745.1 | 1,014.0 | 822.5 | 293.7 | — | 0.73× |
| `stat -f %z code` | 725.0 | 1,010.4 | 794.4 | 285.9 | — | 0.72× |
| `dirname tree/file123.rs` | 739.5 | 1,095.4 | 830.4 | 292.0 | — | 0.68× |
| `basename -s .rs tree/file123.rs` | 730.7 | 1,081.2 | 837.0 | 290.8 | — | 0.68× |
| `ls -a tree` | 676.6 | 758.8 | 660.2 | 242.2 | — | 0.89× |
| `nl -ba code` | 460.3 | 156.0 | 135.4 | 196.6 | — | 2.34× |
| `batch rg -nF needle logs` | 71.2 | 1.824 | 20.4 | — | 60.1 | 1.18× |
| `find tree -type f -name '*.rs'` | 647.8 | 756.7 | 621.4 | — | 254.3 | 0.86× |
| `find project -name '*.rs' -type f` | 134.0 | 55.0 | 103.2 | — | 71.8 | 1.30× |
| `find project -type f -name Cargo.toml` | 143.4 | 61.9 | 110.4 | — | 77.9 | 1.30× |
| `pipe cat -n logs :: sed -n 1900000,1900020p` | 89.0 | 0.296 | 4.965 | — | — | 17.93× |
| `pipe nl -ba logs :: sed -n 1900000,1900020p` | 74.1 | 3.063 | 2.717 | — | — | 24.20× |

### Pipeline throughput

The runner compares `cat code | grep -aF needle | wc -l` with `jutils pipe cat code :: grep -aF needle :: wc -l` on the same 1.75 MiB file. Both return the same count. JUtils handles all three stages in one process. The p95 columns show the time to finish one pipeline.

| Jobs | BSD runs/s | JUtils runs/s | vs BSD | BSD p95 | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 101.1 | 704.4 | 6.97× | 14.65 ms | 1.53 ms |
| 8 | 439.5 | 3,022.2 | 6.88× | 20.86 ms | 3.05 ms |
| 16 | 480.7 | 3,491.7 | 7.26× | 42.89 ms | 5.71 ms |
| 30 | 477.4 | 3,733.6 | 7.82× | 101.81 ms | 10.05 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 690.2 | 108.4 | 687.4 | — | 363.9 | 1.00× |
| `cut -d : -f 2 code` | 556.6 | 42.8 | 393.0 | 229.0 | — | 1.42× |
| `head -n 100 code` | 731.9 | 1,075.8 | 819.6 | 290.1 | — | 0.68× |
| `tail -n 100 code` | 722.0 | 1,033.4 | 802.9 | 283.7 | — | 0.70× |
| `cat code` | 682.8 | 972.9 | 774.8 | 273.8 | — | 0.70× |
| `sed -n 30,100p code` | 702.2 | 292.6 | 311.8 | — | — | 2.25× |
| `ls -1 tree` | 652.5 | 742.3 | 649.0 | 253.4 | — | 0.88× |
| `find tree -maxdepth 1 -type f -print` | 654.3 | 775.1 | 640.8 | — | 261.0 | 0.84× |
| `wc -l lines` | 520.9 | 112.2 | — | — | — | 4.64× |
| `sort code` | 333.0 | 118.2 | 138.2 | 164.2 | — | 2.03× |
| `uniq code` | 538.6 | 248.7 | 252.0 | 237.8 | — | 2.14× |
| `tr : , < code` | 690.0 | 20.3 | 439.2 | 291.0 | — | 1.57× |
| `awk '{print $1}' code` | 568.3 | 32.1 | 113.2 | — | — | 5.02× |

### Filtering and deduplication

Files per second at one job. In 112 MiB of source (`logs`), 16,640 of 2,097,152 records contain `needle`. The path lists contain 1,200,000 lines and 512 distinct file names. In `paths`, each name repeats 256 times in a row. In `cycling`, consecutive lines name different files. The runner drains the output and checks it against macOS before timing.

| Command | JUtils | BSD | GNU | uutils | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk '/needle/' logs` | 80.0 | 0.455 | 6.317 | — | 12.67× |
| `awk '/needle/ {print $2}' logs` | 82.6 | 0.446 | 6.304 | — | 13.10× |
| `awk '/needle/ {n++} END {print n+0}' logs` | 83.5 | 0.438 | 6.373 | — | 13.11× |
| `awk '!seen[$0]++' paths` | 291.4 | 2.332 | 10.5 | — | 27.63× |
| `sort -u paths` | 147.5 | 7.707 | 25.2 | 34.9 | 4.22× |
| `sort -u cycling` | 41.1 | 3.650 | 16.2 | 14.5 | 2.54× |
| `uniq -c paths` | 200.1 | 16.1 | — | — | 12.44× |

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` and `logs` files repeat that source to reach 28 MiB and 112 MiB. The `lines` and `dense-log` stress tests contain 10,000,000 and 41,943,040 empty lines respectively.

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 681.2 | 32.9 | 182.5 | — | 3.73× |
| `sed -n '$=' code` | 698.7 | 206.1 | 266.7 | — | 2.62× |
| `grep -c '^' code` | 698.3 | 357.1 | 473.0 | 297.2 | 1.48× |
| `awk 'END {print NR}' lines` | 454.4 | 2.035 | 6.721 | — | 67.61× |
| `sed -n '$=' lines` | 471.8 | 1.023 | 4.020 | — | 117.36× |
| `grep -c '^' lines` | 467.5 | 2.738 | 6.285 | 6.757 | 69.19× |
| `grep -i NeEDLe code` | 628.5 | 36.2 | 490.6 | 329.3 | 1.28× |
| `grep -ic NeEDLe large` | 203.7 | 2.392 | 99.1 | 136.4 | 1.49× |
| `awk 'END {print NR}' logs` | 87.3 | 0.524 | 11.3 | — | 7.71× |
| `sed -n '$=' logs` | 87.7 | 4.205 | 6.218 | — | 14.11× |
| `grep -Fc needle logs` | 83.2 | 1.939 | 28.0 | 71.9 | 1.16× |
| `grep -c '^$' lines` | 450.1 | 2.900 | 6.210 | 6.878 | 65.45× |
| `sed -n '$=' dense-log` | 197.3 | 0.239 | 0.966 | — | 204.23× |

### Record excerpts and anchors

Files per second at one job. The 112 MiB log has 2,097,152 records. The 28 MiB file (`large`) repeats the source fixture 16 times. The final-line test uses 10 million blank lines (`lines`). All variants read through EOF.

| Command | JUtils | BSD | GNU | ripgrep | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'NR>=1900000 && NR<=1900020' logs` | 88.6 | 0.552 | 7.004 | — | 12.65× |
| `awk 'NR==30000 {print $2}' code` | 645.1 | 34.4 | 150.3 | — | 4.29× |
| `awk '{n+=NF} END {print n+0}' large` | 237.4 | 2.175 | 14.5 | — | 16.40× |
| `awk 'END {print $0}' large` | 307.1 | 2.255 | 38.2 | — | 8.03× |
| `sed -n '$p' lines` | 436.3 | 0.980 | 3.992 | — | 109.29× |
| `sed -n '/^needle/p' large` | 249.8 | 9.920 | 22.0 | — | 11.35× |
| `grep -c '^needle' logs` | 84.1 | 3.724 | 33.2 | 70.3 | 1.20× |

### Field lookups and line numbers

Operations per second at one job. Input sizes are 112 MiB for `logs`, 28 MiB for `large`, 1.2 million entries for `paths` and 8,192 files for the directory `wide`. The search column compares against ripgrep for grep and fd for find. The runner drains stdout for every variant.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '$1 == "needle" {print $2}' logs` | 80.5 | 0.550 | 4.812 | — | — | 16.73× |
| `awk '$1 == "needle" {n++} END {print n+0}' large` | 226.3 | 2.151 | 17.7 | — | — | 12.78× |
| `awk '/needle/ {print NR}' large` | 194.0 | 1.800 | 22.4 | — | — | 8.65× |
| `sed -n '/^needle/=' large` | 216.8 | 9.779 | 22.0 | — | — | 9.85× |
| `grep -n needle logs` | 69.7 | 1.885 | 19.3 | — | 58.7 | 1.19× |
| `grep -Fxc src/module_7.rs paths` | 272.4 | 3.469 | 145.2 | — | 176.4 | 1.54× |
| `ls -1A wide` | 266.2 | 120.4 | 187.4 | 117.6 | — | 1.42× |
| `find wide -maxdepth 1 -type f -print` | 281.9 | 145.5 | 228.6 | — | 115.7 | 1.23× |

### Record lengths

Files per second at one job. The `diagnostics` fixture contains 1,048,576 generated rows, including empty lines, UTF-8 messages and 4,096 lines over 120 bytes. The last three rows repeat the byte total on the standard 1.75 MiB, 28 MiB and 112 MiB source files to show how startup affects throughput. All variants read to EOF. The runner checks each answer against macOS awk and drains stdout during timing.

| Command | JUtils | BSD | GNU | vs best |
| --- | ---: | ---: | ---: | ---: |
| `awk 'length($0)>120 {print NR}' diagnostics` | 182.9 | 2.378 | 11.8 | 15.44× |
| `awk 'length>120 {n++} END {print n+0}' diagnostics` | 196.2 | 2.434 | 12.0 | 16.34× |
| `awk '{if(length>max)max=length} END {print max+0}' diagnostics` | 242.9 | 2.451 | 11.7 | 20.81× |
| `awk '{n+=length($0)} END {print n+0}' diagnostics` | 267.7 | 2.381 | 12.9 | 20.74× |
| `awk '{n+=length($0)} END {print n+0}' code` | 648.5 | 32.3 | 137.6 | 4.71× |
| `awk '{n+=length($0)} END {print n+0}' large` | 235.2 | 2.180 | 20.6 | 11.40× |
| `awk '{n+=length($0)} END {print n+0}' logs` | 84.8 | 0.522 | 5.655 | 14.99× |

### Git throughput

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac. Both wrappers add launch overhead. Direct Xcode Git beat the `apple-git` wrapper on all ten single-job reads. If the project already uses the intended Git executable, call it directly.

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 103.1 | 244.0 | 179.4 | 216.8 | 158.6 |
| `diff -- code` | 62.4 | 97.8 | 85.6 | 108.1 | 90.8 |
| `log -1 --format=%s` | 112.8 | 293.9 | 207.0 | 252.2 | 183.8 |
| `show HEAD:code` | 101.4 | 236.2 | 176.4 | 210.6 | 155.4 |
| `grep -F needle -- code` | 94.6 | 204.4 | 158.3 | 201.2 | 155.0 |
| `cat-file -p HEAD:code` | 100.8 | 224.1 | 178.9 | 212.6 | 155.0 |
| `-C tree rev-parse --show-toplevel` | 119.9 | 346.9 | 230.9 | 293.2 | 205.2 |
| `-C tree ls-files` | 120.3 | 330.0 | 226.4 | 290.7 | 203.1 |
| `--no-pager ls-tree --name-only HEAD` | 102.0 | 290.5 | 186.2 | 242.7 | 167.3 |
| `blame -L 1,20 HEAD -- code` | 94.7 | 201.1 | 157.4 | 184.0 | 143.5 |

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 132.833 | 7.057 | 0.903 | 1.331 | 490.9 | 465.7 |
| 8 | 137.419 | 6.941 | 1.354 | 1.879 | 1,958.2 | 1,879.1 |
| 16 | 137.904 | 7.056 | 2.546 | 3.441 | 1,888.7 | 1,910.1 |
| 30 | 141.262 | 7.042 | 4.151 | 5.738 | 1,946.8 | 1,899.1 |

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
"$bench" --selectors --jobs 1 --batches 1 --out target/m4-selectors.csv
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

The [Rust runner](bench/main.rs) uses seeded inputs and shuffles variant order. For the `previous` rows in the discovery CSV, add `--baseline "$CONTROL"` with `CONTROL` set to the path of the universal binary built from [47b6615](https://github.com/JudeMurphy/JUtils/commit/47b661566781507011412f8293007b3cb1f25ca2). Three regression checks use the same control. Their measurements stay separate from the comparison tables.

```sh
"$bench" --baseline "$CONTROL" --jobs 1 --out target/m4-controls.csv \
  --only grep cut head tail cat sed ls find wc sort uniq tr awk
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only grep --out target/m4-grep-check.csv
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only awk --out target/m4-awk-check.csv
```

[Utility controls](bench/m4-controls.csv) · [Fixed-string search check](bench/m4-grep-check.csv) · [First-field extraction check](bench/m4-awk-check.csv)

1. The [default suite](bench/plans.rs) creates a temporary Git repository with 512 files in `tree` and 16,384 pairs of generated records in `code`. Every 127th pair matches. It commits the fixture and adds one changed line. Git uses isolated configuration and disables optional locks for every variant.
2. The runner checks output, diagnostics and exit codes before timing. For `find` it compares the same pathnames with duplicates, allowing different traversal orders. GNU and uutils versions of `wc` and `uniq -c` use different count padding and are excluded.
3. The [timing harness](bench/measure.rs) starts jobs together without a shell and uses the C locale. Each variant normally runs in three batches with at least two rounds per job and ten operations per batch. The dense, streaming, selector and excerpt CSVs use one batch of ten launches each. The lookup and both record length CSVs use ten shuffled batches of one launch. The directory CSV uses ten batches of ten launches. An explicit `--rounds` sets the launches per job in each batch. The discovery and numbered output CSVs use five shuffled batches with two launches and one launch respectively. The counter, selector, excerpt, lookup, traversal and record length suites drain stdout through a pipe. Other tests use `/dev/null`, which can allow shortcuts.
4. Rates divide completed operations by total elapsed batch time. Ratios use the CSV rates before display rounding. p95 uses nearest rank. The CSVs include elapsed time, mean child CPU time and maximum single-child RSS. Small differences can reflect noise.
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
JUTILS=dist/jutils FUZZ=125 SEED=4903 cargo test --locked --test differential --test directory
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 cargo test --locked --test differential --test directory
```

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They check adjacent newline counts against a scalar loop at every vector alignment, including short reads and dense inputs. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [directory tests](tests/directory.rs) check traversal order, hidden entries, broken links, permission errors, symlink cycles and a directory move between reads. Generated paths exercise BSD basename and dirname behavior. Numbered excerpts cover page breaks across reads and transitions past six digits. The [differential suite](tests/differential.rs) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, unterminated duplicates, anchored matches, record ranges, byte lengths, field totals, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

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
