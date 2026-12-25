---
name: jutils
description: Use JUtils on macOS to compare files, inspect paths, traverse a physical source tree, print numbered excerpts, count matches or combine compatible reads through the CLI or jutils_read MCP tool in an opted-in project.
---

# JUtils

Choose JUtils for multiple path checks, physical directory walks or supported reads of named files. Use `rg` for ignore-aware discovery and `ast-grep` for syntax queries. Use JBash or the project shell for conditions, loops and general pipelines. Use JTerm for requested visible sessions. Prefer direct argv for noninteractive commands. Use `jterm-exec` if the runner requires a JTerm entry point.

Use a trusted project binary or check `command -v jutils` and `jutils --help`. In the JUtils checkout, a trusted `./dist/jutils` or `./target/release/jutils` works too. If unavailable, use the usual tools unless the user specifically needs JUtils. Respect the sandbox and approvals for every underlying command.

## Repeated project reads

When the host already exposes the approved `jutils_read` MCP tool, send independent reads together in one call. Use a private `jutils-agent` process only when the runner can keep its stdin and stdout open and enforce the same approvals throughout. Keep reads requiring separate approvals separate. Never change host configuration automatically.

```json
{"reads":[["index","files","src",".rs"],["index","lines","src","fn run",".rs"],["head","-n","5","README.md"]]}
```

Use relative physical paths. The index includes hidden and ignored files and skips symlinks and `.git`. It matches literal text. Leave semantic references to syntax-aware tools. Send a fresh request after each edit. Results are ordered, with a separate status for every read. Check errors, binary `out_hex` and misses. Narrow oversized requests. Never retry writes or bypass authorization on failure.

MCP accepts no Git, writes or shell commands. Use direct Git for object batches. A trusted runner may explicitly enable Git for the [raw worker protocol](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md) when Git and its helpers are approved. A status delta cannot tell whether the contents of an already dirty file changed.

## Choose a form

| Need | Use |
| --- | --- |
| One read or transformation | `jutils TOOL ARGS...`. Unsupported forms can run the native macOS utility, including its side effects. Use `--gnu` only for requested GNU semantics with the corresponding GNU tool installed. |
| Print a numbered excerpt | `jutils pipe nl -ba FILE :: sed -n 40,60p` keeps original line numbers. Use `cat -n` instead of `nl -ba` for BSD cat numbering. |
| Pass matching lines to a count | `pipe` with `::` between stages. It accepts the literal search below, or `cat FILE :: grep -aF TEXT` with an optional final `:: wc -l`. |
| Compare files | `diff -q A B` for equality, `diff -u A B` for patches. Status 1 means different and stops the batch. Use standalone calls for general patches and Git for repository diffs. |
| Read a process ID with other checks | `batch ps -p PID -o pid=,ppid=,pgid= ::: head -n 5 FILE`. Use macOS `ps` for a single lookup or a full listing. |
| Several reads in one process | `batch` with `:::` between commands. It appends output without separators and stops at the first nonzero status. Named files reopen and stdin is shared. |
| Independent failures or output boundaries | Use the approved worker for supported reads or separate calls. |
| Separate approvals or an operand equal to `:::` | Use separate calls. Keep ordinary shell pipes for other stages, `pipefail` or per-stage status. |

Capture stdout. Standalone Rust paths and batches expect non-terminal output, UTF-8 arguments and unset `COMMAND_MODE`. Prefer regular files. Set `LC_ALL=C` per command only when byte semantics are right. Preserve the locale for language-sensitive work. Bounded text means at most 32 MiB without NUL bytes.

```sh
# Find all manifests, including hidden and ignored trees, without following links.
LC_ALL=C jutils find . -name Cargo.toml -type f

# Inspect a known path. stat reports the link itself when given a symlink.
LC_ALL=C jutils batch pwd -P ::: stat -f '%N %z %m' src/main.rs ::: \
  dirname src/main.rs ::: basename -s .rs src/main.rs

# A zero-match count should still let the excerpt run.
LC_ALL=C jutils batch pipe grep -aF 'fn ' src/main.rs :: wc -l ::: head -n 5 src/main.rs

# Count records including a final unterminated one. wc -l counts only newline bytes.
LC_ALL=C jutils awk 'END {print NR}' report.txt

# Find a short ASCII literal ignoring case, then inspect a known range separately.
LC_ALL=C jutils grep -in error report.txt
LC_ALL=C jutils sed -n 10,30p report.txt
LC_ALL=C jutils awk 'NR>=9000 && NR<=9020 {print $2}' report.txt
LC_ALL=C jutils awk '{n+=NF} END {print n+0}' report.txt
LC_ALL=C jutils sed -n '/^error/p' report.txt
LC_ALL=C jutils sed -n '/^error/=' report.txt
LC_ALL=C jutils awk '$1 == "error" {print $2}' report.txt
LC_ALL=C jutils grep -Fxc 'src/main.rs' paths.txt
```

