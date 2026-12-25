<h1 align="center">
  <img src="docs/images/jutils.webp" width="100%" alt="JUtils — 13 CLI tools for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#build-and-use">Get started</a> ·
  <a href="#git-and-agents">Agent skill</a> ·
  <a href="#compatibility">Commands</a> ·
  <a href="#measurements">Benchmarks</a> ·
  <a href="#verification">Verify</a>
</p>

**JUtils bundles 13 command-line tools in one Rust binary for Intel and Apple Silicon Macs.** Read several files in one process, count matching lines without intermediate pipes, or let a [coding agent](#git-and-agents) batch common repository checks.

| M4 MacBook Air | JUtils | Relative throughput |
| --- | ---: | --- |
| [Sum line lengths in 112 MiB](#record-lengths) | **82.7 files/s** | 156.58× macOS awk · 14.48× GNU awk |
| [Count matching lines, 30 jobs](#pipeline-throughput) | **3,440.7 runs/s** | 7.21× the macOS pipeline |
| [Inspect files and Git, 30 jobs](#agent-workflows) | **88.1 runs/s** | 1.68× macOS tools and Apple Git |

The first row uses one job. The others show combined throughput across 30 jobs. For short standalone reads, [macOS head, tail and cat were faster](#utility-throughput).

## Build and use

JUtils is experimental. It runs only when you call it. It installs no hooks, changes no global settings, and keeps no background process or cached Git results.

Install rustup and Xcode or the Command Line Tools on macOS. The checkout pins [Rust 1.100.0](rust-toolchain.toml).

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo build --locked --release
J=./target/release/jutils

# Count matching lines without launching cat, grep and wc separately.
LC_ALL=C "$J" pipe cat src/main.rs :: grep -aF 'fn ' :: wc -l

# Save the line numbers of records longer than 80 bytes.
LC_ALL=C "$J" awk 'length($0)>80 {print NR}' src/main.rs > target/long-lines.txt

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
| `sed -n '$p' FILE` | Print the final record with its original line ending. Empty input produces no output. |
| `sed -n '/^error/=' FILE` | Print the line number of each match, starting at 1. |
| `sed -n '/^error/p' FILE` | Filter records with the same ASCII literals and optional anchors as the awk filters. Preserve a missing final newline. |
| `sed -n '$=' FILE` | Stream the total record count. No output on empty input. |
| `sed -n 30,100p FILE` | One positive line number (`30p`) or an inclusive ascending range. Reads to EOF to catch errors. |
| `sed 's/old/new/g' FILE` | Global literal substitution on bounded text. ASCII letters, digits, spaces, underscores and hyphens. Search length 1–128 bytes, replacement may be empty. |
| `ls -1 DIR` | Visible names in byte order. `-1A` and `-A1` include dotfiles. No color environment overrides. |
| `find DIR -maxdepth 1 -type f [-print]` | Direct regular children, including dotfiles, without following symlinks |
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

**Bounded text** means at most 32 MiB with no NUL bytes. These commands can buffer the whole input per process to decide whether to delegate before emitting output. Sort also allocates a line index. Directory listings accept up to 65,536 selected names. Non-UTF-8 arguments and special inputs generally use native tools.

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

Streaming normally uses 128 KiB blocks. For `head`, `tail` and numeric `sed` ranges, short reads through line 128 or from the last 128 lines use 8 KiB windows. [memchr](https://docs.rs/memchr/) selects supported SIMD implementations for byte and substring searches, including runtime AVX2 detection on Intel, baseline NEON on Apple Silicon and portable fallbacks. Search and cut retain a split record across reads, so memory can grow with the longest line.

Literal substitution scans for non-overlapping matches across the file and copies the gaps directly to the output buffer. Delimited `awk` and `cut` share a byte scanner but handle missing fields differently. For adjacent duplicates, `uniq` and `sort` compare progressively larger groups of identical records, then narrow down where each run ends. The streaming deduplicator keeps one copy of each distinct key. `awk` uses the original insertion order and `sort -u` uses byte order.

On macOS, `ls` and `find` read directory entries in libc’s buffered order and pack file names into one allocation that grows with the listing. `ls` sorts offsets into that buffer. `find` uses the file type returned with each entry, checking unknown types relative to the open directory without following symlinks.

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

On an M4 MacBook Air, JUtils ran **38.4 nine-command workflows per second** at one job and **88.1** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.14× at one job** and **1.68× at 30 jobs**. [See the workloads](#agent-workflows) or [compare all 13 tools](#utility-throughput).

<!-- end headline -->

The [universal binary](bench/m4-SHA256SUMS) ran natively on Apple Silicon. The bars measure `awk 'END {print NR}'` on 1.75 MiB of generated source. The two panels below measure `awk 'length($0)>120 {print NR}'` on 1,048,576 generated diagnostics and `sed -n '$p'` on 10 million blank lines. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk. At 1 job, 3.84× GNU awk and 19.49× macOS awk. At 8 jobs, 3.72× GNU awk and 18.99× macOS awk. At 16 jobs, 3.45× GNU awk and 18.31× macOS awk. At 30 jobs, 3.71× GNU awk and 18.46× macOS awk. Long lines in 1M diagnostics at one job, 175.8 files per second, 14.95× GNU awk and 75.66× macOS awk. Last of 10 million blank lines at one job, 490.6 files per second, 122.06× GNU sed and 500.59× macOS sed.](bench/counts.svg)

<!-- results -->

### Agent workflows

Completed workflows per second. One file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The nine-command workflow adds Git status and diff. JUtils calls `apple-git` for those reads. The ratio compares the full JUtils workflow with BSD and Apple Git. The p95 column shows JUtils latency for all nine commands.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 20.7 | 460.3 | 12.2 | 14.1 | 38.4 | 3.14× | 28.4 ms |
| 8 | 100.3 | 2,017.5 | 43.1 | 47.2 | 79.5 | 1.84× | 108.9 ms |
| 16 | 105.7 | 2,231.5 | 49.5 | 55.0 | 84.8 | 1.71× | 275.7 ms |
| 30 | 105.2 | 1,918.4 | 52.5 | 59.1 | 88.1 | 1.68× | 438.8 ms |

### Pipeline throughput

The runner compares `cat code | grep -aF needle | wc -l` with `jutils pipe cat code :: grep -aF needle :: wc -l` on the same 1.75 MiB file. Both return the same count. JUtils handles all three stages in one process. The p95 columns show the time to finish one pipeline.

| Jobs | BSD runs/s | JUtils runs/s | vs BSD | BSD p95 | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 106.6 | 669.8 | 6.28× | 9.74 ms | 1.59 ms |
| 8 | 453.7 | 3,006.9 | 6.63× | 21.69 ms | 3.55 ms |
| 16 | 472.9 | 3,424.2 | 7.24× | 40.92 ms | 6.14 ms |
| 30 | 477.3 | 3,440.7 | 7.21× | 76.97 ms | 10.33 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 673.6 | 107.5 | 668.7 | — | 348.4 | 1.01× |
| `cut -d : -f 2 code` | 569.4 | 43.7 | 393.2 | 239.5 | — | 1.45× |
| `head -n 100 code` | 727.8 | 1,065.5 | 814.2 | 272.4 | — | 0.68× |
| `tail -n 100 code` | 723.3 | 1,030.3 | 792.2 | 272.2 | — | 0.70× |
| `cat code` | 690.8 | 982.2 | 768.6 | 259.5 | — | 0.70× |
| `sed -n 30,100p code` | 696.4 | 287.6 | 310.2 | — | — | 2.24× |
| `ls -1 tree` | 652.3 | 713.8 | 644.0 | 247.0 | — | 0.91× |
| `find tree -maxdepth 1 -type f -print` | 636.4 | 754.9 | 606.4 | — | 252.2 | 0.84× |
| `wc -l lines` | 515.4 | 111.0 | — | — | — | 4.64× |
| `sort code` | 329.2 | 118.0 | 136.6 | 160.1 | — | 2.06× |
| `uniq code` | 544.0 | 255.5 | 258.5 | 228.5 | — | 2.10× |
| `tr : , < code` | 683.2 | 19.7 | 421.1 | 268.9 | — | 1.62× |
| `awk '{print $1}' code` | 513.0 | 31.0 | 103.7 | — | — | 4.94× |

### Filtering and deduplication

Files per second at one job. In 112 MiB of source (`logs`), 16,640 of 2,097,152 records contain `needle`. The path lists contain 1,200,000 lines and 512 distinct file names. In `paths`, each name repeats 256 times in a row. In `cycling`, consecutive lines name different files. The runner drains the output and checks it against macOS before timing.

| Command | JUtils | BSD | GNU | uutils | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk '/needle/' logs` | 78.4 | 0.451 | 6.305 | — | 12.44× |
| `awk '/needle/ {print $2}' logs` | 79.4 | 0.456 | 6.241 | — | 12.72× |
| `awk '/needle/ {n++} END {print n+0}' logs` | 82.8 | 0.456 | 6.400 | — | 12.93× |
| `awk '!seen[$0]++' paths` | 282.4 | 2.330 | 10.7 | — | 26.52× |
| `sort -u paths` | 151.9 | 7.538 | 25.5 | 34.2 | 4.44× |
| `sort -u cycling` | 40.6 | 3.531 | 17.2 | 15.8 | 2.36× |
| `uniq -c paths` | 209.8 | 15.4 | — | — | 13.58× |

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` and `logs` files repeat that source to reach 28 MiB and 112 MiB. The `lines` and `dense-log` stress tests contain 10,000,000 and 41,943,040 empty lines respectively.

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 669.2 | 34.3 | 174.1 | — | 3.84× |
| `sed -n '$=' code` | 680.3 | 208.2 | 264.2 | — | 2.57× |
| `grep -c '^' code` | 677.3 | 364.3 | 450.9 | 285.1 | 1.50× |
| `awk 'END {print NR}' lines` | 420.9 | 2.051 | 6.512 | — | 64.63× |
| `sed -n '$=' lines` | 445.3 | 1.016 | 4.080 | — | 109.14× |
| `grep -c '^' lines` | 484.8 | 2.843 | 6.267 | 6.859 | 70.69× |
| `grep -i NeEDLe code` | 610.7 | 32.9 | 478.2 | 294.9 | 1.28× |
| `grep -ic NeEDLe large` | 193.8 | 2.314 | 98.1 | 129.3 | 1.50× |
| `awk 'END {print NR}' logs` | 86.8 | 0.562 | 11.2 | — | 7.77× |
| `sed -n '$=' logs` | 87.2 | 4.235 | 6.212 | — | 14.03× |
| `grep -Fc needle logs` | 77.0 | 1.949 | 26.6 | 67.1 | 1.15× |
| `grep -c '^$' lines` | 435.6 | 2.938 | 6.248 | 6.895 | 63.18× |
| `sed -n '$=' dense-log` | 192.7 | 0.240 | 0.974 | — | 197.86× |

### Record excerpts and anchors

Files per second at one job. The 112 MiB log has 2,097,152 records. The 28 MiB file (`large`) repeats the source fixture 16 times. The final-line test uses 10 million blank lines (`lines`). All variants read through EOF.

| Command | JUtils | BSD | GNU | ripgrep | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'NR>=1900000 && NR<=1900020' logs` | 85.6 | 0.555 | 6.964 | — | 12.29× |
| `awk 'NR==30000 {print $2}' code` | 650.6 | 33.7 | 150.7 | — | 4.32× |
| `awk '{n+=NF} END {print n+0}' large` | 238.3 | 2.200 | 14.7 | — | 16.21× |
| `awk 'END {print $0}' large` | 292.6 | 2.207 | 38.2 | — | 7.66× |
| `sed -n '$p' lines` | 490.6 | 0.980 | 4.019 | — | 122.06× |
| `sed -n '/^needle/p' large` | 234.2 | 9.882 | 21.9 | — | 10.70× |
| `grep -c '^needle' logs` | 81.5 | 3.727 | 32.3 | 69.5 | 1.17× |

### Field lookups and line numbers

Operations per second at one job. Input sizes are 112 MiB for `logs`, 28 MiB for `large`, 1.2 million entries for `paths` and 8,192 files for the directory `wide`. The search column compares against ripgrep for grep and fd for find. The runner drains stdout for every variant.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '$1 == "needle" {print $2}' logs` | 78.1 | 0.543 | 4.771 | — | — | 16.37× |
| `awk '$1 == "needle" {n++} END {print n+0}' large` | 213.3 | 2.145 | 17.5 | — | — | 12.20× |
| `awk '/needle/ {print NR}' large` | 195.4 | 1.795 | 22.1 | — | — | 8.86× |
| `sed -n '/^needle/=' large` | 211.1 | 9.802 | 21.9 | — | — | 9.64× |
| `grep -n needle logs` | 68.4 | 2.015 | 18.7 | — | 56.9 | 1.20× |
| `grep -Fxc src/module_7.rs paths` | 256.8 | 3.402 | 136.0 | — | 165.9 | 1.55× |
| `ls -1A wide` | 259.8 | 115.7 | 182.5 | 114.3 | — | 1.42× |
| `find wide -maxdepth 1 -type f -print` | 285.5 | 157.1 | 230.7 | — | 118.6 | 1.24× |

### Record lengths

Files per second at one job. The `diagnostics` fixture contains 1,048,576 generated rows, including empty lines, UTF-8 messages and 4,096 lines over 120 bytes. The last three rows repeat the byte total on the standard 1.75 MiB, 28 MiB and 112 MiB source files to show how startup affects throughput. All variants read to EOF. The runner checks each answer against macOS awk and drains stdout during timing.

| Command | JUtils | BSD | GNU | vs best |
| --- | ---: | ---: | ---: | ---: |
| `awk 'length($0)>120 {print NR}' diagnostics` | 175.8 | 2.323 | 11.8 | 14.95× |
| `awk 'length>120 {n++} END {print n+0}' diagnostics` | 194.0 | 2.424 | 11.9 | 16.32× |
| `awk '{if(length>max)max=length} END {print max+0}' diagnostics` | 230.3 | 2.334 | 11.6 | 19.80× |
| `awk '{n+=length($0)} END {print n+0}' diagnostics` | 226.7 | 2.324 | 12.7 | 17.82× |
| `awk '{n+=length($0)} END {print n+0}' code` | 550.4 | 30.8 | 124.8 | 4.41× |
| `awk '{n+=length($0)} END {print n+0}' large` | 225.8 | 2.100 | 20.4 | 11.07× |
| `awk '{n+=length($0)} END {print n+0}' logs` | 82.7 | 0.528 | 5.708 | 14.48× |

### Git throughput

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac.

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 67.6 | 111.3 | 94.8 | 118.5 | 97.4 |
| `diff -- code` | 60.8 | 94.4 | 82.4 | 102.5 | 87.3 |
| `log -1 --format=%s` | 107.4 | 269.7 | 192.6 | 231.6 | 169.0 |
| `show HEAD:code` | 98.0 | 217.6 | 165.8 | 198.3 | 148.6 |
| `grep -F needle -- code` | 91.1 | 193.5 | 151.3 | 191.0 | 146.5 |
| `cat-file -p HEAD:code` | 94.6 | 195.7 | 165.8 | 198.4 | 137.6 |

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 132.673 | 6.617 | 0.939 | 1.349 | 492.1 | 466.0 |
| 8 | 136.286 | 7.849 | 1.387 | 1.901 | 1,842.5 | 1,809.3 |
| 16 | 138.838 | 6.654 | 2.652 | 3.520 | 1,916.1 | 1,919.7 |
| 30 | 141.922 | 6.888 | 4.380 | 6.233 | 1,950.0 | 1,855.4 |

<!-- end results -->

[Tools and workflows](bench/m4-tools.csv) · [Counts and excerpts](bench/m4-counts.csv) · [Filters and paths](bench/m4-selectors.csv) · [Record excerpts](bench/m4-excerpts.csv) · [Lookups](bench/m4-lookups.csv) · [Record lengths](bench/m4-lengths.csv) · [Byte totals by size](bench/m4-length-scale.csv) · [Directories](bench/m4-directories.csv) · [Stress tests](bench/m4-dense.csv) · [Streaming counts](bench/m4-stream.csv) · [Startup](bench/m4-counts-startup.csv)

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

For a benchmark refresh, replace the eleven report CSVs in `bench/` together, update the opening comparisons, machine details and binary hashes, then run `target/release/examples/benchmark --report`. The [report generator](bench/report.rs) updates the workflow summary, chart and tables under [Measurements](#measurements). `cargo test --locked --example benchmark` checks them against the CSVs.

<details>
<summary>Inputs, timing and competitor versions</summary>

The [Rust runner](bench/main.rs) uses seeded inputs and shuffles variant order. For the `previous` rows in the two record length CSVs, add `--baseline "$CONTROL"` with `CONTROL` set to the path of the universal binary built from [3d201d4](https://github.com/JudeMurphy/JUtils/commit/3d201d4b2fec7acf806e08b21668697662462d20). Three regression checks use the same control. Their measurements stay separate from the comparison tables.

```sh
"$bench" --baseline "$CONTROL" --jobs 1 --out target/m4-controls.csv \
  --only grep cut head tail cat sed ls find wc sort uniq tr awk
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only grep --out target/m4-grep-check.csv
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only awk --out target/m4-awk-check.csv
```

[Utility controls](bench/m4-controls.csv) · [Fixed-string search check](bench/m4-grep-check.csv) · [First-field extraction check](bench/m4-awk-check.csv)

1. The [default suite](bench/plans.rs) creates a temporary Git repository with 512 files in `tree` and 16,384 pairs of generated records in `code`. Every 127th pair matches. It commits the fixture and adds one changed line. Git uses isolated configuration and disables optional locks for every variant.
2. The runner checks output, diagnostics and exit codes before timing. For `find` it compares the same pathnames with duplicates, allowing different traversal orders. GNU and uutils versions of `wc` and `uniq -c` use different count padding and are excluded.
3. The [timing harness](bench/measure.rs) starts jobs together without a shell and uses the C locale. Each variant normally runs in three batches with at least two rounds per job and ten operations per batch. The dense, streaming, selector and excerpt CSVs use one batch of ten launches each. The lookup and both record length CSVs use ten shuffled batches of one launch. The directory CSV uses ten batches of ten launches. An explicit `--rounds` sets the launches per job in each batch. The counter, selector, excerpt, lookup and record length suites drain stdout through a pipe. Other tests use `/dev/null`, which can allow shortcuts.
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
JUTILS=dist/jutils FUZZ=125 SEED=4903 cargo test --locked --test differential
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 cargo test --locked --test differential
```

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They check adjacent newline counts against a scalar loop at every vector alignment, including short reads and dense inputs. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [directory test](tests/directory.rs) checks byte order across multiple directory reads, including hidden entries and broken symlinks. The [differential suite](tests/differential.rs) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, unterminated duplicates, anchored matches, record ranges, byte lengths, field totals, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

### Check all three tools together

With a logged-in Mac desktop and trusted builds of [JTerm](https://github.com/JudeMurphy/JTerm) and [JBash](https://github.com/JudeMurphy/JBash), run this optional check from the JUtils root. Adjust the two paths for your checkouts.

```sh
JUTILS=dist/jutils JTERM_APP=../JTerm/.build/JTerm.app JBASH=../JBash/target/universal/jbash \
  cargo test --locked --test mac_suite -- --ignored
```

The [test](tests/mac_suite.rs) opens a temporary copy of JTerm with isolated startup files. It runs JBash on a real PTY, checks a `case` filter, string appends, substring expansion, pattern trimming and array slicing, then verifies the exact bytes of a ten-command JUtils batch including field selection, line numbers and length filters. It leaves the original app and shell configuration in place.

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <a href="https://github.com/JudeMurphy/JBash">JBash</a> ·
  <strong>JUtils</strong>
</p>
