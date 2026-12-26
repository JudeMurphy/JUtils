<h1 align="center">
  <img src="docs/images/jutils.webp" width="100%" alt="JUtils — 26 CLI tools for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#build-and-use">Install</a> ·
  <a href="#mcp-for-codex-and-claude-code">MCP</a> ·
  <a href="#git-and-agents">Agent skill</a> ·
  <a href="#measurements">Benchmarks</a>
</p>

**26 command-line tools in Rust for Intel and Apple Silicon Macs.** Extract a log excerpt, search hundreds of terms in one pass or trace a call chain from Codex or Claude Code.

![331.33× vs macOS cat + sed. 21 numbered lines from 112 MiB  ·  1 job. JUtils led in 70 of 90 vs macOS tools (median 16.85×), 63 of 81 vs GNU tools (median 3.40×), 28 of 28 vs uutils (median 2.53×), 11 of 11 vs ripgrep (median 1.59×), 5 of 5 vs fd with one thread (median 2.39×). Each bar shows the share of matched tests with higher JUtils throughput.](docs/images/compare.svg)

At 30 concurrent jobs, [batching seven file operations](#agent-workflows) delivered **19.86×** the throughput of separate macOS tools. Adding Git status and diff brought the ratio to **3.63×**. The [macOS tools](#file-and-process-commands) won for individual `ps`, `mkdir`, `cp` and `rm` calls.

<details>
<summary><strong>Compare eight workloads and see how the chart was calculated</strong></summary>

| M4 MacBook Air | JUtils | Relative throughput |
| --- | ---: | --- |
| [Unified diff, one changed line](#file-and-process-commands) | **406.2 files/s** | 7.03× macOS diff · 2.16× GNU diff |
| [Number a 21-line excerpt in 112 MiB](#repository-traversal) | **87.8 files/s** | 331.33× macOS cat + sed · 18.54× GNU cat + sed |
| [Deduplicate 1.2M paths, cycling](#filtering-and-deduplication) | **212.5 files/s** | 57.69× macOS sort · 11.87× GNU sort |
| [Deduplicate 1.2M paths, shuffled](#filtering-and-deduplication) | **48.7 files/s** | 10.62× macOS sort · 3.30× GNU sort |
| [Six path checks, 30 jobs](#path-checks-in-one-process) | **4,020.9 runs/s** | 4.37× macOS utilities |
| [Review six reads, 30 jobs](#concurrent-file-and-process-commands) | **1,539.3 runs/s** | 18.99× macOS tools · 5.44× GNU diff, ripgrep and four macOS tools |
| [Seven file reads, 30 jobs](#agent-workflows) | **2,180.8 runs/s** | 19.86× macOS utilities |
| [Inspect files and Git, 30 jobs](#agent-workflows) | **249.4 runs/s** | 3.63× macOS tools and Apple Git |

The first four rows use one job. The rest show combined throughput at 30 jobs. Both `sort -u` cases use the same paths in different orders. The [six-read review](#file-and-process-commands) compares files, checks a process, previews both ends of a file, counts lines and searches for a symbol.

The **331.33×** result is specific to [numbering a short excerpt](bench/m4-numbered.csv). JUtils completed 87.802 files/s, macOS `cat -n | sed -n` completed 0.265 and the GNU pipeline completed 4.736. All three read the full 112 MiB. The [traversal tests](#repository-traversal) use the same line range and verify output.

The chart covers every matching one-job case in the [report’s 14 throughput CSVs](bench/report.rs). Pair the `JUtils` row with each listed competitor by case, divide the two `per_sec` values and take the median of the ratios. Count a lead when the rate is higher. Each case has equal weight. Small leads can reflect noise. The sets differ by competitor. The ripgrep tests cover 11 searches of explicit inputs. The five fd tests use one thread, with hidden files included and ignore rules off. [Git reads](#git-throughput) and [worker comparisons](#session-throughput) are separate.

The [CLI build](bench/m4-SHA256SUMS) comes from [70553c6](https://github.com/JudeMurphy/JUtils/tree/70553c66e6840ee3e208ae05b28b3d1e607946c5). The [worker build](bench/m4-core-SHA256SUMS) comes from [ff3fc48](https://github.com/JudeMurphy/JUtils/tree/ff3fc48e4d1b3e9595c3093e0112d531d065108a). [Reproduce the tests](#how-to-reproduce).

</details>

## Agent sessions

For repeated reads, keep one [`jutils-agent`](docs/worker.md) running in the approved project. It groups identical reads within a call and reads a small file once for compatible previews, counts and searches. Each new request checks the filesystem again. [Configure Codex or Claude Code](docs/worker.md#codex-and-claude-code) for the optional read-only MCP tools, or send JSON lines directly.

```sh
./dist/jutils-agent <<'READS'
{"id":1,"reads":[["index","files","src","agent"],["index","lines","src","fn serve(","agent.rs"]]}
{"id":2,"reads":[["head","-n","3","src/main.rs"],["wc","-l","src/main.rs"],["grep","-Fn","mod files","src/main.rs"]]}
READS
```

Every read has its own status. Combine only independent reads that share the same approvals, working directory and sandbox. The worker accepts relative paths to physical files and rejects symlinks, writes and shell programs. Its literal index includes hidden and ignored files and excludes `.git`. Use ripgrep for ignore-aware searches. Close stdin to release the session.

### MCP for Codex and Claude Code

[Enable the read-only server](docs/worker.md#codex-and-claude-code) for one approved project. Configure it separately from the [agent skill](#git-and-agents). After an upgrade, reconnect the client to load the new tool schema.

| Goal in this checkout | MCP tool | Arguments |
| --- | --- | --- |
| Trace one function | `jutils_understand` | `{"root":"src","query":"context_row"}` |
| Trace two functions in one scan | `jutils_understand` | `{"root":"src","query":["context_row","with_sources"]}` |
| Preview a file and count lines | `jutils_read` | `{"reads":[["head","-n","5","src/main.rs"],["wc","-l","src/main.rs"]]}` |
| Search up to 512 literals | `jutils_read` | `{"reads":[["index","many","src","fn request","fn worker"]]}` |

A string query returns one context object. An array of 1–128 queries shares one check of the source files and returns ordered rows. Inspect each row even when `isError` is true. Send a fresh request after edits. Use [mixed reads](docs/worker.md#code-context) for different directories or older servers. Git and shell commands require separate authorization outside MCP.

On the M4, the server used **19.84 MiB median peak memory** for a [14 MiB MCP reply](docs/worker.md#large-replies), **37.8% less** than `ff3fc48` with identical bytes. This measures a large binary read over stdio.

### Code context

Start with a function name or keywords. One call returns definitions, snippets of directly called functions, references, callers, imports and candidate tests. The worker reopens source files on each request and reuses parses only after checking the contents. Rust, Python, JavaScript, JSX, TypeScript and TSX are supported.

```sh
./dist/jutils understand --root src context_row
./dist/jutils search-many --root src -- 'fn request' 'fn serve' 'fn worker'
# Use only in an approved checkout with trusted Git configuration and helpers.
./dist/jutils impact --git /usr/bin/git --root src
```

Treat [syntax matches and test suggestions](docs/worker.md#code-context) as leads. Check `parse_errors`, `truncated` and `omitted`. Use `--full` or `"full":true` when needed. Verify the source and run the required tests. Git impact compares with `HEAD` and includes non-ignored untracked paths. Only the CLI and an explicitly Git-enabled raw session can request it.

[JBash sessions](https://github.com/JudeMurphy/JBash/blob/main/docs/session.md) and [JTerm background jobs](https://github.com/JudeMurphy/JTerm/tree/main/Tools/Jobs) can load the same [JCore library](docs/worker.md#embed-jcore) for in-process reads. Hosts may share indexes within one process and permission scope. No system service is installed.

### What changed for a coding agent?

In [four live Codex tasks](docs/tasks.md), both modes proposed the correct edit every time. Asking Codex to use context lookup took **47.038 s** total against **37.407 s** with shell reads, **25.7% longer**. The five-file fixture favored direct reads. One trial per task includes model and service latency. Use context when an unfamiliar code path would otherwise require following several references. A faster local read does not guarantee a faster agent turn.

### Session throughput

![JUtils reviews with 100 simultaneous workers compared with JUtils batch and macOS utilities. See the rates and ratios below.](bench/sessions.svg)

Requests per second on the M4, including startup and shutdown. The last column compares total throughput with the indicated alternative at 100 sessions. Below 1× the alternative was faster.

<details>
<summary><strong>Compare all 11 workloads at 1, 8, 16, 30 and 100 sessions</strong></summary>

| Task | 1 | 8 | 16 | 30 | 100 | Ratio at 100 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| First three lines | 6,364.9 | 6,473.6 | 11,366.7 | 11,313.6 | 12,218.8 | 2.43× macOS head |
| Five file reads | 6,378.2 | 10,446.9 | 12,431.7 | 13,080.4 | 13,210.3 | 3.69× JUtils batch |
| List 128 paths | 6,587.0 | 10,161.5 | 11,389.5 | 12,500.0 | 12,669.0 | 4.22× ripgrep |
| One literal | 867.7 | 1,103.2 | 1,082.6 | 1,125.5 | 1,141.7 | 1.09× ripgrep |
| Eight literals | 814.9 | 1,101.8 | 1,101.3 | 1,117.6 | 1,137.8 | 1.11× ripgrep |
| 256 literals | 510.0 | 1,092.4 | 1,076.0 | 1,130.7 | 1,142.3 | 1.30× ripgrep |
| Code context | 418.6 | 764.4 | 847.2 | 892.9 | 941.3 | 2.06× fresh JUtils |
| Eight code lookups | 515.5 | 856.2 | 879.7 | 925.6 | 929.7 | 6.55× separate worker requests |
| Git impact | 83.0 | 293.5 | 315.1 | 320.9 | 315.3 | 1.39× fresh JUtils |
| Check eight objects | 208.8 | 869.8 | 945.9 | 945.4 | 930.9 | 0.94× Git batch |
| Five reads + status + diff | 144.9 | 324.9 | 320.9 | 318.0 | 325.2 | 1.24× macOS + Git |

</details>

A review runs `head`, `wc -l`, `grep -Fn`, `tail` and `sed` on one 4 KiB file. At **100 sessions** the worker delivered **12.00×** the throughput of the five macOS commands (1,100.7 reviews/s). Warm p95 was 6.37 ms for the worker, 50.58 ms for a JUtils batch and 152.63 ms for macOS.

With **one session**, median review latency was 1.52 ms on the worker’s first request and **23.12 µs** on repeat requests. The warm medians were 1.71 ms for JUtils batch and 5.10 ms for macOS. The **220.60×** warm latency ratio against macOS applies only to this repeated read set. Launching a new worker for every request loses the reuse benefit.

For **eight distinct symbols**, one grouped worker request delivered **6.55×** the throughput of eight sequential requests to the same worker at 100 sessions. Warm p95 for the complete set fell from 884.54 ms to 121.77 ms. The grouped request checks the files once, then runs all eight queries against the verified bytes.

For **code context**, warm p95 at 100 sessions was 90.96 ms versus 346.95 ms for a fresh CLI. Git’s own batch check had higher throughput for eight objects. For the checkout workflow, first-request p95 reached 965 ms versus 745 ms for macOS tools and Git. Check [worker timings](bench/m4-sessions.csv), [search and context timings](bench/m4-core.csv) and [how to reproduce them](#how-to-reproduce) before choosing a route.

## Build and use

JUtils is experimental. The CLI exits after each command. The optional worker runs only while its caller keeps the session open. Neither installs hooks or changes global settings.

Install rustup and Xcode or the Command Line Tools on macOS. The checkout pins [Rust 1.100.0](rust-toolchain.toml).

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo build --locked --release
./target/release/jutils --help
./target/release/jutils-agent --help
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
| `dist/jutils` · `dist/jutils-agent` · `dist/libjcore.dylib` | Universal Mach-O | Both slices and signatures checked. Executed on M4. |
| `dist/jutils-aarch64` · `dist/jutils-agent-aarch64` · `dist/libjcore-aarch64.dylib` | Apple Silicon | Executed on M4. |
| `dist/jutils-x86_64` · `dist/jutils-agent-x86_64` · `dist/libjcore-x86_64.dylib` | Intel | Cross-built and signature checked. Intel execution pending. |

The CLI, worker and library each embed the syntax grammars. Each universal file occupies about 11 MiB. Both slices target macOS 11.0 or newer without Rosetta. Testing covered macOS 26.6.2 on an M4 MacBook Air. Older systems, M3 Ultra, other Apple Silicon and Intel Macs remain unverified.

The [release script](scripts/release.sh) remaps build paths and sets a content-derived Mach-O UUID before local signing. Two build directories on the same toolchain produced identical [hashes for all nine files](bench/m4-core-SHA256SUMS). Ad-hoc signatures provide no developer identity or notarization.

</details>

### Inspect a checkout

Run these examples from the JUtils checkout. The physical walk includes hidden and ignored files and skips symlink targets. For an ignore-aware list, use `rg --files -g '*.rs' src` instead.

```sh
J=./target/release/jutils

# Save all Rust source paths, including names with spaces or newlines.
"$J" find src -name '*.rs' -type f -print0 > target/rust-files.nul

# Print 21 lines with their original numbers.
"$J" pipe cat -n src/main.rs :: sed -n 40,60p

# Count lines containing the literal text "fn ".
"$J" pipe grep -aF 'fn ' src/main.rs :: wc -l

# Collect the working directory, file size, first five lines and line count.
"$J" batch pwd -P ::: stat -f '%N %z' src/main.rs \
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

On macOS a matching [JBash](https://github.com/JudeMurphy/JBash) build links the read-only `reads/` crate from this checkout. With captured output, `jbash -c 'jutils batch head -n 2 README.md ::: wc -l README.md'` can run without starting a child. The shell checks the executable on every call. Older binaries, wrappers, unsupported forms and mutations still run separately. Use `jbash --no-fuse` for process-level auditing.

A literal grep that encounters binary data or invalid text after opening a file rewinds that descriptor for native grep. This preserves the original file and its display name across replacement or removal.

**Standalone commands fall back to the macOS utility** when JUtils cannot handle the requested form. This includes most nonliteral regular expressions, complex programs and most terminal formatting. Delegation adds startup time. For GNU behavior, `jutils --gnu sort ...` runs `gsort` from PATH. The prefix also works for `diff`, `cp`, `mkdir` and `rm`. Neither `ps` nor `rg` has a GNU mode. `jutils rg` uses ripgrep on PATH for fallback. A missing executable returns 127.

The Rust paths below normally expect one regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset. JUtils selects compatible operations automatically. Paths, supported find and process queries, numbered excerpts, byte cuts, line ranges, copies, byte and line counts, and case-sensitive literal searches work in UTF-8 locales. Fixed-string grep matches valid UTF-8 bytes without normalization. For example, `grep -n -F 'café' notes` and `grep -nF 'café' notes` use the same search. In UTF-8 locales invalid text, NUL bytes and case folding go to native grep or stop a batch before printing that stage. Other optimized operations require C or POSIX semantics. Use `LC_ALL=C` only when byte semantics are appropriate. Standalone commands retain native fallback and batches stop on unsupported stages.

When adding an optimization, select it automatically for compatible inputs. Include a test in `tests/differential.rs` covering ordinary invocation, the accelerated path and any locale-sensitive fallback.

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
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. Use `-F`, `-Fn`, `-nF`, `-F -n` or `-n -F` on bounded text or for sparse output. `-Fc` and `-cF` stream counts. |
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

**Streaming counts** in `grep`, `sed` and `awk` accept files larger than 32 MiB. They wait for EOF before printing. Standalone commands delegate on a NUL byte or a record over 32 MiB including its newline. The limit of 2,147,483,647 applies to matches for literal searches and input records for line counters. Field and byte totals delegate above 2⁵³. In C and POSIX locales explicit `grep -aF` variants treat binary data as text and skip these limits.

**Filtered awk and sed output** uses the same record checks and delays writes until EOF. Non-inverted grep can stream inputs from 128 KiB when the largest possible result fits the output limit. It also streams files larger than 32 MiB. Up to 32 MiB of results can be returned, with a limit of 2,147,483,647 input records for numbered results. Numeric awk ranges buffer only the selected records, up to 32 MiB. This keeps native fallback possible even if binary data appears late in a file.

**Deduplication** with `awk '!seen[$0]++'` or large `sort -u` streams complete records, retaining at most 262,144 distinct lines and 16 MiB of key bytes. Each record must fit within 32 MiB and contain no NUL. Larger sets delegate when invoked separately.

### Read several forms in one call

Use captured output for the fast paths. The CLI, batch, agent and `jutils_read` share the following read operations. The agent and MCP still require physical paths inside the session root.

| Example | Limits and fallback |
| --- | --- |
| `grep -nE '^Error\|failed$' log`, `grep -F -e foo -e bar log` | One text file, up to 128 literal alternatives with optional anchors for ERE. Flags include `-n`, `-v`, `-c`, `-h` and byte-locale `-i`. Expressions such as `a.*b` use native grep. |
| `shasum -a 256 a b` | Streams regular files through macOS CommonCrypto. Other algorithms delegate. |
| `sed -n '10,20p;15p' log`, `sed -n -e 1p -e 3,5p log` | Decimal addresses in input order. Overlaps print once per matching command. Relative addresses delegate. |
| `head -6 log`, `tail -1 log`, `wc -l a b` | Positive short counts without leading zeros. Multiple paths print the BSD total. |
| `ls -t src` | Byte locale, one physical directory, no color overrides. Use standalone `ls -l` or `ls -ld` for long listings. |

Other bounded reads include `date -u +%Y-%m-%d`, `rev file` and, in byte order, `comm -23 left right` on sorted newline-terminated text. Uncertain forms such as timezone names and unterminated sort input on a 4 KiB boundary delegate or stop a batch. A batch never launches a fallback program.

### Replace exact text with the standalone CLI

Run `jutils replace notes.txt --files old.txt new.txt` or `jutils replace notes.txt < edits.json` with a JSON array such as `[{"old":"first","new":"second"}]`. Repeat `--files OLD NEW` for more pairs. All rules match the original UTF-8 text. Missing or ambiguous matches report counts and line numbers with status 1. Place `--all` after the target for all nonoverlapping matches. Links, directories, NUL bytes and overlapping edits are refused. Batch, the embedded library, the agent and MCP cannot invoke this write.

On macOS the CLI refuses multiple hard links. It locks the original and temporary files, copies and checks mode, owner, group, ACL, flags and extended attributes, then exchanges the two names atomically. Identical edits keep the original inode. Supply replacement newlines exactly as wanted. Other bytes, including CRLF and a missing last newline, stay intact.

The CLI verifies the displaced file against the original input. On a mismatch it swaps back and reports failure. If a further save or filesystem error prevents safe recovery, it reports the retained file path. A reader can see the proposed content before rollback. The locks are advisory. Avoid simultaneous edits from tools that ignore them. A writer with the old inode open can still write to that inode after verification and lose its edit when the last descriptor closes.

### Batch short reads

In `batch`, each command opens its named input afresh and shares one output buffer. JUtils concatenates the results byte for byte without adding separators. A nonzero status stops the batch, like shell `&&`. For example, a grep with no matches returns 1. Earlier output stays visible. Commands that read stdin advance the same stream.

Batch accepts UTF-8 arguments, the read-only Rust forms above, and the `pipe` grammar below. An empty stage, an unsupported standalone form, or an unavailable input for that form stops the batch with status 2. Use separate invocations for Git, GNU tools, broader BSD flags or operations that require separate approvals.

### Pipeline grammar

```sh
jutils pipe grep -aF needle code :: wc -l
jutils pipe cat code :: grep -aF needle
jutils pipe cat code :: grep -aF needle :: wc -l
jutils pipe nl -ba code :: sed -n 40,60p
jutils pipe cat -n code :: sed -n 40p
```

JUtils reads literal arguments without evaluating a shell. For supported regular files, it scans once. A search with no matches returns 1 on its own. A final count prints a BSD-formatted zero and returns 0.

For numbered excerpts, request one positive decimal line or an ascending inclusive range without leading zeros. JUtils counts newlines in blocks, copies only the requested lines and formats their original numbers. It still reads to EOF. Binary data, records or selections over 32 MiB and possible `nl` page delimiters use native stages.

In UTF-8 locales, optimized pipeline searches require valid UTF-8 text of at most 32 MiB without NUL bytes. Other searches, missing inputs and special files use native stages and the final stage’s status. Invalid shapes return 2. Keep ordinary shell pipelines for `pipefail`, per-stage statuses, option-like operands or other stages. Fused paths report midstream I/O failures directly, so their diagnostics or status can differ from a shell pipeline.

### Git and agents

The [JUtils skill](.agents/skills/jutils/SKILL.md) helps Codex and Claude Code trace related symbols, inspect files and batch compatible reads. See the [command guide](docs/agent-commands.md) for common tasks. Use [JBash](https://github.com/JudeMurphy/JBash#agent-skill) for shell control flow and opt-in pipeline fusion. Use [JTerm](https://github.com/JudeMurphy/JTerm#agent-skill) for a visible session, or `jterm-exec` when a noninteractive runner needs a JTerm entry point. Both agents share the same skill in this checkout. See [the worker guide](docs/worker.md) for stdio, MCP, per-read errors and explicit Git permissions.

| Agent | Example prompt |
| --- | --- |
| Claude Code | `/jutils Count lines containing "fn " in src/main.rs and show the first five lines.` |
| Codex | `$jutils Trace context_row and with_sources together. Check their callers and suggest relevant tests.` |

To adopt JUtils in another project, make the trusted binary available to the agent. Copy the [skill folder](.agents/skills/jutils) to `.claude/skills/jutils` for Claude Code or `.agents/skills/jutils` for Codex. For both, keep the Codex folder and the relative symlink `.claude/skills/jutils` → `../../.agents/skills/jutils` used here. Copying the link alone leaves it without a target. Remove the project skill entries to opt out.

#### Git routing

| Invocation | Git executable |
| --- | --- |
| `jutils git ...` | Git from PATH with the original arguments |
| `jutils apple-git ...` | Xcode Git for `status`, `diff`, `log`, `show`, `grep`, `cat-file`, `rev-parse`, `ls-files`, `ls-tree` or `blame`, optionally after `-C PATH` or `--no-pager` |
| `jutils apple-git ...` with other global options, mutations, other commands, missing Xcode Git or `DEVELOPER_DIR` set | `/usr/bin/git` |

Use `apple-git` only when `xcrun --find git` returns `/Applications/Xcode.app/Contents/Developer/usr/bin/git` and the agent permits it. See the [Git benchmarks](#git-throughput) for the cost of each route. Git handles history, filters, attributes, hooks, repository discovery, index updates and errors.

1. **Claude Code and Codex** — Request the exact executable and arguments in the project session. Preserve approval rules for every underlying operation. A blanket allow rule would also permit file removal, delegated Git mutations and awk programs.
2. **JBash** — From this checkout, run `jbash -c './target/release/jutils wc -l src/main.rs'`.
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

On an M4 MacBook Air, JUtils ran **48.6 nine-command workflows per second** at one job and **249.4** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.68× at one job** and **3.63× at 30 jobs**. [See the workloads](#agent-workflows) or [compare traversal commands](#repository-traversal).

<!-- end headline -->

The [universal binary](bench/m4-SHA256SUMS) ran natively on Apple Silicon. The bars measure `awk 'END {print NR}'` on 1.75 MiB of generated source. The panels compare numbered excerpts from 112 MiB of source. Each command selects lines 1,900,000 through 1,900,020 using `cat -n` or `nl -ba` followed by `sed -n`. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk. At 1 job, 3.58× GNU awk and 20.65× macOS awk. At 8 jobs, 3.52× GNU awk and 17.48× macOS awk. At 16 jobs, 3.31× GNU awk and 17.39× macOS awk. At 30 jobs, 3.53× GNU awk and 18.10× macOS awk. 21 numbered lines in 112 MiB at one job, 87.8 files per second, 18.54× GNU cat + sed and 331.33× macOS cat + sed. 21 numbered lines in 112 MiB at one job, 70.6 files per second, 25.96× GNU nl + sed and 23.76× macOS nl + sed.](bench/counts.svg)

<!-- results -->

### File and process commands

Completed operations per second with one job. Each file contains 131,072 generated Rust declarations (7.375 MiB). The changed file differs by one byte on line 65,537. The unified diff uses the same two labels in every tool. **vs best** divides JUtils throughput by the highest measured competitor rate. A dash means no result.

<details>
<summary><strong>View single-job rates and the best measured competitor</strong></summary>

| Operation | JUtils | macOS | GNU | uutils | Mixed | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `diff -q` equal | 436.6 | 306.4 | 308.4 | — | — | 1.42× |
| `diff -q` changed | 573.4 | 508.6 | 466.5 | — | — | 1.13× |
| `diff -u` changed | 406.2 | 57.8 | 187.7 | — | — | 2.16× |
| `ps` one PID | 717.4 | 1,017.2 | — | — | — | 0.71× |
| `cp -c` | 671.0 | 933.5 | 679.3 | 259.2 | — | 0.72× |
| `mkdir` | 710.8 | 1,033.5 | 767.4 | 271.5 | — | 0.69× |
| `rm -f` | 718.4 | 1,008.7 | 791.9 | 282.0 | — | 0.71× |
| `mkdir` × 32 paths | 484.5 | 576.2 | 506.8 | 230.4 | — | 0.84× |
| `rm -f` × 32 paths | 474.9 | 439.5 | 503.3 | 228.4 | — | 0.94× |
| Stage and clean up | 95.7 | 114.9 | — | — | — | 0.83× |
| Review six reads | 298.8 | 13.3 | — | — | 57.1 | 5.23× |

</details>

**Review six reads** compares two equal files, checks the runner’s PID, reads the first and last five lines, counts lines and searches for one symbol. JUtils runs one batch. macOS launches six tools. Mixed uses GNU diff and ripgrep with macOS `ps`, `head`, `tail` and `wc`.

**Stage and clean up** creates a directory, requests a clone, compares the files, checks the PID and removes the copy. Both variants launch five commands. Cleanup removes the directory outside the timer. The copy tests request `cp -c` on macOS and `--reflink=always` from GNU and uutils. The runner verifies contents, without checking shared disk extents.

### Concurrent file and process commands

The first three columns show JUtils operations per second. The remaining columns describe **30 jobs**. CPU is mean user and system time across the children of one operation. Multiplying CPU seconds by throughput estimates busy cores. Peak memory is the largest RSS of one child.

<details>
<summary><strong>Compare file operations at each job count</strong></summary>

| Operation | 8 jobs | 16 jobs | 30 jobs | vs best | p95 ms | CPU ms | Cores | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `diff -q` equal | 2,003.7 | 2,326.2 | 2,360.8 | 3.78× | 18.07 | 3.19 | 7.53 | 1.77 |
| `diff -q` changed | 2,580.2 | 2,872.4 | 3,079.4 | 2.63× | 14.09 | 2.46 | 7.59 | 1.80 |
| `diff -u` changed | 1,798.1 | 2,190.5 | 2,213.9 | 2.38× | 17.82 | 3.50 | 7.75 | 2.19 |
| `ps` one PID | 3,386.1 | 3,744.6 | 4,087.5 | 0.76× | 9.38 | 1.71 | 6.99 | 1.81 |
| `cp -c` | 2,942.1 | 3,491.7 | 3,723.6 | 0.87× | 10.06 | 1.77 | 6.58 | 1.53 |
| `mkdir` | 2,993.3 | 3,580.5 | 3,944.5 | 0.73× | 9.80 | 1.73 | 6.81 | 1.52 |
| `rm -f` | 3,283.7 | 3,687.1 | 3,935.9 | 0.87× | 10.73 | 1.70 | 6.70 | 1.52 |
| `mkdir` × 32 paths | 1,257.1 | 1,547.8 | 971.0 | 1.10× | 49.94 | 8.37 | 8.12 | 1.53 |
| `rm -f` × 32 paths | 1,521.2 | 1,629.1 | 1,643.1 | 1.12× | 24.30 | 4.35 | 7.15 | 1.53 |
| Stage and clean up | 379.7 | 400.8 | 404.6 | 0.90× | 98.36 | 9.72 | 3.93 | 1.81 |
| Review six reads | 1,282.3 | 1,468.0 | 1,539.3 | 5.44× | 24.76 | 5.37 | 8.27 | 2.06 |

</details>

The [agent runner](bench/agents.rs) checks output, diagnostics and exit status, including status 1 for a difference. Every write gets a private directory. Five shuffled batches collected 50, 80, 160 and 300 samples per variant at the four widths. Timing includes launches and draining stdout. The [CSV](bench/m4-agents.csv) records one preliminary single-job timing per variant in `first_ms`, repeated at all widths. This probe uses normal OS caches.

### Agent workflows

![JUtils at 30 jobs. 3.63× vs BSD + Apple Git. JUtils batch + Git 249.4 per second, BSD + Xcode Git 82.0 per second, BSD + Apple Git 68.8 per second.](docs/images/scale.svg)

The [workflow benchmark](bench/m4-tools.csv) models an existing checkout with one tracked edit and three untracked files. The [fresh checkout control](bench/m4-git-created.csv) keeps the original creation times so Git may need to check the contents of recently indexed files. At 30 jobs the fresh checkout reached **88.3 workflows/s** with batching and **52.1/s** with macOS tools and Apple Git (**1.69×**). The p95 time per workflow was 455 ms versus 863 ms.

Each file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The first two rate columns cover these seven operations. The remaining rates include the two Git reads, which JUtils runs through `apple-git`. Rates are completed workflows per second. The last column shows p95 latency for all nine operations.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21.0 | 452.6 | 13.2 | 15.3 | 48.6 | 3.68× | 21.1 ms |
| 8 | 98.0 | 2,005.4 | 61.0 | 76.2 | 229.5 | 3.77× | 38.5 ms |
| 16 | 104.4 | 1,932.5 | 67.7 | 82.8 | 243.2 | 3.59× | 70.5 ms |
| 30 | 109.8 | 2,180.8 | 68.8 | 82.0 | 249.4 | 3.63× | 168.1 ms |

### Path checks in one process

Each run calls `pwd -P`, `realpath`, `readlink`, `stat`, `dirname` and `basename` in order. JUtils runs one batch. The other columns use six separate executables, including external `pwd`. For a single working-directory check, use the shell builtin. Rates are completed sets per second and p95 is in milliseconds.

| Jobs | JUtils | BSD | GNU | uutils | vs best | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 691.4 | 177.0 | 135.5 | 47.9 | 3.91× | 1.55 ms |
| 8 | 3,222.3 | 802.6 | 659.3 | 232.8 | 4.02× | 2.91 ms |
| 16 | 3,682.7 | 944.4 | 781.3 | 273.0 | 3.90× | 5.38 ms |
| 30 | 4,020.9 | 921.0 | 758.6 | 274.6 | 4.37× | 9.20 ms |

### Repository traversal

One job, in operations per second. The first six rows are the individual checks in the batch above. `code.link` points to `code` (1.75 MiB). GNU and uutils use `stat -c %s` for the same byte count. For single path checks, macOS frequently wins on launch time.

The [directory benchmarks](bench/m4-discovery.csv) use a small tree of 512 files and a larger one with 16,384 files across 16 workspaces and 128 crates. The larger tree contains 4,096 Rust files and 128 manifests. **Search** uses single-threaded fd with hidden entries, no ignore rules and case-sensitive filename filters. It uses ripgrep for the numbered literal search on `logs` (112 MiB), with configuration, color, headings and filename prefixes disabled. That row compares one explicit JUtils batch stage with ripgrep and BSD and GNU grep. The last two rows compare fused excerpts with two-process pipelines using the same flags and full input. All results are checked before timing.

<details>
<summary><strong>Compare discovery, search and excerpt rates</strong></summary>

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `pwd -P` | 720.9 | 1,065.2 | 824.0 | 287.3 | — | 0.68× |
| `realpath code.link` | 704.9 | 1,069.9 | 808.9 | 275.4 | — | 0.66× |
| `readlink code.link` | 660.6 | 940.3 | 779.1 | 254.2 | — | 0.70× |
| `stat -f %z code` | 659.1 | 924.1 | 718.6 | 235.9 | — | 0.71× |
| `dirname tree/file123.rs` | 679.3 | 1,075.0 | 798.0 | 259.4 | — | 0.63× |
| `basename -s .rs tree/file123.rs` | 663.2 | 1,074.0 | 826.5 | 263.3 | — | 0.62× |
| `ls -a tree` | 621.1 | 688.0 | 622.4 | 241.0 | — | 0.90× |
| `nl -ba code` | 458.3 | 151.7 | 134.8 | 191.9 | — | 2.39× |
| `batch rg -nF needle logs` | 69.3 | 1.966 | 19.2 | — | 58.3 | 1.19× |
| `find tree -type f -name '*.rs'` | 635.5 | 716.7 | 605.4 | — | 244.3 | 0.89× |
| `find project -name '*.rs' -type f` | 136.2 | 51.9 | 102.5 | — | 71.1 | 1.33× |
| `find project -type f -name Cargo.toml` | 141.1 | 56.6 | 110.0 | — | 77.7 | 1.28× |
| `pipe cat -n logs :: sed -n 1900000,1900020p` | 87.8 | 0.265 | 4.736 | — | — | 18.54× |
| `pipe nl -ba logs :: sed -n 1900000,1900020p` | 70.6 | 2.973 | 2.721 | — | — | 23.76× |

</details>

### Pipeline throughput

The runner compares `cat code | grep -aF needle | wc -l` with `jutils pipe cat code :: grep -aF needle :: wc -l` on the same 1.75 MiB file. Both return the same count. JUtils handles all three stages in one process. The p95 columns show the time to finish one pipeline.

| Jobs | BSD runs/s | JUtils runs/s | vs BSD | BSD p95 | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 90.8 | 657.7 | 7.24× | 15.10 ms | 1.67 ms |
| 8 | 438.1 | 3,042.5 | 6.94× | 20.21 ms | 3.14 ms |
| 16 | 436.1 | 3,484.9 | 7.99× | 39.98 ms | 5.92 ms |
| 30 | 469.1 | 3,477.9 | 7.41× | 97.24 ms | 10.62 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

<details>
<summary><strong>Compare the 13 individual commands</strong></summary>

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 639.4 | 110.6 | 673.0 | — | 328.5 | 0.95× |
| `cut -d : -f 2 code` | 548.7 | 43.5 | 400.0 | 235.6 | — | 1.37× |
| `head -n 100 code` | 691.6 | 1,057.9 | 778.2 | 260.0 | — | 0.65× |
| `tail -n 100 code` | 666.8 | 1,030.7 | 732.4 | 267.9 | — | 0.65× |
| `cat code` | 646.9 | 948.6 | 752.0 | 264.3 | — | 0.68× |
| `sed -n 30,100p code` | 673.0 | 289.3 | 310.9 | — | — | 2.16× |
| `ls -1 tree` | 639.6 | 735.9 | 643.4 | 241.3 | — | 0.87× |
| `find tree -maxdepth 1 -type f -print` | 610.4 | 722.2 | 619.5 | — | 254.9 | 0.85× |
| `wc -l lines` | 401.3 | 103.4 | — | — | — | 3.88× |
| `sort code` | 321.6 | 118.4 | 137.0 | 157.7 | — | 2.04× |
| `uniq code` | 535.4 | 255.8 | 257.1 | 230.0 | — | 2.08× |
| `tr : , < code` | 650.7 | 20.5 | 421.1 | 265.4 | — | 1.55× |
| `awk '{print $1}' code` | 519.2 | 31.3 | 104.2 | — | — | 4.98× |

</details>

### Filtering and deduplication

Files per second at one job. The filter scans 112 MiB of source (`logs`), with 16,640 matching records out of 2,097,152. The line numbering tests print all 524,288 lines in 28 MiB of source (`large`). The runner checks output against macOS before timing and drains stdout during timing.

Each list has 1.2 million paths and 512 distinct names. The [fixture generator](bench/plans.rs) groups consecutive copies in runs of 256 in `paths`. In `cycling`, it repeats the same 512 names in a fixed order. In `shuffled`, it redistributes the exact same entries with a seeded shuffle. Compare the cycling and shuffled rows for each tool to see how input order affects throughput.

The [first-seen example](#deduplicate-a-path-list) streams the list with awk. On these inputs `sort -u` reads the whole file into memory. The final column shows JUtils peak resident memory across [ten runs](bench/m4-selectors.csv).

<details>
<summary><strong>View filtering, deduplication and peak memory</strong></summary>

| Command | JUtils | BSD | GNU | uutils | vs best | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '/needle/' logs` | 79.1 | 0.454 | 6.321 | — | 12.51× | 3.00 |
| `awk '/needle/ {print $2}' logs` | 81.1 | 0.448 | 6.306 | — | 12.87× | 2.41 |
| `awk '/needle/ {n++} END {print n+0}' logs` | 80.4 | 0.448 | 6.390 | — | 12.59× | 2.02 |
| `awk '!seen[$0]++' paths` | 276.0 | 2.298 | 10.7 | — | 25.90× | 2.22 |
| `sort -u paths` | 164.4 | 7.852 | 26.5 | 34.8 | 4.72× | 22.59 |
| `sort -u cycling` | 212.5 | 3.683 | 17.9 | 16.5 | 11.87× | 22.31 |
| `awk '!seen[$0]++' cycling` | 207.6 | 2.276 | 8.653 | — | 23.99× | 2.22 |
| `sort -u shuffled` | 48.7 | 4.586 | 14.7 | 15.0 | 3.24× | 22.61 |
| `awk '!seen[$0]++' shuffled` | 55.3 | 2.300 | 8.236 | — | 6.72× | 2.22 |
| `cat -n large` | 86.5 | 1.295 | 37.6 | 59.7 | 1.45× | 2.03 |
| `nl -ba large` | 68.1 | 11.8 | 10.2 | 38.8 | 1.76× | 30.02 |
| `uniq -c paths` | 194.5 | 16.5 | — | — | 11.81× | 22.33 |

</details>

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` and `logs` files repeat that source to reach 28 MiB and 112 MiB. The `lines` and `dense-log` stress tests contain 10,000,000 and 41,943,040 empty lines respectively.

<details>
<summary><strong>View matching and counting rates</strong></summary>

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 654.8 | 31.7 | 183.1 | — | 3.58× |
| `sed -n '$=' code` | 661.9 | 207.7 | 266.9 | — | 2.48× |
| `grep -c '^' code` | 667.1 | 370.0 | 464.1 | 294.9 | 1.44× |
| `awk 'END {print NR}' lines` | 448.2 | 2.073 | 6.274 | — | 71.44× |
| `sed -n '$=' lines` | 462.3 | 0.998 | 4.019 | — | 115.02× |
| `grep -c '^' lines` | 460.1 | 2.746 | 6.218 | 6.823 | 67.43× |
| `grep -i NeEDLe code` | 627.6 | 36.6 | 485.2 | 321.0 | 1.29× |
| `grep -ic NeEDLe large` | 205.2 | 2.378 | 99.3 | 134.1 | 1.53× |
| `awk 'END {print NR}' logs` | 88.8 | 0.553 | 11.2 | — | 7.90× |
| `sed -n '$=' logs` | 89.1 | 4.246 | 6.239 | — | 14.27× |
| `grep -Fc needle logs` | 83.4 | 1.930 | 27.9 | 72.9 | 1.14× |
| `grep -c '^$' lines` | 447.5 | 2.674 | 6.445 | 6.858 | 65.25× |
| `sed -n '$=' dense-log` | 188.0 | 0.237 | 0.960 | — | 195.82× |

</details>

### Record excerpts and anchors

Files per second at one job. The 112 MiB log has 2,097,152 records. The 28 MiB file (`large`) repeats the source fixture 16 times. The final-line test uses 10 million blank lines (`lines`). All variants read through EOF.

<details>
<summary><strong>Compare record and anchor queries</strong></summary>

| Command | JUtils | BSD | GNU | ripgrep | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'NR>=1900000 && NR<=1900020' logs` | 86.2 | 0.549 | 6.990 | — | 12.33× |
| `awk 'NR==30000 {print $2}' code` | 646.3 | 34.2 | 155.6 | — | 4.15× |
| `awk '{n+=NF} END {print n+0}' large` | 235.7 | 2.188 | 14.7 | — | 16.04× |
| `awk 'END {print $0}' large` | 256.1 | 2.221 | 38.0 | — | 6.74× |
| `sed -n '$p' lines` | 478.7 | 0.994 | 3.997 | — | 119.76× |
| `sed -n '/^needle/p' large` | 232.2 | 9.950 | 21.9 | — | 10.59× |
| `grep -c '^needle' logs` | 80.7 | 3.711 | 32.1 | 67.5 | 1.20× |

</details>

### Field lookups and line numbers

Operations per second at one job. Input sizes are 112 MiB for `logs`, 28 MiB for `large`, 1.2 million entries for `paths` and 8,192 files for the directory `wide`. The search column compares against ripgrep for grep and fd for find. The runner drains stdout for every variant.

<details>
<summary><strong>Compare field extraction and line lookups</strong></summary>

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '$1 == "needle" {print $2}' logs` | 76.5 | 0.542 | 4.798 | — | — | 15.95× |
| `awk '$1 == "needle" {n++} END {print n+0}' large` | 213.7 | 2.166 | 17.4 | — | — | 12.26× |
| `awk '/needle/ {print NR}' large` | 194.5 | 1.816 | 22.1 | — | — | 8.80× |
| `sed -n '/^needle/=' large` | 208.2 | 9.655 | 22.0 | — | — | 9.48× |
| `grep -n needle logs` | 66.7 | 1.962 | 18.7 | — | 56.4 | 1.18× |
| `grep -Fxc src/module_7.rs paths` | 264.3 | 3.444 | 143.9 | — | 166.3 | 1.59× |
| `ls -1A wide` | 259.9 | 118.4 | 183.8 | 114.5 | — | 1.41× |
| `find wide -maxdepth 1 -type f -print` | 282.6 | 156.4 | 231.3 | — | 116.3 | 1.22× |

</details>

For [numbered fixed-string searches](bench/m4-sparse.csv) at 30 jobs, JUtils scanned **1,389 path lists/s** with a peak of **2.25 MiB** per process. GNU grep handled 3,244/s, ripgrep 993/s and macOS grep 22/s. Each invocation ran `grep -Fn src/module_7.rs paths` against 1.2 million paths in groups of 256. JUtils reads blocks, counts skipped lines and keeps only the matching output until the entire input passes its text checks.

### Record lengths

Files per second at one job. The `diagnostics` fixture contains 1,048,576 generated rows, including empty lines, UTF-8 messages and 4,096 lines over 120 bytes. The last three rows repeat the byte total on the standard 1.75 MiB, 28 MiB and 112 MiB source files to show how startup affects throughput. All variants read to EOF. The runner checks each answer against macOS awk and drains stdout during timing.

<details>
<summary><strong>Compare length queries</strong></summary>

| Command | JUtils | BSD | GNU | vs best |
| --- | ---: | ---: | ---: | ---: |
| `awk 'length($0)>120 {print NR}' diagnostics` | 177.3 | 2.336 | 11.9 | 14.93× |
| `awk 'length>120 {n++} END {print n+0}' diagnostics` | 201.4 | 2.413 | 11.9 | 16.95× |
| `awk '{if(length>max)max=length} END {print max+0}' diagnostics` | 240.6 | 2.378 | 11.8 | 20.38× |
| `awk '{n+=length($0)} END {print n+0}' diagnostics` | 257.5 | 2.406 | 13.0 | 19.83× |
| `awk '{n+=length($0)} END {print n+0}' code` | 604.0 | 31.7 | 135.5 | 4.46× |
| `awk '{n+=length($0)} END {print n+0}' large` | 229.5 | 2.117 | 20.6 | 11.16× |
| `awk '{n+=length($0)} END {print n+0}' logs` | 84.2 | 0.530 | 5.715 | 14.74× |

</details>

### Git throughput

![JUtils median throughput vs Apple Git was 1.73×. JUtils median throughput vs Xcode Git was 0.76×. JUtils median throughput vs Homebrew Git was 0.74×. Each dot is one Git operation. Below 1×, calling Git directly was faster.](docs/images/detail.svg)

The chart pairs `jutils apple-git` with Apple Git and Xcode Git, and `jutils git` with Homebrew Git. The median gives equal weight to each of the [ten operations](bench/m4-tools.csv).

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac. Both wrappers add launch overhead. Direct Xcode Git beat the `apple-git` wrapper on 10 of 10 single-job reads. If the project already uses the intended Git executable, call it directly.

<details>
<summary><strong>View rates for each Git command and route</strong></summary>

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 96.6 | 219.7 | 166.9 | 195.5 | 144.4 |
| `diff -- code` | 60.8 | 94.1 | 82.2 | 101.6 | 87.5 |
| `log -1 --format=%s` | 101.4 | 236.8 | 191.4 | 224.6 | 161.9 |
| `show HEAD:code` | 97.3 | 222.7 | 168.1 | 197.6 | 147.3 |
| `grep -F needle -- code` | 92.8 | 200.8 | 152.9 | 197.8 | 151.4 |
| `cat-file -p HEAD:code` | 101.4 | 229.7 | 170.9 | 204.5 | 153.6 |
| `-C tree rev-parse --show-toplevel` | 118.7 | 329.8 | 222.6 | 288.7 | 196.6 |
| `-C tree ls-files` | 116.3 | 316.4 | 215.0 | 279.3 | 192.5 |
| `--no-pager ls-tree --name-only HEAD` | 108.8 | 280.2 | 196.1 | 240.4 | 172.8 |
| `blame -L 1,20 HEAD -- code` | 92.9 | 197.5 | 154.4 | 180.9 | 137.3 |

</details>

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 134.624 | 7.179 | 0.933 | 1.419 | 471.2 | 452.3 |
| 8 | 135.561 | 7.463 | 1.429 | 1.902 | 1,889.3 | 1,838.0 |
| 16 | 140.292 | 5.464 | 2.726 | 3.661 | 1,943.0 | 1,876.2 |
| 30 | 140.386 | 7.316 | 4.365 | 6.133 | 1,854.8 | 1,831.1 |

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

To reproduce the [session benchmark](examples/sessions.rs), use ripgrep 16.0.0 and Homebrew Git 2.56.1 on PATH. These tests time local Rust processes communicating over pipes. They exclude agent reasoning, MCP client overhead and network calls.

```sh
cargo build --release --locked --example sessions
RG="$(command -v rg)" GIT_BIN="$(command -v git)" REPEATS=3 \
  target/release/examples/sessions 1 8 16 30 100 >target/m4-sessions.csv
CORE_ONLY=1 RG="$(command -v rg)" GIT_BIN="$(command -v git)" REPEATS=3 \
  target/release/examples/sessions 1 8 16 30 100 >target/m4-core.csv
```

The fixture holds 128 generated Rust files and a tracked edit. Each lane starts one worker and sends one initial request plus `max(3, ceil(12 / lanes))` repeat requests. External comparisons use fresh commands on the same data, including one multi-pattern ripgrep command for the eight distinct literals. Ripgrep includes hidden and ignored paths and sorts by path. Three batches rotate the order. The runner checks success and concatenated bytes on every request. Wall time includes launch, replies, JSON decoding, shutdown and reaping. The first request includes process startup with normal OS caches. The CSV reports first and warm median and p95, mean CPU milliseconds per request, average busy cores and peak single-child RSS using `wait4`. CPU and memory exclude the driver.

The [code context tests](bench/m4-core.csv) add one untracked test file. The eight-symbol workload sends the same eight distinct function names as separate requests and as one grouped request. Each route keeps its worker open. The timed unit is a complete set of eight answers. Eight independent CLI calls provide the untimed reference. Each 256-pattern search combines 128 present and 128 absent literals in a single invocation. Context looks up one function. Impact checks both the tracked edit and untracked test against fresh Git output. The comparison for those two tasks is the same JUtils query in a new process. The driver compares the complete JSON answers except for `index.parsed`, which measures cache reuse. The [live Codex test](docs/tasks.md) is separate and opt-in.

For a benchmark refresh, provide `gdiff` and `rg` for the opening comparisons, refresh the report CSVs in `bench/` for the measured build, update machine details and binary hashes, then run `target/release/examples/benchmark --report`. The [report generator](bench/report.rs) updates the opening comparisons, workflow summary, [session results](#session-throughput) and the chart and tables under [Measurements](#measurements). Recheck the [CLI comparisons](docs/images/compare.svg), [workflow chart](docs/images/scale.svg), [Git chart](docs/images/detail.svg) and surrounding prose against the refreshed rows. `cargo test --locked --example benchmark` checks them against the CSVs.

<details>
<summary>Inputs, timing and competitor versions</summary>

The [Rust runner](bench/main.rs) uses seeded inputs and shuffles variant order. For the `previous` rows in the selector CSV, add `--baseline "$CONTROL"` to the `--selectors` command. Set `CONTROL` to the path of the universal binary built from [0874f4d](https://github.com/JudeMurphy/JUtils/commit/0874f4d9d838e378a214ea570b179044e9a14f27). Four regression checks use the same control. The control rows stay out of the comparison tables. At 30 jobs, throughput for the numbered path search was 2.3% lower than the control. At one job the 200-launch checks measured 0.2% lower throughput for `grep -aF` and 0.3% lower throughput for awk field extraction. Small differences can reflect run-to-run variation.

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
cargo test --locked --all-targets
JUTILS_AGENT="$PWD/dist/jutils-agent" cargo test --locked --test session
JUTILS=dist/jutils DIFF_CASES=2000 cargo test --locked --test inspect --test mutations
JUTILS=dist/jutils FUZZ=125 SEED=4903 cargo test --locked --test differential --test directory
# On Apple Silicon, also test the standalone ARM64 executable.
JUTILS_AGENT="$PWD/dist/jutils-agent-aarch64" cargo test --locked --test session
JUTILS=dist/jutils-aarch64 FUZZ=10 SEED=1987 cargo test --locked --test differential --test directory
```

[Comparison tests](tests/inspect.rs) exercise binary input, partial records, repeated lines, insertions, deletions, PID formats and concurrent readers. [Filesystem tests](tests/mutations.rs) compare macOS output, error status, tree contents, modes, ACLs and extended attributes under a restrictive umask. They also check that compound commands reject writes.

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They check adjacent newline counts against a scalar loop at every vector alignment, including short reads and dense inputs. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [directory tests](tests/directory.rs) check traversal order, hidden entries, broken links, permission errors, symlink cycles and a directory move between reads. Generated paths exercise BSD basename and dirname behavior. Numbered excerpts cover page breaks across reads and transitions past six digits. The counter tests check every decimal width up to 20 digits. Deduplication tests include paths with matching suffixes, mutations at block boundaries and partial final repetitions. The [differential suite](tests/differential.rs) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, unterminated duplicates, anchored matches, record ranges, byte lengths, field totals, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

### Check all three tools together

The [agent stress test](tests/agent_stack.rs) queues 100 isolated workflows through the JTerm job runner, each with a private JBash session. It checks JCore reads on both sides of an atomic file replacement, rejects a symlink outside each project, verifies CLI output and checks every dependent result and private log. The test passed at file descriptor limits of 64, 128, 256, 1,024 and 4,096 on the M4. JTerm adjusts simultaneous job count to the available descriptors. Choose trusted builds and adjust paths for your checkouts.

```sh
JUTILS="$PWD/dist/jutils" JCORE="$PWD/dist/libjcore.dylib" \
  JBASH="$PWD/../JBash/target/universal/jbash" JTERM_JOBS="$PWD/../JTerm/.build/jterm-jobs" \
  cargo test --locked --test agent_stack -- --ignored
```

To repeat the descriptor checks, run the compiled test harness in a subshell so each limit applies only to that run. Set `JUTILS`, `JCORE`, `JBASH` and `JTERM_JOBS` as exported absolute paths first. These commands require `jq`.

```sh
suite=$(cargo test --locked --test agent_stack --no-run --message-format=json | \
  jq -r 'select(.executable and .target.name=="agent_stack") | .executable')
for limit in 64 128 256 1024 4096; do
  (ulimit -n "$limit" && "$suite" --ignored) || break
done
```

[Session regressions](tests/session.rs) exercise code lookups and listings under a 24-descriptor limit, invalid frames, mixed successes and failures, type changes and unresolved Git merges. See the [large-reply memory check](docs/worker.md#large-replies) for the peak RSS experiment.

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