For approved in-process reads in byte mode with captured output, JBash can fuse pipelines such as `LC_ALL=C jbash --fuse -c 'find src -name "*.rs" | sort | head -20'`. Keep individual launches when required by the sandbox or audit policy.

Use shell builtins for a single `pwd`, `cd` or existence check. Use `realpath` for an existing physical path and `readlink` for the stored target. Use `find DIR -name '*.rs' -type f -print0` with a NUL-aware reader for arbitrary names. Avoid unbounded walks from a home directory when the project root is known.

Use `batch rg -nF TEXT FILE` for an explicit, unconfigured literal search on one text file. Use native ripgrep for recursive searches, configuration, BOMs or binary files. A standalone piped `jutils rg` also runs ripgrep to preserve closed-pipe handling. See the [agent guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-commands.md) for task examples.

For a byte limit, use `LC_ALL=C jutils awk 'length($0)>120 {print NR}' report.txt` to locate overlong lines. Use `'{if(length>max)max=length} END {print max+0}'` for the maximum or `'{n+=length($0)} END {print n+0}'` for the total. These exclude LF but count CR. Preserve the original locale when you need character counts.

Use `grep -Fn` for numbered fixed strings or `grep -Fx` to match a complete line. Non-inverted searches can handle larger files with up to 32 MiB of output. The fast `-i` forms accept up to 64 bytes of ASCII letters, digits, spaces, underscores or hyphens. For `pipe`, use a nonempty single-line literal and `-aF` only when binary input should be treated as text. Keep leading-dash operands and complex regexes with the appropriate native tool.

For large text files, use `grep -Fc needle`, `grep -c '^$'` for empty lines, `grep -c '.'` for nonempty lines, or the record counters below. They stream beyond 32 MiB. Prefer a standalone command when a NUL byte, a record over 32 MiB or more than 2,147,483,647 records could require native fallback.

For empty input, `awk 'END {print NR}'` prints zero, `sed -n '$='` prints nothing and `grep -c '^'` prints zero with status 1.

Use `awk '/error/ {print $2}'` to extract a field from matching rows. For an exact field match, use `awk '$1 == "error" {print $2}'` with a fixed word that begins with a letter. To locate matches, use `{print NR}` for line numbers or `{print NR ":" $0}` for numbered text.

For literal filters, stick to 1–128 ASCII letters, digits, spaces, underscores or hyphens. Add `^` or `$` for an anchored match. Use `tail -n 1` for a quick look at the end of a regular file. Use `sed -n '$p'` when the entire file must be read and `awk 'END {print $0}'` when you need a terminating newline even for empty input. Keep dynamic data out of awk programs. To deduplicate a path list, choose `awk '!seen[$0]++'` for first-seen order, `sort -u` for sorted output or `uniq -c` for adjacent run counts. Prefer standalone reads for large sets that may need native fallback.

Use `cut -b 8-19` for byte columns and `awk -F: '{print $2}'` for a field. For one directory, `ls -1A` includes hidden entries and `find DIR -maxdepth 1 -type f -print` selects direct regular files. See the [command matrix](https://github.com/JudeMurphy/JUtils#compatibility) for exact flags, limits, `cat`, `tr` and other forms.

## Preserve results

- A grep or ripgrep miss returns 1 and stops a batch. A final `wc -l` returns 0 for no matches. Check stderr even on success because native pipelines return the final stage's status.
- An unavailable batch stage returns 2. Keep earlier output and diagnostics. Retry only the affected read separately if appropriate. Never replay completed work or treat missing input as empty.
- Keep writes separate. `cp`, `mkdir` and `rm` require standalone calls and the usual authorization for each path. Prefer macOS for isolated operations. Never substitute clone, force or recursive flags to save time.
- Keep Git outside batches. `jutils git` delegates to PATH Git. Consider `jutils apple-git` only for approved direct `status`, `diff`, `log`, `show`, `grep`, `cat-file`, `rev-parse`, `ls-files`, `ls-tree` or `blame` reads (including `-C PATH` and `--no-pager`) with `DEVELOPER_DIR` unset and `xcrun --find git` resolving to `/Applications/Xcode.app/Contents/Developer/usr/bin/git`. Both wrappers can execute mutations. Keep normal Git approvals.
