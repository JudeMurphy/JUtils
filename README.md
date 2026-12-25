<h1 align="center">
  <img src="docs/images/jutils.webp" width="100%" alt="JUtils — 26 CLI tools for macOS by Jude Murphy">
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

**JUtils packs 26 command-line tools into one Rust binary for Intel and Apple Silicon Macs.** Check a file’s size, preview its contents and count its lines in one process with [`batch`](#inspect-a-checkout). Extract a numbered excerpt from a large log with [`pipe`](#pipeline-grammar). The [command guide](docs/agent-commands.md) shows when to use each with Codex and Claude Code.

| M4 MacBook Air | JUtils | Relative throughput |
| --- | ---: | --- |
| [Unified diff, one changed line](#file-and-process-commands) | **378.1 files/s** | 6.67× macOS diff · 2.01× GNU diff |
| [Number a 21-line excerpt in 112 MiB](#repository-traversal) | **87.4 files/s** | 288.37× macOS cat + sed · 18.47× GNU cat + sed |
| [Deduplicate 1.2M paths, cycling](#filtering-and-deduplication) | **215.7 files/s** | 59.65× macOS sort · 11.94× GNU sort |
| [Deduplicate 1.2M paths, shuffled](#filtering-and-deduplication) | **48.9 files/s** | 10.89× macOS sort · 3.26× GNU sort |
| [Six path checks, 30 jobs](#path-checks-in-one-process) | **3,850.0 runs/s** | 4.19× macOS utilities |
| [Review six reads, 30 jobs](#concurrent-file-and-process-commands) | **1,546.2 runs/s** | 18.73× macOS tools · 5.35× GNU diff, ripgrep and four macOS tools |
| [Seven file reads, 30 jobs](#agent-workflows) | **2,321.7 runs/s** | 20.70× macOS utilities |
| [Inspect files and Git, 30 jobs](#agent-workflows) | **245.3 runs/s** | 3.57× macOS tools and Apple Git |

The first four rows use one job. The last four show total throughput across 30 jobs. Both `sort -u` tests use the same paths in different orders.

The [six-read review](#file-and-process-commands) combines a comparison, a process check and four file reads. For a single `ps`, `mkdir`, `cp` or `rm`, the macOS executable won at one job.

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

### Compare two versions

Use `diff -q` for an equality check or `diff -u` for a patch. A difference returns 1 and stops a batch. Run the comparison separately when later reads must happen either way.

```sh
J=./target/release/jutils
work=$(mktemp -d ./target/compare.XXXXXX)
cp src/main.rs "$work/copy.rs"
LC_ALL=C "$J" batch diff -q src/main.rs "$work/copy.rs" \
  ::: ps -p "$$" -o pid=,ppid=,pgid= ::: head -n 5 "$work/copy.rs" > "$work/checked.txt"

printf '\n' >> "$work/copy.rs"
status=0
LC_ALL=C "$J" diff -u -L original -L edited src/main.rs "$work/copy.rs" \
  > "$work/change.diff" || status=$?
[ "$status" -eq 1 ] && cat "$work/change.diff"
```

The example expects a difference. In a script, check for 0 (equal), 1 (different) and any other status (error) separately.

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

**Standalone commands fall back to the macOS utility** when JUtils cannot handle the requested form. This includes most nonliteral regular expressions, complex programs and most terminal formatting. Delegation adds startup time. For GNU behavior, `jutils --gnu sort ...` runs `gsort` from PATH. The prefix also works for `diff`, `cp`, `mkdir` and `rm`. Neither `ps` nor `rg` has a GNU mode. `jutils rg` uses ripgrep on PATH for fallback. A missing executable returns 127.

The Rust paths below normally expect one regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset. Text, path and directory operations require `LC_ALL=C` or `LC_ALL=POSIX`. Byte copies, `cat -n`, `head`, `tail` and `wc` counts that omit words also work without that override.

| Command form | What runs in Rust |
| --- | --- |
| `diff [-q] FILE FILE`, `diff -s`, `diff -qs` | Compare regular files. Brief mode stops at a size difference or unequal block. Report identical files with `-s`. |
| `diff -u [-L OLD -L NEW] FILE FILE` | One unambiguous, newline-terminated text edit. Normal diff output also works without `-u`. Complex edits and binary patches delegate. |
| `ps -p PID -o FIELDS` | One live process owned by the caller. Choose up to five comma-separated fields from `pid,ppid,pgid,uid,gid`. Append `=` to every field to omit headings. |
| `mkdir PATH...` | Create directories in argument order with the caller’s umask. Flags such as `-p` delegate. |
| `rm [-f] PATH...` | Remove files or links without following their final symlinks. Interactive input without `-f`, recursive operations and root invocations delegate. |
| `cp -c SOURCE DEST` | Request a clone of a regular file to a new path. Ordinary copies, existing destinations, source symlinks and privileged copies use macOS cp. |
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

**Writes are standalone only.** `cp`, `mkdir` and `rm` can use terminal stdout. They never run inside `batch` or `pipe`. JUtils checks the argument list before changing any path and never replays a partially completed operation through another tool. Each write still needs its usual approval. macOS was faster for individual copies, directory creations, removals and PID checks at one job. Prefer those tools for isolated calls.

**Bounded text** means at most 32 MiB with no NUL bytes. These commands can buffer the whole input per process to decide whether to delegate before emitting output. Sort also allocates a line index. Single-directory listings accept up to 65,536 selected names. Recursive walks buffer up to 32 MiB of output and descend up to 64 directory levels. They discard pending results on unsupported entries or filesystem errors before standalone fallback. Non-UTF-8 arguments and special inputs generally use native tools.

**Streaming counts** in `grep`, `sed` and `awk` accept files larger than 32 MiB. They wait for EOF before printing. Standalone commands delegate on a NUL byte or a record over 32 MiB including its newline. The limit of 2,147,483,647 applies to matches for literal searches and input records for line counters. Field and byte totals delegate above 2⁵³. Explicit `grep -aF` variants treat binary data as text and skip these limits.

**Filtered awk and sed output** uses the same record checks and delays writes until EOF. Non-inverted grep can stream inputs from 128 KiB when the largest possible result fits the output limit. It also streams files larger than 32 MiB. Up to 32 MiB of results can be returned, with a limit of 2,147,483,647 input records for numbered results. Numeric awk ranges buffer only the selected records, up to 32 MiB. This keeps native fallback possible even if binary data appears late in a file.

**Deduplication** with `awk '!seen[$0]++'` or large `sort -u` streams complete records, retaining at most 262,144 distinct lines and 16 MiB of key bytes. Each record must fit within 32 MiB and contain no NUL. Larger sets delegate when invoked separately.

### Batch short reads

In `batch`, each command opens its named input afresh and shares one output buffer. JUtils concatenates the results byte for byte without adding separators. A nonzero status stops the batch, like shell `&&`. For example, a grep with no matches returns 1. Earlier output stays visible. Commands that read stdin advance the same stream.

Batch accepts UTF-8 arguments, the read-only Rust forms above, and the `pipe` grammar below. An empty stage, an unsupported standalone form, or an unavailable input for that form stops the batch with status 2. Use separate invocations for Git, GNU tools, broader BSD flags or operations that require separate approvals.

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

1. **Claude Code and Codex** — Request the exact executable and arguments in the project session. Preserve approval rules for every underlying operation. A blanket allow rule would also permit file removal, delegated Git mutations and awk programs.
2. **JBash** — From this checkout, run `jbash -c 'LC_ALL=C ./target/release/jutils wc -l src/main.rs'`.
3. **RTK** — Run `LC_ALL=C rtk run ./target/release/jutils grep -aF name Cargo.toml`. Call JUtils directly when comparing exact bytes.
4. **Rollback** — Remove your own JUtils copy and any opt-in project instructions. System binaries, PATH and global agent settings remain untouched.

<details>
<summary><strong>How the Rust paths handle data</strong></summary>

Streaming normally uses 128 KiB blocks. For `head`, `tail` and numeric `sed` ranges, short reads through line 128 or from the last 128 lines use 8 KiB windows. [memchr](https://docs.rs/memchr/) selects supported SIMD implementations for byte and substring searches, including runtime AVX2 detection on Intel, baseline NEON on Apple Silicon and portable fallbacks. Search and cut retain a split record across reads, so memory can grow with the longest line.

Literal substitution scans for non-overlapping matches across the file and copies the gaps directly to the output buffer. Delimited `awk` and `cut` share a byte scanner but handle missing fields differently. For adjacent duplicates, `uniq` and `sort` compare progressively larger groups of identical records, then narrow down where each run ends. For `cat -n` and `nl`, JUtils initializes a decimal counter once and advances the digits in place. Most lines need only the final digit to change.

For `sort -u` and `awk '!seen[$0]++'`, JUtils looks for a repeating group of whole lines. Before skipping any copies, it checks the entire overlapping byte range, including the last line. If a single byte differs, it processes the full input span. For large blocks of interleaved names, a 2,048-slot table uses the last eight bytes to locate a candidate. Only a full byte match can skip a lookup. The table expires at the end of the block. The streaming deduplicator keeps one copy of each distinct key and preserves first appearance for awk and byte order for sort.

On macOS, `ls` and `find` read directory entries in libc’s buffered order and pack file names into one allocation that grows with the listing. `ls` sorts offsets into that buffer. `find` checks the file type on each entry. Recursive searches open child directories relative to the parent descriptor without following symlinks. An unknown type during recursion triggers standalone fallback.

For [file comparisons](src/diff.rs), JUtils compares 128 KiB blocks and counts preceding lines. It keeps a window around the first difference, aligns the rest of both files at EOF and verifies the entire suffix before emitting a patch. It checks file size and modification and change times again on both open descriptors. Ambiguous alignments and edits outside the window switch to macOS diff when run standalone.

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

On an M4 MacBook Air, JUtils ran **48.9 nine-command workflows per second** at one job and **245.3** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.70× at one job** and **3.57× at 30 jobs**. [See the workloads](#agent-workflows) or [compare traversal commands](#repository-traversal).

<!-- end headline -->

The [universal binary](bench/m4-SHA256SUMS) ran natively on Apple Silicon. The bars measure `awk 'END {print NR}'` on 1.75 MiB of generated source. The panels compare numbered excerpts from 112 MiB of source. Each command selects lines 1,900,000 through 1,900,020 using `cat -n` or `nl -ba` followed by `sed -n`. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk. At 1 job, 3.64× GNU awk and 19.14× macOS awk. At 8 jobs, 3.52× GNU awk and 16.90× macOS awk. At 16 jobs, 3.45× GNU awk and 18.03× macOS awk. At 30 jobs, 3.54× GNU awk and 18.33× macOS awk. 21 numbered lines in 112 MiB at one job, 87.4 files per second, 18.47× GNU cat + sed and 288.37× macOS cat + sed. 21 numbered lines in 112 MiB at one job, 73.9 files per second, 27.06× GNU nl + sed and 26.20× macOS nl + sed.](bench/counts.svg)

<!-- results -->

### File and process commands

Completed operations per second with one job. Each file contains 131,072 generated Rust declarations (7.375 MiB). The changed file differs by one byte on line 65,537. The unified diff uses the same two labels in every tool. **vs best** divides JUtils throughput by the highest measured competitor rate. A dash means no result.

| Operation | JUtils | macOS | GNU | uutils | Mixed | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `diff -q` equal | 429.4 | 297.9 | 302.1 | — | — | 1.42× |
| `diff -q` changed | 563.8 | 496.7 | 450.3 | — | — | 1.14× |
| `diff -u` changed | 378.1 | 56.7 | 188.0 | — | — | 2.01× |
| `ps` one PID | 705.6 | 985.0 | — | — | — | 0.72× |
| `cp -c` | 655.1 | 900.3 | 655.5 | 248.1 | — | 0.73× |
| `mkdir` | 731.9 | 1,078.1 | 806.8 | 288.2 | — | 0.68× |
| `rm -f` | 717.6 | 1,013.2 | 800.3 | 281.8 | — | 0.71× |
| `mkdir` × 32 paths | 481.4 | 577.5 | 511.3 | 230.8 | — | 0.83× |
| `rm -f` × 32 paths | 475.2 | 440.4 | 505.9 | 231.4 | — | 0.94× |
| Stage and clean up | 96.1 | 116.0 | — | — | — | 0.83× |
| Review six reads | 304.6 | 13.1 | — | — | 56.2 | 5.42× |

**Review six reads** compares two equal files, checks the runner’s PID, reads the first and last five lines, counts lines and searches for one symbol. JUtils runs one batch. macOS launches six tools. Mixed uses GNU diff and ripgrep with macOS `ps`, `head`, `tail` and `wc`.

**Stage and clean up** creates a directory, requests a clone, compares the files, checks the PID and removes the copy. Both variants launch five commands. Cleanup removes the directory outside the timer. The copy tests request `cp -c` on macOS and `--reflink=always` from GNU and uutils. The runner verifies contents, without checking shared disk extents.

### Concurrent file and process commands

The first three columns show JUtils operations per second. The remaining columns describe **30 jobs**. CPU is mean user and system time across the children of one operation. Multiplying CPU seconds by throughput estimates busy cores. Peak memory is the largest RSS of one child.

| Operation | 8 jobs | 16 jobs | 30 jobs | vs best | p95 ms | CPU ms | Cores | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `diff -q` equal | 1,971.3 | 2,380.0 | 2,452.9 | 3.86× | 15.93 | 3.21 | 7.87 | 1.77 |
| `diff -q` changed | 2,424.4 | 2,901.5 | 3,105.9 | 2.62× | 13.78 | 2.45 | 7.61 | 1.81 |
| `diff -u` changed | 1,792.9 | 2,120.6 | 2,159.7 | 2.28× | 19.61 | 3.51 | 7.59 | 2.20 |
| `ps` one PID | 3,368.8 | 3,892.5 | 4,004.4 | 0.77× | 11.00 | 1.73 | 6.94 | 1.83 |
| `cp -c` | 2,745.0 | 3,405.7 | 3,697.5 | 0.91× | 10.18 | 1.78 | 6.59 | 1.53 |
| `mkdir` | 3,355.8 | 3,279.3 | 3,661.0 | 0.78× | 10.65 | 1.77 | 6.49 | 1.52 |
| `rm -f` | 3,244.1 | 3,741.0 | 3,974.7 | 0.89× | 11.43 | 1.72 | 6.82 | 1.52 |
| `mkdir` × 32 paths | 1,518.3 | 1,519.3 | 1,312.9 | 1.02× | 37.14 | 5.37 | 7.05 | 1.53 |
| `rm -f` × 32 paths | 1,313.9 | 1,565.9 | 1,402.0 | 0.88× | 33.08 | 4.86 | 6.82 | 1.53 |
| Stage and clean up | 366.5 | 417.8 | 435.2 | 1.06× | 89.26 | 9.89 | 4.30 | 1.83 |
| Review six reads | 1,299.3 | 1,515.9 | 1,546.2 | 5.35× | 25.78 | 5.20 | 8.05 | 2.05 |

The [agent runner](bench/agents.rs) checks output, diagnostics and exit status, including status 1 for a difference. Every write gets a private directory. Five shuffled batches collected 50, 80, 160 and 300 samples per variant at the four widths. Timing includes launches and draining stdout. The [CSV](bench/m4-agents.csv) records one preliminary single-job timing per variant in `first_ms`, repeated at all widths. This probe uses normal OS caches.

### Agent workflows

The [workflow benchmark](bench/m4-tools.csv) models an existing checkout with one tracked edit and three untracked files. The [fresh checkout control](bench/m4-git-created.csv) keeps the original creation times so Git may need to check the contents of recently indexed files. At 30 jobs the fresh checkout reached **91.9 workflows/s** with batching and **53.4/s** with macOS tools and Apple Git (**1.72×**). The p95 time per workflow was 479 ms versus 849 ms.

Each file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The first two rate columns cover these seven operations. The remaining rates include the two Git reads, which JUtils runs through `apple-git`. Rates are completed workflows per second. The last column shows p95 latency for all nine operations.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21.0 | 452.6 | 13.2 | 15.4 | 48.9 | 3.70× | 21.0 ms |
| 8 | 100.4 | 2,009.8 | 62.5 | 77.4 | 233.6 | 3.74× | 36.2 ms |
| 16 | 108.5 | 2,194.7 | 67.5 | 81.3 | 249.8 | 3.70× | 67.4 ms |
| 30 | 112.2 | 2,321.7 | 68.7 | 83.4 | 245.3 | 3.57× | 182.4 ms |

### Path checks in one process

Each run calls `pwd -P`, `realpath`, `readlink`, `stat`, `dirname` and `basename` in order. JUtils runs one batch. The other columns use six separate executables, including external `pwd`. For a single working-directory check, use the shell builtin. Rates are completed sets per second and p95 is in milliseconds.

| Jobs | JUtils | BSD | GNU | uutils | vs best | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 699.8 | 177.8 | 137.5 | 49.1 | 3.94× | 1.50 ms |
| 8 | 3,374.3 | 884.2 | 693.4 | 259.7 | 3.82× | 2.52 ms |
| 16 | 3,543.8 | 979.1 | 747.3 | 297.0 | 3.62× | 5.33 ms |
| 30 | 3,850.0 | 919.1 | 747.0 | 256.9 | 4.19× | 10.74 ms |

### Repository traversal

One job, in operations per second. The first six rows are the individual checks in the batch above. `code.link` points to `code` (1.75 MiB). GNU and uutils use `stat -c %s` for the same byte count. For single path checks, macOS frequently wins on launch time.

The [directory benchmarks](bench/m4-discovery.csv) use a small tree of 512 files and a larger one with 16,384 files across 16 workspaces and 128 crates. The larger tree contains 4,096 Rust files and 128 manifests. **Search** uses single-threaded fd with hidden entries, no ignore rules and case-sensitive filename filters. It uses ripgrep for the numbered literal search on `logs` (112 MiB), with configuration, color, headings and filename prefixes disabled. That row compares one explicit JUtils batch stage with ripgrep and BSD and GNU grep. The last two rows compare fused excerpts with two-process pipelines using the same flags and full input. All results are checked before timing.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `pwd -P` | 726.0 | 1,088.9 | 825.7 | 290.9 | — | 0.67× |
| `realpath code.link` | 708.5 | 1,085.3 | 816.1 | 287.6 | — | 0.65× |
| `readlink code.link` | 723.0 | 1,013.8 | 823.0 | 288.7 | — | 0.71× |
| `stat -f %z code` | 711.3 | 981.5 | 796.3 | 278.5 | — | 0.72× |
| `dirname tree/file123.rs` | 716.9 | 1,100.3 | 826.3 | 289.2 | — | 0.65× |
| `basename -s .rs tree/file123.rs` | 711.0 | 1,093.2 | 836.7 | 283.0 | — | 0.65× |
| `ls -a tree` | 628.0 | 647.5 | 565.9 | 236.0 | — | 0.97× |
| `nl -ba code` | 434.0 | 153.1 | 131.8 | 193.1 | — | 2.25× |
| `batch rg -nF needle logs` | 69.5 | 2.003 | 19.1 | — | 58.2 | 1.20× |
| `find tree -type f -name '*.rs'` | 610.4 | 655.3 | 577.9 | — | 226.5 | 0.93× |
| `find project -name '*.rs' -type f` | 135.1 | 53.9 | 102.4 | — | 72.3 | 1.32× |
| `find project -type f -name Cargo.toml` | 139.2 | 58.5 | 108.4 | — | 77.6 | 1.28× |
| `pipe cat -n logs :: sed -n 1900000,1900020p` | 87.4 | 0.303 | 4.731 | — | — | 18.47× |
| `pipe nl -ba logs :: sed -n 1900000,1900020p` | 73.9 | 2.820 | 2.730 | — | — | 26.20× |

### Pipeline throughput

The runner compares `cat code | grep -aF needle | wc -l` with `jutils pipe cat code :: grep -aF needle :: wc -l` on the same 1.75 MiB file. Both return the same count. JUtils handles all three stages in one process. The p95 columns show the time to finish one pipeline.

| Jobs | BSD runs/s | JUtils runs/s | vs BSD | BSD p95 | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 100.3 | 665.9 | 6.64× | 15.12 ms | 1.64 ms |
| 8 | 424.9 | 3,097.9 | 7.29× | 21.55 ms | 3.01 ms |
| 16 | 498.9 | 3,498.7 | 7.01× | 35.21 ms | 6.07 ms |
| 30 | 493.9 | 3,664.3 | 7.42× | 87.58 ms | 11.57 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 666.3 | 112.8 | 691.7 | — | 353.6 | 0.96× |
| `cut -d : -f 2 code` | 560.1 | 43.3 | 404.0 | 243.3 | — | 1.39× |
| `head -n 100 code` | 706.1 | 1,098.3 | 820.7 | 286.4 | — | 0.64× |
| `tail -n 100 code` | 709.0 | 1,029.8 | 785.8 | 286.2 | — | 0.69× |
| `cat code` | 670.0 | 992.1 | 777.9 | 279.3 | — | 0.68× |
| `sed -n 30,100p code` | 691.5 | 293.5 | 312.7 | — | — | 2.21× |
| `ls -1 tree` | 644.5 | 746.4 | 655.6 | 255.4 | — | 0.86× |
| `find tree -maxdepth 1 -type f -print` | 643.3 | 772.0 | 653.5 | — | 262.1 | 0.83× |
| `wc -l lines` | 513.8 | 112.6 | — | — | — | 4.57× |
| `sort code` | 323.5 | 118.2 | 137.8 | 167.4 | — | 1.93× |
| `uniq code` | 540.2 | 256.3 | 260.0 | 235.7 | — | 2.08× |
| `tr : , < code` | 663.9 | 19.8 | 428.9 | 286.5 | — | 1.55× |
| `awk '{print $1}' code` | 542.5 | 32.2 | 110.0 | — | — | 4.93× |

### Filtering and deduplication

Files per second at one job. The filter scans 112 MiB of source (`logs`), with 16,640 matching records out of 2,097,152. The line numbering tests print all 524,288 lines in 28 MiB of source (`large`). The runner checks output against macOS before timing and drains stdout during timing.

Each list has 1.2 million paths and 512 distinct names. The [fixture generator](bench/plans.rs) groups consecutive copies in runs of 256 in `paths`. In `cycling`, it repeats the same 512 names in a fixed order. In `shuffled`, it redistributes the exact same entries with a seeded shuffle. Compare the cycling and shuffled rows for each tool to see how input order affects throughput.

The [first-seen example](#deduplicate-a-path-list) streams the list with awk. On these inputs `sort -u` reads the whole file into memory. The final column shows JUtils peak resident memory across [ten runs](bench/m4-selectors.csv).

| Command | JUtils | BSD | GNU | uutils | vs best | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '/needle/' logs` | 76.6 | 0.446 | 6.270 | — | 12.21× | 2.97 |
| `awk '/needle/ {print $2}' logs` | 81.3 | 0.450 | 6.275 | — | 12.95× | 2.38 |
| `awk '/needle/ {n++} END {print n+0}' logs` | 81.6 | 0.451 | 6.334 | — | 12.88× | 2.03 |
| `awk '!seen[$0]++' paths` | 278.3 | 2.361 | 10.6 | — | 26.16× | 2.20 |
| `sort -u paths` | 163.6 | 7.711 | 26.2 | 35.1 | 4.66× | 22.58 |
| `sort -u cycling` | 215.7 | 3.616 | 18.1 | 16.8 | 11.94× | 22.30 |
| `awk '!seen[$0]++' cycling` | 205.7 | 2.267 | 8.674 | — | 23.71× | 2.20 |
| `sort -u shuffled` | 48.9 | 4.486 | 15.0 | 15.2 | 3.22× | 22.59 |
| `awk '!seen[$0]++' shuffled` | 55.6 | 2.274 | 8.274 | — | 6.72× | 2.20 |
| `cat -n large` | 85.0 | 1.291 | 34.5 | 60.9 | 1.40× | 2.05 |
| `nl -ba large` | 66.4 | 11.6 | 10.2 | 38.6 | 1.72× | 30.02 |
| `uniq -c paths` | 212.5 | 16.4 | — | — | 12.99× | 22.34 |

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` and `logs` files repeat that source to reach 28 MiB and 112 MiB. The `lines` and `dense-log` stress tests contain 10,000,000 and 41,943,040 empty lines respectively.

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 655.9 | 34.3 | 180.0 | — | 3.64× |
| `sed -n '$=' code` | 641.3 | 196.9 | 260.5 | — | 2.46× |
| `grep -c '^' code` | 659.4 | 369.9 | 465.0 | 289.9 | 1.42× |
| `awk 'END {print NR}' lines` | 448.0 | 2.064 | 6.583 | — | 68.05× |
| `sed -n '$=' lines` | 460.7 | 1.005 | 4.042 | — | 113.99× |
| `grep -c '^' lines` | 474.0 | 2.848 | 6.231 | 6.820 | 69.51× |
| `grep -i NeEDLe code` | 618.0 | 33.9 | 483.2 | 319.0 | 1.28× |
| `grep -ic NeEDLe large` | 207.7 | 2.419 | 100.5 | 134.8 | 1.54× |
| `awk 'END {print NR}' logs` | 87.5 | 0.547 | 11.3 | — | 7.72× |
| `sed -n '$=' logs` | 88.9 | 4.220 | 6.207 | — | 14.33× |
| `grep -Fc needle logs` | 83.2 | 1.977 | 28.3 | 71.9 | 1.16× |
| `grep -c '^$' lines` | 440.6 | 2.873 | 6.300 | 6.915 | 63.71× |
| `sed -n '$=' dense-log` | 200.1 | 0.223 | 0.928 | — | 215.66× |

### Record excerpts and anchors

Files per second at one job. The 112 MiB log has 2,097,152 records. The 28 MiB file (`large`) repeats the source fixture 16 times. The final-line test uses 10 million blank lines (`lines`). All variants read through EOF.

| Command | JUtils | BSD | GNU | ripgrep | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'NR>=1900000 && NR<=1900020' logs` | 91.3 | 0.540 | 6.953 | — | 13.13× |
| `awk 'NR==30000 {print $2}' code` | 677.1 | 32.7 | 164.0 | — | 4.13× |
| `awk '{n+=NF} END {print n+0}' large` | 254.9 | 2.221 | 14.6 | — | 17.43× |
| `awk 'END {print $0}' large` | 305.5 | 2.228 | 38.7 | — | 7.88× |
| `sed -n '$p' lines` | 492.1 | 0.978 | 3.975 | — | 123.81× |
| `sed -n '/^needle/p' large` | 247.7 | 10.0 | 21.9 | — | 11.30× |
| `grep -c '^needle' logs` | 83.7 | 3.695 | 32.9 | 70.9 | 1.18× |

### Field lookups and line numbers

Operations per second at one job. Input sizes are 112 MiB for `logs`, 28 MiB for `large`, 1.2 million entries for `paths` and 8,192 files for the directory `wide`. The search column compares against ripgrep for grep and fd for find. The runner drains stdout for every variant.

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '$1 == "needle" {print $2}' logs` | 79.0 | 0.537 | 4.794 | — | — | 16.48× |
| `awk '$1 == "needle" {n++} END {print n+0}' large` | 218.7 | 2.166 | 17.7 | — | — | 12.34× |
| `awk '/needle/ {print NR}' large` | 198.4 | 1.809 | 22.4 | — | — | 8.84× |
| `sed -n '/^needle/=' large` | 216.2 | 9.852 | 22.1 | — | — | 9.78× |
| `grep -n needle logs` | 69.5 | 1.961 | 19.0 | — | 58.0 | 1.20× |
| `grep -Fxc src/module_7.rs paths` | 269.1 | 3.624 | 140.4 | — | 178.1 | 1.51× |
| `ls -1A wide` | 234.1 | 117.3 | 181.2 | 115.0 | — | 1.29× |
| `find wide -maxdepth 1 -type f -print` | 278.0 | 163.5 | 231.8 | — | 120.5 | 1.20× |

For [numbered fixed-string searches](bench/m4-sparse.csv) at 30 jobs, JUtils scanned **1,448 path lists/s** with a peak of **2.25 MiB** per process. GNU grep handled 3,435/s, ripgrep 1,044/s and macOS grep 23/s. Each invocation ran `grep -Fn src/module_7.rs paths` against 1.2 million paths in groups of 256. JUtils reads blocks, counts skipped lines and keeps only the matching output until the entire input passes its text checks.

### Record lengths

Files per second at one job. The `diagnostics` fixture contains 1,048,576 generated rows, including empty lines, UTF-8 messages and 4,096 lines over 120 bytes. The last three rows repeat the byte total on the standard 1.75 MiB, 28 MiB and 112 MiB source files to show how startup affects throughput. All variants read to EOF. The runner checks each answer against macOS awk and drains stdout during timing.

| Command | JUtils | BSD | GNU | vs best |
| --- | ---: | ---: | ---: | ---: |
| `awk 'length($0)>120 {print NR}' diagnostics` | 182.3 | 2.418 | 11.9 | 15.34× |
| `awk 'length>120 {n++} END {print n+0}' diagnostics` | 196.5 | 2.433 | 11.9 | 16.47× |
| `awk '{if(length>max)max=length} END {print max+0}' diagnostics` | 239.2 | 2.423 | 11.7 | 20.37× |
| `awk '{n+=length($0)} END {print n+0}' diagnostics` | 258.9 | 2.404 | 12.9 | 20.08× |
| `awk '{n+=length($0)} END {print n+0}' code` | 629.7 | 32.9 | 137.7 | 4.57× |
| `awk '{n+=length($0)} END {print n+0}' large` | 231.5 | 2.078 | 20.7 | 11.20× |
| `awk '{n+=length($0)} END {print n+0}' logs` | 85.4 | 0.509 | 5.721 | 14.93× |

### Git throughput

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac. Both wrappers add launch overhead. Direct Xcode Git beat the `apple-git` wrapper on all ten single-job reads. If the project already uses the intended Git executable, call it directly.

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 100.6 | 236.2 | 170.5 | 208.3 | 151.6 |
| `diff -- code` | 62.4 | 96.9 | 83.2 | 104.5 | 89.8 |
| `log -1 --format=%s` | 110.4 | 278.6 | 197.0 | 240.3 | 174.1 |
| `show HEAD:code` | 100.4 | 227.6 | 169.7 | 203.3 | 151.3 |
| `grep -F needle -- code` | 94.1 | 197.4 | 154.5 | 199.1 | 150.7 |
| `cat-file -p HEAD:code` | 101.4 | 232.8 | 169.8 | 206.7 | 154.1 |
| `-C tree rev-parse --show-toplevel` | 117.2 | 332.8 | 222.4 | 290.6 | 193.6 |
| `-C tree ls-files` | 116.8 | 316.3 | 214.4 | 273.6 | 191.2 |
| `--no-pager ls-tree --name-only HEAD` | 111.5 | 281.0 | 198.9 | 243.3 | 174.7 |
| `blame -L 1,20 HEAD -- code` | 94.4 | 197.0 | 153.0 | 180.9 | 139.5 |

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 136.198 | 7.550 | 0.879 | 1.347 | 483.0 | 433.8 |
| 8 | 139.874 | 7.555 | 1.426 | 1.989 | 1,839.0 | 1,234.8 |
| 16 | 140.203 | 5.480 | 2.602 | 3.531 | 1,959.5 | 1,427.0 |
| 30 | 142.288 | 7.017 | 4.231 | 5.828 | 1,875.1 | 1,802.8 |

<!-- end results -->

[Files and processes](bench/m4-agents.csv) · [Tools and workflows](bench/m4-tools.csv) · [Path checks](bench/m4-navigation.csv) · [Recursive discovery](bench/m4-discovery.csv) · [Numbered output](bench/m4-numbered.csv) · [Counts and excerpts](bench/m4-counts.csv) · [Filters and paths](bench/m4-selectors.csv) · [Record excerpts](bench/m4-excerpts.csv) · [Lookups](bench/m4-lookups.csv) · [Record lengths](bench/m4-lengths.csv) · [Byte totals by size](bench/m4-length-scale.csv) · [Directories](bench/m4-directories.csv) · [Stress tests](bench/m4-dense.csv) · [Streaming counts](bench/m4-stream.csv) · [Startup](bench/m4-counts-startup.csv)

## How to reproduce

Build the [universal binary](#build-and-use), then run these commands from the project root. The Rust driver generates fixtures, checks results and times commands in one process. Use `--only` to run selected cases.

```sh
cargo build --locked --release --example benchmark
bench=target/release/examples/benchmark
export JUTILS="$PWD/dist/jutils"
"$bench" --agents --batches 5 --out target/m4-agents.csv
"$bench" --fresh-index --only git-status sequence --out target/m4-git-created.csv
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

For a benchmark refresh, provide `gdiff` and `rg` for the opening comparisons, replace the fifteen report CSVs in `bench/` together, update machine details and binary hashes, then run `target/release/examples/benchmark --report`. The [report generator](bench/report.rs) updates the opening comparisons, workflow summary, chart and tables under [Measurements](#measurements). `cargo test --locked --example benchmark` checks them against the CSVs.

<details>
<summary>Inputs, timing and competitor versions</summary>

The [Rust runner](bench/main.rs) uses seeded inputs and shuffles variant order. For the `previous` rows in the selector CSV, add `--baseline "$CONTROL"` to the `--selectors` command. Set `CONTROL` to the path of the universal binary built from [72811a5](https://github.com/JudeMurphy/JUtils/commit/72811a572361f61f14c09e3c496d89d0c2ffbbb1). Four regression checks use the same control. The control rows stay out of the comparison tables. At 30 jobs the numbered path search improved 2.17× against the control, with about 90% less peak memory. At one job the 200-launch checks showed a 2.8% throughput loss for `grep -aF` and a 0.4% loss for the awk field extraction.

```sh
"$bench" --baseline "$CONTROL" --jobs 1 --out target/m4-controls.csv \
  --only grep cut head tail cat sed ls find wc sort uniq tr awk
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only grep --out target/m4-grep-check.csv
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only awk --out target/m4-awk-check.csv
"$bench" --filters --batches 5 --baseline "$CONTROL" --only grep-number grep-path --out target/m4-sparse.csv
```

[Numbered search](bench/m4-sparse.csv) · [Utility controls](bench/m4-controls.csv) · [Fixed-string search check](bench/m4-grep-check.csv) · [First-field extraction check](bench/m4-awk-check.csv)

1. The [default suite](bench/plans.rs) creates a temporary Git repository with 512 files in `tree` and 16,384 pairs of generated records in `code`. Every 127th pair matches. It dates the 512 unchanged files to January 1, 2025 UTC before indexing, commits the fixture and appends one line to `code`. The untracked inputs are `empty`, `large` and `lines`. Git uses isolated configuration and disables optional locks for every variant.
2. The runner checks output, diagnostics and exit codes before timing. For `find` it compares the same pathnames with duplicates, allowing different traversal orders. GNU and uutils versions of `wc` and `uniq -c` use different count padding and are excluded.
3. The [timing harness](bench/measure.rs) starts jobs together without a shell and uses the C locale. Each variant normally runs in three batches with at least two rounds per job and ten operations per batch. The dense, streaming and excerpt CSVs use one batch of ten launches each. The lookup and both record length CSVs use ten shuffled batches of one launch. The directory CSV uses ten batches of ten launches. An explicit `--rounds` sets the launches per job in each batch. Discovery and selector cases use five shuffled batches of two launches each. Numbered excerpts use five batches of one launch. The counter, selector, excerpt, lookup, traversal and record length suites drain stdout through a pipe. Other tests use `/dev/null`, which can allow shortcuts.
4. Rates divide completed operations by total elapsed batch time. Ratios use the CSV rates before display rounding. p95 uses nearest rank. The CSVs include per-operation elapsed time, mean child CPU time and maximum single-child RSS. Divide samples by operations per second for total measured wall time. Small differences can reflect noise.
5. The [startup test](bench/main.rs) runs 20 pairs per concurrency, first on a fresh copy written with `F_NOCACHE` and then on the same path. This approximates a cold executable. System caches remain in place.

Git may check file contents again when a file and the index share a timestamp. The [creation-time control](bench/m4-git-created.csv) retains all `git-status` and `sequence` rows from a run without the fixed file times. Use `--fresh-index` as shown above. Whether the timestamps coincide depends on when the run starts. JUtils leaves repository timestamps alone.

The driver finds optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or under `target/competitors/FORMULA/VERSION/bin`. The build used Xcode 26.4 and SDK 26.4. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, diffutils 3.12, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

</details>

## Verification

Run from the checkout after building `dist/jutils` with the release script.

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --bin jutils --examples
JUTILS=dist/jutils DIFF_CASES=2000 cargo test --locked --test inspect --test mutations
JUTILS=dist/jutils FUZZ=125 SEED=4903 cargo test --locked --test differential --test directory
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 cargo test --locked --test differential --test directory
```

[Comparison tests](tests/inspect.rs) exercise binary input, partial records, repeated lines, insertions, deletions, PID formats and concurrent readers. [Filesystem tests](tests/mutations.rs) compare macOS output, error status, tree contents, modes, ACLs and extended attributes under a restrictive umask. They also check that compound commands reject writes.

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
