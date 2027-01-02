# JUtils guide

Run commands from the repository root unless a section says otherwise.

## JUtils 1.0.2

To list tracked Rust files from the repository root, run `jutils git ls-files '*.rs'` as a separately approved command. Keep the pattern quoted. Use `jutils_read` over MCP to inspect the files you select.

Use `jutils grep -nE -m 3 '^error:' build.log` to print the first three matching lines with their line numbers. Each matching line counts once. Unsupported combinations use the system tool. For a saved log over MCP use the [worker example](worker.md#build-logs-over-mcp). MCP reads use their own argument forms and limits.

## Agent sessions

On a new Mac, follow the [agent setup guide](agent-setup.md) to install the matching tools and verify JCore, skills and MCP.

For repeated reads, keep one [`jutils-agent`](worker.md) running in the approved project. Up to four compatible single reads already waiting on the connection batch automatically. Repeated project searches read the files again, and symbol queries check current file bytes before reusing results. An edit followed by a new request gets a fresh check. [Configure Codex or Claude Code](worker.md#codex-and-claude-code) for the optional read-only MCP tools, or send JSON lines directly.

```sh
./dist/jutils-agent <<'READS'
{"id":1,"reads":[["index","files","src","agent"],["index","lines","src","fn serve(","agent.rs"]]}
{"id":2,"reads":[["head","-n","3","src/main.rs"],["wc","-l","src/main.rs"],["grep","-Fn","mod files","src/main.rs"]]}
READS
```

Every read has its own status. Combine only independent reads that share the same approvals, working directory and sandbox. The worker accepts relative paths to physical files and rejects symlinks, writes and shell programs. Its literal index includes hidden and ignored files. The worker and MCP reject file reads through private path components, including `.git`, `.ssh`, `keys`, `.env*` and `*.pem` in any letter case and in any other spelling that macOS opens, such as `ſ` for `s`. Worker listings that would show private entries fail with status 2 so a partial list cannot be mistaken for a complete one. Project searches skip those directories before reading their ignore rules or counting skipped files. Use ripgrep for ignore-aware searches. Close stdin to release the session.

### MCP for Codex and Claude Code

[Enable the read-only server](worker.md#codex-and-claude-code) for one approved project. Configure it separately from the [agent skill](#git-and-agents). After an upgrade, reconnect the client to load the new tool schema.

| Goal in this checkout | MCP tool | Arguments |
| --- | --- | --- |
| Trace one function | `jutils_understand` | `{"root":"src","query":"context_row"}` |
| Trace two functions in one scan | `jutils_understand` | `{"root":"src","query":["context_row","with_sources"]}` |
| Preview a file and count lines | `jutils_read` | `{"reads":[["head","-n","5","src/main.rs"],["wc","-l","src/main.rs"]]}` |
| Search project files for up to 512 literals | `jutils_search_many` | `{"root":"src","terms":["fn request","fn worker"]}` |
| Include hidden and ignored files in an approved search | `jutils_read` | `{"reads":[["index","many","src","fn request","fn worker"]]}` |

A string query returns one context object. An array of 1–128 queries shares one check of the source files and returns ordered rows. Inspect each row even when `isError` is true. Send a fresh request after edits. Use [mixed reads](worker.md#code-context) for different directories or older servers. Git and shell commands require separate authorization outside MCP.

On the M4, the server used **19.84 MiB median peak memory** for a [14 MiB MCP reply](worker.md#large-replies), **37.8% less** than `ff3fc48` with identical bytes. This measures a large binary read over stdio.

### Code context

`jutils_understand` and `jutils understand` return surrounding code in `snippets` beside the definitions, callers and candidate tests. Use the file path and line numbers to request more. The session's `index.reused`, `index.rescanned` and `index.parsed` counters distinguish verified reuse, text scans and syntax parses.

Start with a function name or keywords. One call returns definitions, snippets of directly called functions, references, callers, imports and candidate tests. The worker checks every source file on each request, opens those that macOS reports as changed and reuses parses only for the same contents. Rust, Python, JavaScript, JSX, TypeScript and TSX are supported.

```sh
./dist/jutils understand --root src context_row
./dist/jutils search-many --root src -- 'fn request' 'fn serve' 'fn worker'
# Use only in an approved checkout with trusted Git configuration and helpers.
./dist/jutils impact --git /usr/bin/git --root src
```

Treat [syntax matches and test suggestions](worker.md#code-context) as leads. Check `parse_errors`, `truncated` and `omitted`. Use `--full` or `"full":true` when needed. Verify the source and run the required tests. Git impact compares with `HEAD` and includes non-ignored untracked paths. Only the CLI and an explicitly Git-enabled raw session can request it.

[JBash sessions](https://github.com/JudeMurphy/JBash/blob/main/docs/session.md) and [JTerm background jobs](https://github.com/JudeMurphy/JTerm/tree/main/Tools/Jobs) can load the same [JCore library](worker.md#embed-jcore) for in-process reads. Hosts may share indexes within one process and permission scope. No system service is installed.

## Build and use

JUtils is experimental. The CLI exits after each command. The optional worker runs only while its caller keeps the session open. Neither installs hooks or changes global settings.

Install rustup and Xcode or the Command Line Tools on macOS. The checkout pins [Rust 1.100.0](../rust-toolchain.toml).

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo build --locked --release
./target/release/jutils --help
./target/release/jutils-agent --help
```

<details>
<summary><strong>Install locally or build a universal binary</strong></summary>

The native build above is ready to use. With `MACOSX_DEPLOYMENT_TARGET=12.0` in front it starts a little faster on Apple silicon, but does not run on macOS 11. To install it under an unused name in your own bin directory, run the following commands. The copy skips existing files.

```sh
mkdir -p "$HOME/.local/bin"
cp -n target/release/jutils "$HOME/.local/bin/jutils"
```

For both architectures, install the two Rust targets and run the release script. Cargo builds both slices together. A [Rust helper](../scripts/build_id.rs) sets reproducible Mach-O identifiers before signing.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/release.sh
(cd dist && shasum -a 256 -c SHA256SUMS)
```

The build only writes the package. After checking the release and the installer digest against a trusted source, run `./dist/install` as the account owner. It takes the home directory from the account database. It installs both universal commands in `~/.local/bin` and the signed universal core in `~/.local/lib/libjcore.dylib`. Ordinary Cargo builds work without that file.

The installer checks ownership, modes and ACLs, refuses symlinks, and verifies every staged file against the signatures and SHA-256 digests pinned at package build time. It sets owner-only mode 0700 on the staged files even under a restrictive umask. It keeps the last different file as a hidden sibling, for example `.libjcore.dylib.previous`. Each replacement is an atomic rename. If interrupted between files, rerun the same trusted package. A rerun preserves the backups even when repairing permissions. Ad-hoc signing requires independent verification of the installer itself.

| File | Architecture | Validation |
| --- | --- | --- |
| `dist/jutils` · `dist/jutils-agent` · `dist/libjcore.dylib` | Universal Mach-O | Both slices and signatures checked. Executed on M4. |
| `dist/jutils-aarch64` · `dist/jutils-agent-aarch64` · `dist/libjcore-aarch64.dylib` | Apple Silicon | Executed on M4. |
| `dist/jutils-x86_64` · `dist/jutils-agent-x86_64` · `dist/libjcore-x86_64.dylib` | Intel | Cross-built and signature checked. Intel execution pending. |

The CLI, worker and library each embed the syntax grammars. Each universal file occupies about 11 MiB. Both slices target macOS 11.0 or newer without Rosetta. Testing covered macOS 26.6.2 on an M4 MacBook Air. Older systems, M3 Ultra, other Apple Silicon and Intel Macs remain unverified.

The [release script](../scripts/release.sh) remaps build paths and sets a content-derived Mach-O UUID before local signing. It signs both programs with Apple's hardening entitlement `com.apple.security.hardened-process.dyld-ro`. The loader's memory is then read-only, and on macOS 27 a small read takes about 4% less time. Older systems ignore the entitlement. A plain Cargo build does not have it. Two build directories on the same toolchain produced identical [hashes for all nine files](../bench/m4-core-SHA256SUMS). Ad-hoc signatures provide no developer identity or notarization.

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

Use **`::`** between [pipeline stages](#pipeline-grammar) and **`:::`** between [batch commands](#batch-short-reads). A batch joins stdout in order and runs every stage. A search with no matches is named on stderr, and the first nonzero status is returned at the end.

Redirect or capture stdout for standalone Rust commands and batches. Keep your usual locale for language-sensitive matching.

### Compare two versions

Use `diff -q` for an equality check or `diff -u` for a patch. A difference returns 1. A batch still runs its later reads and returns the first non-zero status at the end.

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

For a preview of one file, run `LC_ALL=C jutils batch rg -n 'error|warning' log :: head -5`. Omit `-n` or use `-N` to return the text alone. Choose `:: tail -5` for the last five hits in file order. Add `:: cut -c1-200` before or after either stage for up to 200 bytes per hit, including the number and colon. Omit head or tail for all hits. In a UTF-8 locale `-c` counts characters. When cut comes first the reader checks for invalid text through EOF. A matching JBash can search eligible files up to 8 MiB in the shell. With `LC_ALL=C` and an inherited blocking pipe for stderr, a single `rg` search with `:: head` can return unnumbered hits or report a miss directly. JBash delegates unnumbered searches with `head` in mixed batches before scanning the file. Head stops matching at the requested count and still checks the rest of the input for binary data. Tail checks through EOF and can retain 1 to 128 matches without buffering the entire search result. On large files, tail can find enough complete hits near EOF to skip earlier matching. It still checks the entire file and counts lines for `-n`. Above 64 MiB, head and previews without a line limit stay with ripgrep. Tail can also use ripgrep when the last blocks have too few hits and the pattern would need an expensive scan. Paths containing `//` or starting with `././` stay with ripgrep. Use the original shell pipeline when its individual process statuses matter.

On macOS a matching [JBash](https://github.com/JudeMurphy/JBash) build links the read-only `reads/` crate from this checkout. With captured output, `jbash -c 'jutils batch head -n 2 README.md ::: wc -l README.md'` can run without starting a child. The shell checks the executable on every call. It can also handle a single `:: head` or `:: tail` after a simple `cat` or `grep` of one file. Plain `rg` searches of files and folders and simple Git reads run there too. In the CLI, `rg` searches of explicit files and pipe input skip folder ignore setup. Directory searches still load applicable rules. Older binaries, wrappers, unsupported forms and mutations still run separately. Use `jbash --no-fuse` for process-level auditing.

In a JBash pipeline such as `grep -n entry log | head -5`, the shell stops collecting matches once a block would bring the result to 64 KiB. It then runs the original programs to preserve pipe behavior. This is a limit on the shell's tentative result. It does not truncate the command's output or affect CLI batches and MCP reads.

A literal grep that encounters binary data or invalid text after opening a file rewinds that descriptor for native grep. This preserves the original file and its display name across replacement or removal.

**Standalone commands fall back to the macOS utility** when JUtils cannot handle the requested form. This includes back references, patterns in UTF-8 locales and in files over 2 MiB, complex programs and most terminal formatting. Delegation adds startup time. For GNU behavior, `jutils --gnu sort ...` runs `gsort` from PATH. The prefix also works for `diff`, `cp`, `mkdir` and `rm`. Neither `ps` nor `rg` has a GNU mode. `jutils rg` uses ripgrep on PATH for fallback. While the load is higher than the number of cores it starts ripgrep with `-j4`, unless the call or a ripgrep configuration file sets the threads. A missing executable returns 127.

The Rust paths below normally expect one regular file or directory, non-terminal stdout, and `COMMAND_MODE` unset or `unix2003`. JUtils selects compatible operations automatically. Paths, supported find and process queries, numbered excerpts, byte cuts, line ranges, copies, byte and line counts, and case-sensitive literal searches work in UTF-8 locales. Fixed-string grep matches valid UTF-8 bytes without normalization. For example, `grep -n -F 'café' notes` and `grep -nF 'café' notes` use the same search. In UTF-8 locales invalid text, NUL bytes and case folding go to native grep or stop a batch before printing that stage. Other optimized operations require C or POSIX semantics. Use `LC_ALL=C` only when byte semantics are appropriate. Standalone commands retain native fallback and batches stop on unsupported stages.

On macOS, regular-file batches also accept `grep -c '^'`, `grep -c '.'`, `awk 'END {print NR}'` and literal substitutions such as `sed 's/hit/found/g'` in validated UTF-8 locales. Standalone commands use the same UTF-8 checks for sed substitutions and `awk 'END {print NR}'`. Standalone and batch commands also accept literal sed filters with p or = and literal awk filters that print records, line numbers or counts. Field projections still use the original locale rules. Counts and filters validate complete records as they stream. Substitution validates the entire input up to 32 MiB. Unsupported text or locales keep the usual batch refusal.

Recursive grep lists folders and reads files on up to four threads, or 16 next to programs that open many files, and keeps the directory order of macOS grep. With C semantics it takes basic, extended and fixed patterns, `-i`, `-x`, `-h`, `-l`, `-I`, several `-e`, several files and folders, and `--include`, `--exclude` and `--exclude-dir`, in any order. Without a folder it searches the current one. `-A`, `-B` and `-C` work too, and `-o` with one pattern that always takes at least one character. The characters around a word, as in `grep -rnoE '.{0,60}(one|two).{0,60}'`, follow from the places of the words, so they cost little even in compiled files with lines of a megabyte. With another pattern the regular expressions of macOS find them in the same process, as fast as macOS grep does. Back references, `-o` with `-w`, `-x`, lines around a match or several `-e`, `-c`, `-v`, `-w`, `-L`, `-q`, `-m`, `-a` and `-b` go to macOS grep, and so do patterns in which several alternatives can match nothing, such as `(^|\b)x`. UTF-8 locales take the same forms with ASCII patterns. Native recursive grep includes Git-ignored files but skips private names it discovers, regardless of case. It has to open every folder, and macOS lets the whole Mac open about 30,000 to 50,000 in a second, so a checkout with 270,000 folders of build output and test evidence takes 6 s. `rg` leaves out what Git ignores and needs 0.03 s there. Explicit operands and system grep keep their usual semantics, so a search that goes to macOS grep prints private files as well. A batch with a filter behind the search and output into a file inside the folder go there too. The skip goes by names and does not see a hard link with another name.
In verified UTF-8 locales the regular expressions of macOS decide single lines in the same process, as in macOS grep: lines with broken characters, and lines with other letters than ASCII where the pattern has `-i`, `\b`, `\w` or a class such as `[[:alpha:]]`. Files are read in blocks of 2 MiB, also compiled ones. A match in a line longer than a block, more than 2 MiB of matches in one file and context lines need all of a file in memory, up to 64 MiB per thread. Larger files go to macOS grep in these cases. Folders are listed while the files found before them are searched. So the first lines of a large tree come early, `| head` ends the search soon, and there is no limit on the number of files. A file that cannot be read and comes after `head` has left is named less often than by macOS grep. Output into a file goes the same way when the file has one name, lies outside the searched folders and the disk has 1 GiB free. Otherwise the output stays private up to 16 MiB and streams beyond that once no later path is the output file. Such a search and one with context lines and `-h` list everything first, up to 100,000 files.

A missing name, a socket and a closed file or folder get the message of macOS grep in their place, without another program. macOS grep writes its lines in blocks, 16 KB into a pipe, and so does this one. So with `2>&1` the messages of a short answer come before its lines, and later ones can stand in the midst of a line. A link is passed over, as macOS grep does. A file that cannot be searched here goes to macOS grep alone and its lines come in their place. For one over 64 MiB the whole search goes there as long as nothing is printed. After 24 of them the next ones go there in groups, at most every tenth of a second or 128 at a time. When the search lists everything first, the whole search goes there after 24, or after one that needs a message, as long as nothing is printed. A pipe or a device among the operands sends the whole search there, one inside a folder as well unless something is printed. After that this process reads the pipe and passes the text on, so nobody waits for more once the search was ended. With fewer than 64 open files allowed the whole search goes there, too, and also when something fails here before the first line, for example when no other program can start. Earlier results are never replayed.

**Searches of whole folders take turns.** This covers `grep -r`, `rg`, `search-many` and `understand`. macOS checks for the whole Mac one after another who may open a file, so programs that open many files at the same time slow each other down. A search opens its first 32 files and folders at once. For more it holds an advisory lock on `/usr/bin/grep` for 4 ms at a time, reads with up to four threads and lets the next search in. It gives the lock back while it waits for its reader or for a file over 2 MiB. Larger files take their time to read, so two searches go on at once from an average of 80 KB per file and four from 700 KB, with more locks on `/usr/bin/sed`, `/usr/bin/awk` and `/usr/bin/tr`. Nothing else uses these locks, and nothing is written. A search waits at most half a second for a turn, for example behind a stopped one. Then it goes on with one thread. Later searches of the same process do not wait for a place that is still taken. A search that spends its time on a slow disk takes no further turns.

Builds and other search tools open files without turns, and next to them a search in a line would get less than its share. It notices that when a small file takes more than 0.1 ms in two of its own turns one after another, or more than 0.2 ms in one. The first 25 ms do not count, because searches that start together are in each other's way. Then it holds a lock on `/usr/bin/uniq` for its next 4,096 files, and as long as anyone has that lock nobody waits for a turn. Each thread on the Mac gets the same share there, and ripgrep has 12 of them. So each search goes on with as many as 24 threads. Files over 4 MiB, or 80 KB on average, are left to four threads, because each thread needs memory for a whole file. A search that is stopped with Ctrl-Z at this moment keeps the lock, so the others take no turns until it goes on or ends.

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
| `rg -nF -m 5 TEXT FILE` in agent reads | Return at most five matching lines from one physical text file. Put `-m` and a positive decimal limit after `-nF`, `-Fn` or `-F`. For a supported pattern such as `error\|warning`, use `-n` with numbers or `-N` without them. See [worker limits](worker.md). The standalone command can delegate to ripgrep. |
| `rg -nF TEXT FILE` | One explicit text file, ASCII literal up to 128 bytes. Also `-Fn`, `-F`, separate flags and simple literals with or without `-n`. Regular files, blocking pipes and /dev/null use the same matcher. When nobody reads the answer, the exit status is that of ripgrep: 0 up to its last 8 KiB, otherwise 1. Binary files and configured searches delegate to ripgrep. A leading `--no-config` disables configuration. |
| `rg [OPTIONS] PATTERN [FOLDER or FILE]...`, `rg --files` | Folders, named files, the current folder and standard input, without starting ripgrep. It reads `.gitignore`, `.ignore`, `.rgignore`, `.git/info/exclude` and the global Git ignore file, and it skips hidden and binary files, as ripgrep does. Options: `-n`, `-N`, `-i`, `-s`, `-v`, `-x`, `-w`, `-F`, `-e`, `-l`, `-c`, `-H`, `-I`, `-A`, `-B`, `-C`, `-g`, `-u`, `-uu`, `-j`, `-o`, `-m`, `-d`, `-t`, `--hidden`, `--no-ignore`, `--files`, `--sort path`, `--color never`, `--no-heading`, `--no-messages`, `--no-config` and their long names. `-t` knows css, go, html, java, js, json, kotlin, md, py, rust, sql, swift, toml, ts, txt, vue and yaml. `-o` and `-m` go without context lines. A path that does not exist gives the message and code 2 of ripgrep, the others are searched. A folder can be named by a link. In a worktree the list `info/exclude` of its repository counts. Paths always come sorted. Ripgrep itself answers for other options, a configuration file, look-around, UTF-16 text, text files over 64 MiB, folders it may not read and a pipe that pauses for 50 ms. With inherited stdin, `rg -l` goes directly to ripgrep so that it can leave bytes unread after a match. |
| `grep -nE -B2 '^(a\|b)+$' FILE...` | Patterns in named files of up to 2 MiB each, with `-n`, `-i`, `-v`, `-x`, `-c`, `-l`, `-H`, `-e`, `-F`, `-A`, `-B` and `-C` before or after the files. This needs C semantics. `-o` with one pattern that always takes at least one character works too. When that is a word or several, with any characters around them, the file can have any size: `.{250}WORD.{250}` in a file of 49 MB took grep itself minutes. With `-o` a file over 64 KiB is read in pieces of 32 KiB, and what was found comes out in the blocks of macOS grep, so `head` can end the search. A line can have 64 MiB there. `-w`, `-m`, `-b`, back references and `-o` with `-v`, `-x` or lines around a match go to grep itself. |
| `grep -nE '^error[[:space:]]+' FILE` | Match a simple ASCII literal of up to 128 bytes at the start of a record followed by whitespace. Also `grep -E`, `grep -En`, `rg` and `rg -n`. Standalone grep delegates when a non-ASCII byte after the literal needs locale-specific classification. |
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. Use `-F`, `-Fn`, `-nF`, `-F -n` or `-n -F` on bounded text or for sparse output. `-Fc` and `-cF` stream counts. |
| `grep -c '^' FILE` | Stream record counts. Also `-c '$'` and `-c ''`. An empty input prints zero with status 1. |
| `grep -c '^$' FILE` | Count empty lines. Use `-c '.'` or `-c '^.'` for nonempty lines. `-vc` and `-cv` invert these three patterns. A zero count returns 1. |
| `grep -rn '^error' DIR` | Match a simple ASCII prefix in a directory search on macOS. Also `-r` and `-rl`. Fixed-string searches still treat the caret literally. |
| `grep -c '^error' FILE` | Match a literal at the start, end (`error$`) or on its own (`^error$`). Also plain `grep` and `-n`. `-F` treats the anchors as literal characters. |
| `grep -Fx TEXT FILE` | Match an entire literal line. Also `-xF`, `-Fxc`, `-Fcx`, `-Fxn`, `-Fnx`. Use `-x`, `-nx`, `-xn`, `-xc` or `-cx` for a simple literal with optional anchors. |
| `grep TEXT FILE` | Also `-n` and `-c`. Invert the match with `-v`, `-vn`, `-nv`, `-vc`, `-cv`, `-vF` or `-Fv`. A nonempty literal can contain ASCII letters, digits, spaces, underscores and hyphens, with no leading hyphen. For literals of at most 64 bytes, use `-i`, `-in`, `-ni`, `-ic` or `-ci` for ASCII case-insensitive matching. Count forms stream. Inverted output requires bounded input. Other forms can also stream larger files when results fit the output limit. |
| `cut -d : -f 2 FILE` | One non-LF byte delimiter, one field from 1 through 2048. In UTF-8 locales, validate bounded text before splitting fields. Also `-d: -f2`, `-f 2` and `-f2` (default tab). |
| `cut -b 8-19 FILE` | One byte, bounded range or suffix (`8`, `8-19`, `8-`). Also attached flags. `-c` counts bytes in the C or POSIX locale and characters of valid text in UTF-8 locales. |
| `head FILE`, `tail FILE` | Default 10 lines. Use `-n N` for lines or `-c N` for bytes with positive decimal counts. Tail delegates leading zeros because BSD interprets them as octal. |
| `cat [-n] FILE` | Byte copy or BSD line numbering, including blank lines |
| `nl FILE`, `nl -ba FILE` | Number nonempty lines or all lines on bounded text. Also `-b a`. Files containing `\:` use native page handling. |
| `sed -n '$p' FILE` | Print the final record with its original line ending. Empty input produces no output. |
| `sed -n '/^error/=' FILE` | Print the line number of each match, starting at 1. |
| `sed -n '/^error/p' FILE` | Filter records with the same ASCII literals and optional anchors as the awk filters. Preserve a missing final newline. |
| `sed -n '$=' FILE` | Stream the total record count. No output on empty input. |
| `sed -n 30,100p FILE` | One positive line number (`30p`) or an inclusive ascending range. Reads to EOF to catch errors. |
| `sed -n '1,3p;20,22p' FILE` | Up to 128 numeric print commands separated by semicolons or supplied with repeated `-e`. Overlapping lines print once per matching command in file order. Above 128 KiB the CLI and worker scan blocks, keep selected bytes once and validate through EOF. A record or selected input over 32 MiB leaves this path. The shell's embedded reader keeps its existing 8 MiB input limit. |
| `sed -n '/^fn main/,/^}/p' FILE` | Lines from one match to another, also `/a/,+5p`, `10,/b/p`, `/a/,$p`, several commands with `;` or `-e`, and `-E`. One text file up to 8 MiB. |
| `sed 's/old/new/g' FILE` | Global literal substitution on bounded text. ASCII letters, digits, spaces, underscores and hyphens. Search length 1–128 bytes, replacement may be empty. |
| `ls [-1AadlrStT] [NAME]...` | Any number of files and folders, also long lists such as `ls -la` and `ls -ltr`, in the C locale, `en_US.UTF-8` and `C.UTF-8`. A missing name is reported as by macOS with status 1. Devices in a long list, a tab next to a symbol in a UTF-8 locale, color or block size settings and root delegate. |
| `find DIR [-maxdepth N] [-name PATTERN] [-type KIND] [-print]` | Physical walk, including hidden names. Use a positive depth, `f`, `d` or `l` and either order of name and type. Names allow ASCII letters, digits, spaces, `._+-` and an optional leading or trailing `*`. Use `-print0` for NUL separators. |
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

**Files from 2 MiB** are read by up to six threads in the standalone command. This covers literal `grep`, `rg`, `sed` and `awk` searches, `grep -E` word lists, literal substitutions, `cut`, first-level `awk` fields, `cat -n`, `nl -ba`, `rev`, `tr`, `wc`, `wc -w` and record counts. Each thread takes complete lines from a region of at most 1 MiB, and the results are written in file order. Results that depend on valid text stay private up to 16 MiB. Beyond that the whole file is checked first and read a second time, so there is no output limit. The commands use more processor time at once than a single thread, but about the same in total. With standard output on `/dev/null`, `grep` and `rg` stop at the first match.

**Text order in UTF-8 locales** follows macOS in `sort`, `sort -u`, `sort -r`, `uniq`, `uniq -c`, `comm` and `ls` as standalone commands. `en_US.UTF-8` and `C.UTF-8` are supported. macOS has no sort weight for most symbols and scripts. Next to tabs its comparisons of such text contradict each other, and many symbols compare as equal. In `en_US.UTF-8`, `sort` and `ls` therefore leave input to the native tool when it combines tabs with characters other than ASCII and the letters from `À` to `ÿ`, or when it contains control characters. All four commands delegate when two different lines compare as equal. `wc`, `wc -w`, first-level `awk` fields and `tr` without classes also run in these locales on valid text. `sort` reads files from 2 MiB on several threads, up to 1 GiB in the C locale and 64 MiB in UTF-8 locales. Printable ASCII is ordered without loading the locale while the text order table of macOS is the one JUtils was compared with (macOS 27.0.1). With another table the result is the same and sorting takes longer.

**Filtered awk and sed output** uses the same record checks and delays writes until EOF. Non-inverted grep can stream inputs from 128 KiB when the largest possible result fits the output limit. In the worker it also streams files larger than 32 MiB and returns up to 32 MiB of results, with a limit of 2,147,483,647 input records for numbered results. Numeric awk ranges buffer only the selected records, up to 32 MiB. This keeps native fallback possible even if binary data appears late in a file.

**Deduplication** with `awk '!seen[$0]++'` or large `sort -u` streams complete records, retaining at most 262,144 distinct lines and 16 MiB of key bytes. Each record must fit within 32 MiB and contain no NUL. Larger sets delegate when invoked separately.

### Count matching lines

Use `jutils rg -cF ERROR build.log` to count lines containing a literal, or `jutils rg -vcF ERROR build.log` to count the other lines. Multiple hits on a line count once. The last line can lack a newline. When no lines qualify, ripgrep omits the count and exits 1 for a single file.

For supported searches the CLI checks the file and keeps a running count without storing the positions of matches. On named regular files from 2 to 64 MiB, supported ASCII literal counts read 128 KiB blocks. Only a line crossing a boundary needs extra space. A NUL byte or UTF-16 marker leaves the count to ripgrep. Directory searches, pipe input and other patterns keep their previous buffering. The same counting logic applies in a CLI batch. The MCP server has a separate set of supported reads.

### Limit a search preview

For one regular file, `jutils batch rg -nF ERROR build.log :: head -5` keeps at most five selected matches during a supported search. The file still gets checked for binary content. Context lines count toward the final five output lines. A count needs every match and a directory search can require the original commands. A miss still reports the failed stage. The `::` syntax belongs to the CLI. For MCP use the documented read arrays.

### Read several forms in one call

Use captured output for the fast paths. The CLI, batch, agent and `jutils_read` share the following read operations. The agent and MCP still require physical paths inside the session root.

| Example | Limits and fallback |
| --- | --- |
| `grep -nE '^Error\|failed$' log`, `grep -F -e foo -e bar log` | One text file, up to 128 literal alternatives with optional anchors for ERE. Flags include `-n`, `-v`, `-c`, `-h` and byte-locale `-i`. Other expressions follow the row for patterns in named files. |
| `shasum -a 256 a b` | Streams regular files through macOS CommonCrypto. Other algorithms delegate. |
| `sed -n '10,20p;15p' log`, `sed -n -e 1p -e 3,5p log` | Decimal addresses in input order. Overlaps print once per matching command. |
| `head -6 log`, `tail -1 log`, `wc -l a b` | Positive short counts without leading zeros. Multiple paths print the BSD total. |
| `ls -t src` | In a session: byte locale, one physical directory, no color overrides. The command line takes the forms above. |

Other bounded reads include `date -u +%Y-%m-%d`, `rev file` and, in byte order, `comm -23 left right` on sorted newline-terminated text. Uncertain forms such as timezone names and unterminated sort input on a 4 KiB boundary delegate, or are refused in a batch. A batch never launches a fallback program.

### Replace exact text with the standalone CLI

Run `jutils replace notes.txt --files old.txt new.txt` or `jutils replace notes.txt < edits.json` with a JSON array such as `[{"old":"first","new":"second"}]`. Repeat `--files OLD NEW` for more pairs. All rules match the original UTF-8 text. Missing or ambiguous matches report counts and line numbers with status 1. Place `--all` after the target for all nonoverlapping matches. Replace refuses symlinks in every path component, including parent directories below the working folder. Absolute paths may start with the standard macOS aliases `/tmp`, `/var` or `/etc`. Directories, hard links, immutable and append-only targets, NUL bytes and overlapping edits are refused before publication. Batch, the embedded library, the agent and MCP cannot invoke this write.

On macOS the CLI refuses multiple hard links. It locks the original and temporary files, copies and checks mode, owner, group, ACL, flags and extended attributes, then exchanges the two names atomically. Identical edits keep the original inode. Supply replacement newlines exactly as wanted. Other bytes, including CRLF and a missing last newline, stay intact.

The CLI verifies the displaced file against the original input. On a mismatch it swaps back and reports failure. If a further save or filesystem error prevents safe recovery, it reports the retained file path. A reader can see the proposed content before rollback. The locks are advisory. Avoid simultaneous edits from tools that ignore them. A writer with the old inode open can still write to that inode after verification and lose its edit when the last descriptor closes.

### Run a test or build

`jutils run [--log NEW_FILE] COMMAND [ARG ...]` runs one command without a shell. It prints the path of the log first, so a run in the background can be followed with `jutils wait text LOG 'jutils run: exit'`. Standard output and standard error go into this log in the order they were written.

Output up to 6 KB is then shown whole. For longer output the answer has the report of `jutils failures`, at most 200 lines, and always the last 20 lines, because a stopped runner may leave no summary. The last line has the exit code, the time and the size of the log.

The exit code of the command is returned, or 128 plus the signal number. 127 and 126 mean that it could not start, 2 means wrong use. An existing log is never overwritten. A full disk does not change the exit code, the answer then says `log incomplete`. SIGTERM, SIGINT and SIGHUP sent to JUtils are passed on to the command. Ctrl-C in a terminal reaches it only once. A program that signals the whole process group with `killpg` reaches the command twice, because JUtils cannot tell this from a signal to itself alone, and a signal that is lost would be worse. Logs are readable only by you and stay in the temporary folder until macOS removes them. They can hold whatever the command prints, so keep them private.

### Batch short reads

In `batch`, the commands run one after another and share one output buffer. Each reads its named input as it is then. An `rg` or `grep -r` that goes through folders of an earlier one in the same batch does not open their files again: up to 32 MiB of files, and for `rg` the lists of the folders, stay in the memory of this process until it ends. That is only for what a later search of the batch goes through. Before each use macOS tells by its count of changes, without opening the file, whether it is still the same. What has changed or is new is read, and on a disk without such a count everything. So put the searches of one question into one batch. This is not for an `rg` that ends early with `:: head` or a `grep -r` with a filter. JUtils concatenates the results byte for byte without adding separators. Every command runs. One that returns nonzero is named on stderr, and the first nonzero status is returned at the end. For example, a grep with no matches returns 1. Commands that read stdin advance the same stream.

Batch accepts recursive grep, also in forms that macOS grep has to answer. `grep` takes its options before or after the pattern, and `stat -f FORMAT` works too. `find` takes several folders and the tests that only read, such as `-not`, `-path`, `-prune`, `-mtime` and `-size`. It refuses `-exec`, `-delete` and `-fprint`.

These start the program of macOS when JUtils has no answer of its own, with the same bytes, messages and exit code:

- `sed` with addresses and `p`, `d`, `q` or `=`, also in braces and with `-E`. Other commands such as `s`, `w` and `r` are refused.
- `awk [-F SEPARATOR] [-v NAME=VALUE] PROGRAM FILE`, also after `::`. It runs with `-safe`, so awk itself refuses `system`, pipes and output files. `getline`, `ENVIRON` and `-f` are refused.
- `ls -R`, `diff` of two files, and `sort`, `cut`, `uniq`, `nl` and `rev` with files.
- `git grep`, and `grep --block` with the same answer as alone. Both also take filters.
- ripgrep for its rarer options. Without one in `PATH` the one of Homebrew is used, as long as `/usr/bin` is in `PATH`.

A folder among the files of `wc`, `cat`, `head` or `grep` does not refuse the read: the tool says what it thinks of it and goes on. A pipe or device does.

Batch accepts UTF-8 arguments, the read-only Rust forms above, and the `pipe` grammar below. An unsupported form or an unavailable input gives status 2, and later commands still run. The message names the option, script or name that is the reason and what to write instead, as in `batch stage 2 (find) unavailable: -delete, a batch only reads: …`. An empty stage refuses the whole batch with status 2. Use separate invocations for GNU tools, broader BSD flags or operations that require separate approvals.

Read-only Git commands such as `git status`, `git log` and `git diff` also run in a batch. In an ordinary working tree `git status --short` and `git diff` start no Git there. Settings of the repository cannot start a program there. Like plain Git, `git diff` can refresh time stamps in `.git/index`. Uncommitted changes inside a submodule are left out of `status` and `diff` without a message. A changed file that needs a clean filter such as Git LFS is an error. Git is refused when the caller sets `GIT_CONFIG_PARAMETERS`. Use plain Git in those cases.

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

In a batch, a chain with `::` runs in one process as long as each stage is one JUtils reads itself: `head` and `tail` with a line count, `cut -c`, `-b` or `-d -f`, `sed -n` with line or pattern ranges, `grep` and `rg` without files, `sort` with `-n`, `-r` or `-u`, `uniq`, `uniq -c`, `rev`, simple forms of `tr`, `wc -l` and `cat`. The chain can begin with any read of a batch, also `sort FILE`, `uniq FILE` or `sed -n '/a/,/b/p' FILE`. The first stage that needs another program, and every stage after it, gets the text through a pipe. A search of a folder with `head` after it starts its programs, so that `head` can stop the search. For one supported file search, `cut -c1-N` can trim each hit before the 8 MiB buffer limit applies. Otherwise the chain delegates oversized output and malformed text in a UTF-8 locale. External programs can report an early pipe close when a later filter stops.

For a short view of long records, use `LC_ALL=C jutils batch tail -5 build.log :: cut -c1-200`. JUtils starts at the end in 8 KiB blocks and grows its reads to 128 KiB if it needs earlier lines. In the C locale, one backward pass can keep up to 1,024 bytes from each of the last 128 lines. Longer previews and `head` still discard unneeded columns as they read. For character positions keep a UTF-8 locale. When a character crosses a block boundary, the ordinary reader handles the stage before any output is committed.

In `jutils_read`, send `["preview","tail","5","200","build.log"]` for the same byte limits. Use `["tail","-5","build.log"]` when you need the full lines. The [worker](worker.md) accepts this preview as one read. The `::` syntax belongs to the CLI.

### Git and agents

The [JUtils skill](../.agents/skills/jutils/SKILL.md) helps Codex and Claude Code trace related symbols, inspect files and batch compatible reads. See the [command guide](agent-commands.md) for common tasks. Use [JBash](https://github.com/JudeMurphy/JBash/blob/main/docs/guide.md#agent-skill) for shell control flow and opt-in pipeline fusion. Use [JTerm](https://github.com/JudeMurphy/JTerm/blob/main/docs/guide.md#agent-skill) for a visible session, or `jterm-exec` when a noninteractive runner needs a JTerm entry point. Both agents share the same skill in this checkout. See [the worker guide](worker.md) for stdio, MCP, per-read errors and explicit Git permissions.

| Agent | Example prompt |
| --- | --- |
| Claude Code | `/jutils Count lines containing "fn " in src/main.rs and show the first five lines.` |
| Codex | `$jutils Trace context_row and with_sources together. Check their callers and suggest relevant tests.` |

To adopt JUtils in another project, make the trusted binary available to the agent. Copy the [skill folder](../.agents/skills/jutils) to `.claude/skills/jutils` for Claude Code or `.agents/skills/jutils` for Codex. For both, keep the Codex folder and the relative symlink `.claude/skills/jutils` → `../../.agents/skills/jutils` used here. Copying the link alone leaves it without a target. Remove the project skill entries to opt out.

#### Git routing

| Invocation | Git executable |
| --- | --- |
| `jutils git log -N` with `--oneline` or a `--format` of `%H`, `%h`, `%s`, `%b`, `%B`, `%n`, `%%`, the dates `%ad`, `%as`, `%ai`, `%aI`, `%at` and the same of the committer such as `%cd`, also with `--date=short`, and one start at most. `show REV:FILE`. `rev-parse NAME...`, `--short` or `--short=N` with one name, `--show-toplevel` or `--is-inside-work-tree`. `cat-file -e`, `-t`, `-p` or `blob` with one name. `branch --show-current`. Each also after `-C PATH` or `--no-pager`, the reads also with `apple-git`, and `log`, `show` and `rev-parse` in a batch | None. JUtils reads the refs, packs and settings itself |
| Standalone on macOS: `jutils git status --porcelain` or `--porcelain=v1`, and from the top folder `status --short` or `-s`. Both also with `--branch` or `-b`, as in `status -sb`, with paths, each a tracked file or a folder that holds one, and after `-C DIR` or `--no-pager`. In a batch too, and outside one also after `--no-optional-locks` or `--no-lazy-fetch` | None for an ordinary working tree. JUtils reads the index, looks once at every tracked file and lists only the folders that hold names the index does not know. It follows `.gitignore`, `.gitattributes`, `info/exclude`, `info/attributes` and the files of the user. Nothing is saved between calls. With `--branch` JUtils also reads the commits that only the branch or only the branch it follows has. Git answers before the first commit, for more than 4,000 commits, for branches that merge each other all the time, when dates of commits run backwards, for unusual settings of a server and when the language is not English. For staged changes it reads the folders of HEAD that are not those of the index. Git gives the whole answer when some staged files are new and others are gone, since one can be the other under a new name, for conflicts, submodules, sparse checkouts, ignore files that are links, index versions other than 2, names that Git would write with escapes, private files and folders that would have to be opened, and whenever Git would write its index. For a changed file with a filter, another encoding or converted line ends Git answers only when the file still has the size that the index knows: another size is a change without a look at the content, for Git too. Whether something is staged in a folder comes from the tree that Git itself notes in the index, so an index made by hand can hide that. When PATH selects Apple Git, JUtils can start the selected Xcode Git directly for this. Developer overrides and submodules keep the normal Git launcher |
| Standalone on macOS: `jutils git diff` for the files, with `--cached` or `--staged` for the index, and with `REV`, `REV REV`, `REV..REV` or `REV...REV`. As text, also with `-UN`, or with `--stat`, `--name-only`, `--name-status`, `--check` or `--quiet`, and each with `--exit-code`, `--no-renames`, `--no-color`, `--no-ext-diff` and paths with `*`, `?` or `:!`. Also after `-C DIR`, `--no-pager`, `--no-optional-locks` or `--no-lazy-fetch`. In a batch the options that it approves, with exit status 0 | None for an ordinary working tree. JUtils reads the index, the folders of a commit that are not those of the index, and the files that changed. For names or an exit status alone it reads such a file only when it has the size of the old one. It finds and places the changed lines by the rules of Git. Nothing is saved between calls. Git gives the whole answer for every other option, when some files are new and others are gone, since one can be the other under a new name (not with `--no-renames` or `--quiet`), when `--check` finds a mistake, for a file that became a link, a changed file with a filter, another encoding, converted line ends or, as text, a driver of its own, for changed private files unless names or an exit status are enough, for files of 8 MiB, texts that take more than 64 MiB at the same time with 32 bytes for each line, answers over 32 MiB and an output file that is one of the changed files, for `REV...REV` without exactly one common commit, whenever Git would write its index because a file was only touched, and for the repositories that `status` leaves to it |
| Standalone on macOS: `jutils git grep` in the files of the working tree, with `-n`, `-i`, `-I`, `-h`, `-H`, `-l`, `-c`, `-q`, `-E`, `-F`, `-G`, `-e`, `-o`, `-A`, `-B`, `-C`, their long names, and paths with `*`, `?` or `:!`. Also after `-C DIR`, `--no-pager`, `--no-optional-locks` or `--no-lazy-fetch` | None for an ordinary working tree. JUtils takes the names from the index and reads the files on at most four threads. In a search of 64 files or more on an APFS volume, a file of up to 32 KB comes out of a pack of the repository instead when nobody has written it since Git looked at it: inode, size, owner, rights and both times are those of the index, to the nanosecond. Every write there gives a file a new time of change that no program can set back. Only a program that changes a file through its memory gives it that time later, when it saves or closes the file. Until then this search shows the text before that change, as `git status` does, while Git's own `grep` shows the new one. A file that a filter wrote with other text of the same length, before its line was taken out of `.gitattributes`, is shown as the repository has it, too. Order, bytes and exit status are those of Git. The answer is written when all files are read. When its reader is `head -n 40`, directly or behind `cut`, JBash says so in the name of the process, `jutils:40`. Then the search ends with the file that has the last of these lines, and what comes behind it can be missing. That does not hold for the files of a commit. Private files are not opened: Git searches those alone, and their lines are put in their place. With the name of one commit, as in `jutils git grep -n word HEAD -- src`, the search reads the objects of the repository instead. Git gives the whole answer for every other option, for a commit with private files among the named ones, for patterns that both tools could read in another way, for files over 64 MiB and answers over 32 MiB, and for the repositories that `status` leaves to it |
| Standalone on macOS: `jutils git log` with one `-S TEXT` or `-G PATTERN`, with `--oneline`, `--format`, `--date`, `--stat`, `-p`, `--name-only` and other options that change only how a commit is written, with `-N` or `--reverse`, one start at most and paths after `--`. Also after `-C DIR`, `--no-pager` or `--no-optional-locks`, and with `apple-git` | JUtils finds the commits on up to eight cores, and on fewer when others need them. With `--oneline` or a `--format` of `log -N` above it writes them itself, as soon as they are found, and the same Git only says which of the uncertain ones are hits. A commit is uncertain when a new file can be another one that is gone, with a few other lines, for submodules and for files over 8 MiB, and with `-G` for lines that only moved, for a binary file, one that a `.gitattributes` names binary or gives a driver, and a pattern that some languages read in another way. A Git looks at them each time the search has done as much work as a start of Git takes, the first time after a quarter of that. The search begins with the four newest commits, or with one for `-N`, mostly takes twice as many each time and stops when it has enough. On a busy Mac it takes only four more each time while it finds hits. It also ends when nobody reads any more, as after `| head -5`, mostly with code 0 where Git alone has 141. For every other format, `--stat`, `-p` and the other lists of files the same Git gets the call as it is. When it writes nothing for 50 ms and for as long as it took up to its last commit, the search looks for the commits beside it, and a second Git gets only these. That one takes over as soon as it is further than the first one and has written the same up to there. When something differs, one of them has a message or the second one an error, or behind 16 MiB, the first one goes on. Without a commit that can be meant it is stopped. When only the process of JUtils is killed, a Git goes on until it has something to write. Warnings of Git about a file with attributes can be missing. Git gets the call as it is, without a search beside it, with ranges, `-G` together with `-N` when JUtils does not know a rule in the top `.gitattributes`, `--all`, `--since`, `-i`, `--follow` and every other option or value, with a setting for `diff`, when the answer names branches or tags as with `--decorate`, `%d` or `%(describe)`, since one can move during the search, when a `.gitattributes` in the index is missing or different in its folder, when JUtils cannot read the index, as with a submodule, a conflict, version 4, names beyond ASCII or 8 MiB, for paths with `..`, `?`, `[` or two stars, for a pattern that has an alternative without two plain letters in a row, a class such as `[[:space:]]` or an escape such as `\b`, for histories of more than a million commits, and when all paths are files of less than 64 KiB, where Git alone is faster. When more than a quarter of the newest 32 commits are uncertain, one Git goes on behind those that are written |
| `jutils git ...` in every other form | Git from PATH with the original arguments |
| `jutils apple-git ...` | Xcode Git for `status`, `diff`, `log`, `show`, `grep`, `cat-file`, `rev-parse`, `ls-files`, `ls-tree` or `blame`, optionally after `-C PATH` or `--no-pager` |
| `jutils apple-git ...` with other global options, mutations, other commands, missing Xcode Git, another selected developer folder or `DEVELOPER_DIR` set | `/usr/bin/git` |

JUtils answers all these forms only with the Git of Homebrew or Xcode on PATH and captured output. It starts Git when a setting could change the answer (`log.*`, `format.*`, `include`, `color.ui=always` and every setting it does not know), when another `GIT_*` variable is set, for replaced history, for partial clones, for objects of another repository, for names with two meanings and for every error.

Use `apple-git` only when the agent permits it. See the [Git benchmarks](benchmarks.md#git-throughput) for the cost of each route. Git handles history, filters, attributes, hooks, repository discovery, index updates and errors.

1. **Claude Code and Codex** — Request the exact executable and arguments in the project session. Preserve approval rules for every underlying operation. A blanket allow rule would also permit file removal, delegated Git mutations and awk programs.
2. **JBash** — From this checkout, run `jbash -c './target/release/jutils wc -l src/main.rs'`.
3. **RTK** — Run `LC_ALL=C rtk run ./target/release/jutils grep -aF name Cargo.toml`. Call JUtils directly when comparing exact bytes.
4. **Rollback** — Remove your own JUtils copy and any opt-in project instructions. System binaries, PATH and global agent settings remain untouched.

<details>
<summary><strong>How the Rust paths handle data</strong></summary>

Streaming normally uses 128 KiB blocks. For `head`, `tail` and numeric `sed` ranges, short reads through line 128 or from the last 128 lines use 8 KiB windows. [memchr](https://docs.rs/memchr/) selects supported SIMD implementations for byte and substring searches, including runtime AVX2 detection on Intel, baseline NEON on Apple Silicon and portable fallbacks. Searches for several words or with `-i` find candidates in blocks of 16 bytes with the packed search of [aho-corasick](https://docs.rs/aho-corasick/) and compare the whole word there. Search and cut retain a split record across reads, so memory can grow with the longest line.

Literal substitution scans for non-overlapping matches across the file and copies the gaps directly to the output buffer. Delimited `awk` and `cut` share a byte scanner but handle missing fields differently. For adjacent duplicates, `uniq` and `sort` compare progressively larger groups of identical records, then narrow down where each run ends. For `cat -n` and `nl`, JUtils initializes a decimal counter once and advances the digits in place. Most lines need only the final digit to change.

For `sort -u` and `awk '!seen[$0]++'`, JUtils looks for a repeating group of whole lines. Before skipping any copies, it checks the entire overlapping byte range, including the last line. If a single byte differs, it processes the full input span. For large blocks of interleaved names, a 2,048-slot table uses the last eight bytes to locate a candidate. Only a full byte match can skip a lookup. The table expires at the end of the block. The streaming deduplicator keeps one copy of each distinct key and preserves first appearance for awk and byte order for sort.

On macOS, `ls` and `find` read directory entries in libc’s buffered order and pack file names into one allocation that grows with the listing. `ls` sorts offsets into that buffer. With `-l`, `-t` or `-S` it asks for the details of hundreds of plain files on APFS at once. Folders, links, compressed files, files with an access list and other file systems are asked one by one. `find` checks the file type on each entry. Recursive searches open child directories relative to the parent descriptor without following symlinks. An unknown type during recursion triggers standalone fallback.

For [file comparisons](../src/diff.rs), JUtils compares 128 KiB blocks and counts preceding lines. It keeps a window around the first difference, aligns the rest of both files at EOF and verifies the entire suffix before emitting a patch. It checks file size and modification and change times again on both open descriptors. Ambiguous alignments and edits outside the window switch to macOS diff when run standalone.

For sparse matches, `awk` searches for the requested text before splitting any fields. It checks the specified field only in candidate rows and copies the requested result directly. Line numbering counts newlines across each skipped region.

To locate lines longer than a limit, `awk` searches backward for the last newline within that limit. Every record up to that newline fits, so one search can skip several records. The maximum-length scan raises the limit as it encounters longer lines. Byte totals subtract the block’s newline count from its size.

For deep ranges, `head`, `tail`, `sed` and `awk` count newlines in whole blocks and locate individual line breaks at the boundaries. Once an `awk` range is complete, the scanner still checks the rest of the file for binary data, oversized records and read errors. When neighboring lines frequently match in a sample, `sort` sorts repeated runs together and emits every original copy. Inside a pipeline it first compares the 16 bytes behind the start that the lines share.

To count empty lines, JUtils checks adjacent newline bytes in groups of 16 with NEON or SSE2. It carries the final byte across reads and counts an initial newline as an empty line.

Word counting tracks the whitespace boundary between blocks and counts newlines in the same pass. The `awk` field counter uses the same scanner with its narrower set of separators. It uses NEON on ARM64, SSE2 on x86_64 and a scalar loop for remaining bytes.

For anchored literals, `grep`, `sed` and `awk` find candidate rows with a substring search and check the requested boundaries. Inverted grep copies consecutive nonmatching lines together. The numbered form visits each output line. Numbered output in `grep`, `cat` and `uniq` shares one decimal formatter. It preserves BSD spacing as counts grow past the minimum field width. For case-insensitive literals of 2–64 bytes, NEON or SSE2 checks the first and last bytes of 16 possible starts together. JUtils verifies the whole candidate with ASCII case folding. A scalar path handles the remaining starts.

Single-byte `tr` translates 64 bytes at a time and handles the remainder byte by byte. The M4 build uses four 16-byte NEON selections per group. Folder searches and standalone commands on files from 2 MiB use several threads. Other reads use one. Delegated tools control their own parallelism.

</details>

## Edit several files, wait, and read test logs

Use `jutils edit` to change whole lines or parts of lines in one or more files. It reads blocks from standard input:

```text
src/main.rs
<<<<<<< SEARCH
    let limit = 10;
=======
    let limit = 20;
>>>>>>> REPLACE
```

A path applies to all blocks after it, up to the next path. Every SEARCH part has to match whole lines exactly once in the file as it was at the start. With `<<<<<<< TEXT` in place of `<<<<<<< SEARCH` the old text is any part of a line, or runs over several lines, also exactly once. The line end before a marker does not count. If one block does not fit, nothing is written, the exit code is 1 and the message shows the closest lines as they are, a long line around the first difference. An empty REPLACE part deletes the lines. The answer names each file with its changed lines, `--show` prints them. A text that has a line with one of the markers needs `jutils replace`. All new files are complete on disk before the first one takes its place, so a folder without write permission or a full disk changes nothing. If another program changes a file in the moment of the exchange, the message names the files already changed.

Use `jutils replace < edits.json` for multiple files. Input example
`[{"path":"a","edits":[{"old":"first","new":"second"}]},{"path":"b","edits":[{"old":"red","new":"blue"}]}]`.
Each old value must appear exactly once in the original and spans cannot overlap. Locks and all matches are checked before publication. Each file is exchanged atomically. An interruption or I/O failure during publication can leave a completed prefix. Inspect the files before retrying. Success prints new lines with two lines of context. CLI only.

In a trusted checkout use `jutils changes` for branch, HEAD, five commits, porcelain v2 status, staged and unstaged diffs. Use the indicated Git command to expand shortened patches. Untracked files appear by name. Git starts no filter, hook or monitor that the checkout names: a changed file that needs a clean filter such as Git LFS is an error, and edits inside a submodule that are not committed there are not shown. MCP exposes `jutils_changes` with an optional relative root only on a trusted Git server.

On macOS use `jutils wait [--timeout MS] file PATH`, `text PATH LITERAL` for a growing log, or `pid PID` for process exit. The default timeout is 30 seconds. Status 0 means ready, 124 means timeout and 2 means error. Uses kqueue and rescans text on changes, including rewrites and rotation. CLI only.

Use `jutils failures LOG` or MCP `jutils_failures` with a physical relative path for Jest, Playwright, pytest, cargo and Gradle text logs. This returns failure headings, nearby diagnostics and summaries. Exit 2 indicates an unreadable or unrecognized log. Error lines printed by a test are left out once the final summary of that runner follows. Use the runner status as the result. Logs can contain sensitive data, so only use approved test logs.

### Test log benchmark

`jutils failures`, long reports from `jutils run` and MCP `jutils_failures` share the parser. It processes carriage-return updates as they arrive and carries an unfinished record across reads. It still needs space for the longest record and the report. Color escapes can cross a read boundary.

Compare the native release at `931d639` with this build. Put both binaries in the same directory and run from the checkout.

```sh
python3 bench/runner_logs.py /path/before /path/after --rounds 11 --seed 291782
```

These are group medians in milliseconds on an M3 Ultra with macOS 27.0.1, UTF-8 and warm files. Each group starts fresh commands. The harness verifies the reports before timing, starts the clock just before exec and checks each exit status. It shuffles command order in each round.

| Cargo log | 1 client, before → after | 10 clients | 30 clients |
|---|---:|---:|---:|
| 8 tests, 340 bytes | 1.91 → 1.81 | 3.52 → 3.32 | 14.19 → 13.82 |
| 32,768 tests, 1,299,670 bytes | 20.59 → 3.96 | 22.44 → 5.45 | 41.92 → 17.84 |
| Same tests with ANSI color | 20.62 → 4.81 | 24.64 → 8.00 | 44.80 → 22.15 |

The new parser won 66 of 66 pairs on the two large logs. The small case was inconclusive. On the plain large log, matching only `^test result:` took 3.25, 4.78 and 15.11 ms with ripgrep, or 8.20, 10.47 and 23.69 ms with macOS grep. The filters give the same text on this successful fixture. They skip failure diagnostics and interrupted runs. Use `--log PATH` to compare complete reports on an approved local log.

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

[Comparison tests](../tests/inspect.rs) exercise binary input, partial records, repeated lines, insertions, deletions, PID formats and concurrent readers. [Filesystem tests](../tests/mutations.rs) compare macOS output, error status, tree contents, modes, ACLs and extended attributes under a restrictive umask. They also check that compound commands reject writes.

Rust tests compare word and line counts for every pair of byte values across eight block sizes. They check adjacent newline counts against a scalar loop at every vector alignment, including short reads and dense inputs. They compare folded searches with a scalar reference at every supported literal length and across 65 alignments. They exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [directory tests](../tests/directory.rs) check traversal order, hidden entries, broken links, permission errors, symlink cycles and a directory move between reads. Generated paths exercise BSD basename and dirname behavior. Numbered excerpts cover page breaks across reads and transitions past six digits. The counter tests check every decimal width up to 20 digits. Deduplication tests include paths with matching suffixes, mutations at block boundaries and partial final repetitions. The [differential suite](../tests/differential.rs) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors, batch ordering, early exits, SIMD block boundaries, repeated sort keys, unterminated duplicates, anchored matches, record ranges, byte lengths, field totals, the 32 MiB limit, word boundaries across reads, case folding, inverted matches, incomplete final columns, octal tail counts, byte ranges, deletion escapes, count padding and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.

### Check all three tools together

The [agent stress test](../tests/agent_stack.rs) queues 100 isolated workflows through the JTerm job runner, each with a private JBash session. It checks JCore reads on both sides of an atomic file replacement, rejects a symlink outside each project, verifies CLI output and checks every dependent result and private log. The test passed at file descriptor limits of 64, 128, 256, 1,024 and 4,096 on the M4. JTerm adjusts simultaneous job count to the available descriptors. Choose trusted builds and adjust paths for your checkouts.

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

[Session regressions](../tests/session.rs) exercise code lookups and listings under a 24-descriptor limit, invalid frames, mixed successes and failures, type changes and unresolved Git merges. See the [large-reply memory check](worker.md#large-replies) for the peak RSS experiment.

With a logged-in Mac desktop and trusted builds of [JTerm](https://github.com/JudeMurphy/JTerm) and [JBash](https://github.com/JudeMurphy/JBash), run this optional check from the JUtils root. Adjust the two paths for your checkouts.

```sh
JUTILS=dist/jutils JTERM_APP=../JTerm/.build/JTerm.app JBASH=../JBash/target/universal/jbash \
  cargo test --locked --test mac_suite -- --ignored
```

The [test](../tests/mac_suite.rs) opens a temporary copy of JTerm with isolated startup files. It runs JBash on a real PTY, checks pathname expansion, a `case` filter, string appends, substring expansion, pattern trimming and array slicing, then verifies the exact bytes of a 16-command JUtils batch including field selection, line numbers and length filters. It leaves the original app and shell configuration in place.

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <a href="https://github.com/JudeMurphy/JBash">JBash</a> ·
  <strong>JUtils</strong>
</p>

### First worker request

Reuse one MCP connection for reads in the same approved project and permission scope. Even on Apple Silicon, where the standalone worker now shares the CLI's startup code, reusing a connection saves more than speeding up a new process. Intel and the shared JCore library keep their existing loaders.

Compare native release builds from `125f8df` and this revision with [first_request.py](../bench/first_request.py).

```sh
python3 -I bench/first_request.py /path/old/jutils-agent /path/new/jutils-agent --rounds 31 --seed 291855 --spawn
python3 -I bench/first_request.py /path/old/jutils-agent /path/new/jutils-agent --rounds 31 --seed 291855
```

The table shows medians for MCP with `--spawn` on an M3 Ultra, macOS 27.0.1, Python 3.15.3, UTF-8 and warm files. Each pair runs in random order. The clock starts before launching the group and stops when all first replies arrive. That includes initialization, the ready notification and `head -n 1` on a 4,102-byte file. The next read uses the same connection. The script checks every reply, stderr and exit status. CPU includes both reads and exit, averaged per worker within each round. Peak RSS is the median per worker within each round.

| Clients | First group, ms | Next group, ms | CPU per worker, ms | Peak RSS per worker, KiB | Faster first group |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2.007 → 1.486 | 0.032 → 0.033 | 1.788 → 1.269 | 3,104 → 3,152 | 31/31 |
| 10 | 3.753 → 3.195 | 0.172 → 0.160 | 2.090 → 1.634 | 3,120 → 3,160 | 27/31 |
| 30 | 8.116 → 7.649 | 0.763 → 0.701 | 3.085 → 2.621 | 3,120 → 3,168 | 21/31 |

The host launch method matters. With Python's default descriptor handling, one MCP client took 3.120 → 2.716 ms and 30 took 52.926 → 52.010 ms. The optional `--spawn` mode lets Python use `posix_spawn` and refuses inheritable descriptors above 2. Both modes also report plain worker requests. These are startup measurements. Independent warm reads showed no consistent speedup.

### Paired head and tail

To inspect both ends of one log, send one read set. For example, the following returns the last five lines first.

```json
{"reads":[["tail","-5","build.log"],["head","-n","5","build.log"]]}
```

MCP and JCore can share a verified file handle for one head and one tail on the same path. Each count can be up to 128 lines. Short counts like `-5` also qualify for automatic grouping of queued reads. For files up to 32 KiB the reader uses a single snapshot. For larger inputs it starts with 8 KiB at each end and reads more as needed. It checks the file size and timestamps again before using the pair. Each read still has a separate result, status and 256 KiB output limit. No file data is reused on a later request.

Use [the MCP preview benchmark](../bench/mcp_preview.py) with native workers from `3f75621` and this revision. It opens a connection per worker, checks both outputs in order and times from the first write until the last reply. Each file size has one warm-up per method followed by 61 shuffled rounds. The first and last five rows are different.

```sh
python3 -I bench/mcp_preview.py /path/old/jutils-agent /path/new/jutils-agent --ends --rounds 61 --seed 291846
python3 -I bench/mcp_preview.py /path/old/jutils-agent /path/new/jutils-agent --ends --rounds 61 --seed 291847 --locale C
```

Median microseconds for the group on an M3 Ultra, macOS 27.0.1, UTF-8, cached files. The columns compare the same spelling before and after. Wins count faster pairs out of 61.

| Input | Clients | `-5` before → after | Wins | `-n 5` before → after | Wins |
|---|---:|---:|---:|---:|---:|
| 4 KiB | 1 | 132 → 118 | 47 | 113 → 110 | 27 |
| 4 KiB | 10 | 341 → 230 | 61 | 248 → 242 | 36 |
| 4 KiB | 30 | 1373 → 783 | 61 | 773 → 794 | 32 |
| 128 KiB | 1 | 112 → 93 | 56 | 101 → 93 | 40 |
| 128 KiB | 10 | 383 → 268 | 61 | 314 → 282 | 46 |
| 128 KiB | 30 | 1486 → 964 | 60 | 1072 → 943 | 52 |
| 4 MiB | 1 | 112 → 102 | 44 | 124 → 104 | 50 |
| 4 MiB | 10 | 393 → 283 | 59 | 498 → 288 | 61 |
| 4 MiB | 30 | 1425 → 934 | 61 | 2106 → 951 | 60 |

The 4 KiB `-n 5` case showed no consistent gain in either locale. These times exclude worker startup, model inference and display.

### Cold and warm range reads

When scanning multiple numeric ranges in a regular file of at least 1 MiB, JUtils samples its own macOS disk read count before and after the first 128 KiB. A delay alone can come from other readers of a cached file. If the counter rises, JUtils asks macOS to read ahead up to 16 MiB. It requests the next section when 8 MiB or less remains in that window. The requests never overlap or extend past the original file size. A missing counter or a refused hint disables further requests. Other activity in the same process may affect the decision. The CLI and worker still read and validate the input through EOF before returning the selected lines.

#### Persistent MCP workers

For this comparison use Python 3.11 or later, the native worker from `da23185` (timer) and the current native worker (counter). The benchmark interleaves process launches, initializes one connection per worker and shuffles the tool and cache order for every round. It measures from sending the first request until the last reply arrives and checks each reply against the nine expected rows. Add `--warm-only` for sustained cached reads.

```sh
python3 bench/cold_ranges.py /path/timer/jutils-agent /path/counter/jutils-agent --launch mcp --mib 48 --rounds 61 --seed 291827
python3 bench/cold_ranges.py /path/counter/jutils-agent /path/timer/jutils-agent --launch mcp --mib 48 --rounds 61 --seed 291828
```

Median group time in ms on an M3 Ultra running macOS 27.0.1, UTF-8. Both runs below show timer → counter even though the second command reverses the inputs. The script counts wins for the second argument.

| Workers | Cold, first run | Cold, reversed | Cached, first run | Cached, reversed |
|---:|---:|---:|---:|---:|
| 1 | 8.71 → 7.95 | 8.90 → 8.00 | 3.37 → 3.40 | 3.43 → 3.45 |
| 10 | 10.34 → 8.39 | 10.63 → 8.50 | 5.27 → 5.35 | 5.53 → 5.37 |
| 30 | 25.79 → 23.99 | 26.20 → 25.03 | 21.77 → 20.57 | 22.53 → 21.18 |

At 30 workers the counter version won 103 of 122 cold pairs and 117 of 122 cached pairs. There was no consistent improvement with 1 or 10 workers on cached data.

#### Current CLI results

Compare `76dbe9f` (no hints) and the current CLI using the same fixture, Mac and locale. These runs include starting fresh processes. Cold means no input pages were resident immediately before launch. The device and executable caches can be warm.

```sh
python3 bench/cold_ranges.py /path/before /path/after --mawk /path/mawk --mib 48 --rounds 11 --seed 291829
```

| Clients | Cold before → after (ms) | Cached before → after (ms) | Cold macOS sed (ms) | Cold mawk (ms) |
|---:|---:|---:|---:|---:|
| 1 | 11.08 → 9.73 | 5.41 → 5.77 | 73.76 | 56.15 |
| 10 | 67.21 → 11.29 | 8.88 → 8.88 | 215.50 | 61.08 |
| 30 | 166.39 → 25.57 | 23.59 → 24.01 | 1436.08 | 100.63 |

All 33 cold pairs improved. Cached wins were 3, 5 and 7 of 11 respectively. One cached reader had a higher median. Use the paired results within each run, since system load can vary between runs.

#### Initial CLI results

[Run the benchmark](../bench/cold_ranges.py) with native releases on the same Mac. This table compares `76dbe9f` with the initial timer in `da23185`. Supply a local mawk executable to include it.

```sh
python3 bench/cold_ranges.py /path/before /path/after --mawk /path/mawk --mib 4 --rounds 21 --seed 291801
python3 bench/cold_ranges.py /path/before /path/after --mawk /path/mawk --mib 4 --rounds 21 --seed 291802 --launch barrier
python3 bench/cold_ranges.py /path/before /path/after --mawk /path/mawk --mib 48 --rounds 11 --seed 291803
```

The fixture contains 64-byte rows. All commands must print the same nine rows before timing. The benchmark shuffles tools and cache states, starts fresh commands and checks every exit. It invalidates only the temporary input mapping for cold trials. It uses `mincore` to verify zero or full page residency before each group. Executable and device caches may still be warm.

Median group time in milliseconds on an M3 Ultra, macOS 27.0.1, UTF-8, using `posix_spawn`. The last two columns compare the same cold input.

| File | Clients | Cold before → after | Warm before → after | macOS sed | mawk |
|---|---:|---:|---:|---:|---:|
| 4 MiB | 1 | 3.06 → 3.03 | 2.13 → 2.17 | 8.06 | 6.65 |
| 4 MiB | 10 | 6.03 → 3.56 | 3.44 → 3.49 | 19.27 | 8.14 |
| 4 MiB | 30 | 10.11 → 7.17 | 7.01 → 7.06 | 121.08 | 12.77 |
| 48 MiB | 1 | 10.84 → 10.91 | 5.71 → 5.90 | 74.71 | 55.87 |
| 48 MiB | 10 | 64.03 → 13.24 | 8.09 → 8.32 | 206.06 | 59.97 |
| 48 MiB | 30 | 153.29 → 27.88 | 22.41 → 21.78 | 1427.88 | 101.10 |

The new version won all 64 cold pairs at 10 and 30 clients. Some warm medians rose slightly. The separate barrier run releases forked children together just before exec. With 10 clients and cold pages it went from 7.99 to 4.80 ms (20 of 21 wins). With 30 it went from 25.29 to 24.03 ms (13 of 21 wins), too close to call.

### Wide log benchmark

Use the [shared JBash harness](https://github.com/JudeMurphy/JBash/blob/main/bench/head.py) on macOS. BEFORE and AFTER are JUtils executable paths. The baseline is 4072eef. The Mac was an M3 Ultra running macOS 27. Files were cached. Each process ran one or four tail and cut stages in a batch under LC_ALL=C. Output bytes, stderr and status were checked in every round.

```sh
python3 -I bench/head.py BEFORE AFTER --utilities --paired-only --rounds 31 --seed 291121
python3 -I bench/head.py BEFORE AFTER --utilities --rounds 3 --seed 291111
```

With four previews of 8 MiB each, 1, 10 and 30 clients went from 9.41 to 6.69 ms, 20.00 to 15.11 ms and 46.06 to 39.24 ms. Times span first launch through last completion. Peak RSS is the median of the per-wave median process peaks. A separate three-round run compared the same output through native macOS pipelines. With 30 clients, JUtils took 41.48 ms and the fastest shell, Dash, took 1,357.29 ms. The three-round control was noisy, including a 59.90 ms JUtils median for one client. Use the longer paired run for before and after comparisons.
