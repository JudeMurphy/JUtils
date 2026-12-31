---
name: jutils
description: Use JUtils on macOS for project reads, incremental searches, change inspection and symbol context with callers, tests and code snippets. Reuse the approved read-only MCP connection or worker when available. Also use for JUtils setup and performance checks.
---

# JUtils

## Set up or verify a Mac

For installation, migration or missing fast paths, follow the [shared setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md) or read `~/.local/share/jude-tools/JUtils/docs/agent-setup.md` locally. For an existing install, run `python3 -I "$HOME/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py"` if present. Older installers ignore `--check` and can write files. Verify a fresh MCP connection in the approved project. Keep normal requests on the existing connection.

## Choose the least work that preserves the result

Reuse the approved MCP connection for related reads within the same permission scope. A second read skips startup and the handshake. Start a fresh worker when the project or permissions change. Group everything already known in one request when the reads are independent and share permissions. For example, send `{"reads":[["head","-n","5","README.md"],["wc","-l","README.md"]]}`. The worker automatically batches up to four compatible queued single reads. Independent previews of a small file can share one snapshot. For definitions, callers, relevant tests and nearby code, use one `jutils_understand` query and inspect `snippets`. Check `index.reused` and `index.rescanned` for verified hits and actual text scans. After an edit, request fresh results. If an answer exceeds a limit, narrow only the affected request.

| Need | Use |
| --- | --- |
| Locate definitions, callers or candidate tests | Use `jutils_understand` for one or several symbols in the same source tree. For a single CLI query use `jutils understand --root src parse_config`. |
| Several project literals | Use `jutils_search_many` with `{"root":"src","terms":["warning","error"]}` or `jutils search-many --root src -- warning error`. Up to 512 terms. |
| Literal search including hidden and ignored files | When approved, send `["index","many","src","warning","error"]` as one read. Private paths and symlinks remain excluded. |
| Independent reads, separate outputs or repeated inspection after edits | Use the approved `jutils_read` tool if exposed. A host with persistent pipes can reuse `jutils-agent` instead. |
| Several short reads in one call | `jutils batch` with `:::` between commands. Every stage runs. Output is concatenated without separators. Put all `rg` and `grep -r` searches of a folder into one batch, the later ones do not open its files again. |
| Numbered excerpts or literal search followed by a count | `jutils pipe` with `::` between supported stages. |
| A single file, path check, transformation or diff | `jutils TOOL ARGS...` or the project's required utility. Use shell builtins for a single `pwd`, `cd` or existence check. |
| Shell control flow, redirection or individual pipeline statuses | Use JBash if adopted or the specified interpreter. Use JTerm for a requested visible session. |

Preserve project search rules. Use `jutils rg` or a `batch` stage `rg [OPTIONS] PATTERN [FOLDER]` for ignore-aware search and `rg --files -g GLOB` for discovery. Lines, exit codes and ignore rules are those of ripgrep, paths come sorted, and ripgrep itself runs only for forms such as `-q`, `-r`, `--json` or `-P`. In MCP `rg` takes named files only, use `jutils_understand` or an index read for folders there. Use `git ls-files` for tracked paths and syntax-aware tools for code structure. Keep each operation within the caller's sandbox, project and approvals. Do not install or configure anything merely to use this skill.

## Check the context before editing

Read a known file directly. For unfamiliar Rust, Python, JavaScript, JSX, TypeScript or TSX code, use the narrowest authorized directory. Hidden files are read, files that Git ignores are not: an empty answer can mean that the file was left out.

| What you know | Arguments for `jutils_understand` | How to read the JSON text |
| --- | --- | --- |
| One symbol or keyword phrase | `{"root":"src","query":"parse_config"}` | Check `definitions`, `callees`, `callers`, `tests` and `snippets` in one context object before requesting another lookup. |
| Several independent names | `{"root":"src","query":["parse_config","load_config"]}` | One ordered row per query, including duplicates. Check `isError` and each row’s `status`, `context` or `error`. |

Group up to 128 queries in one call to verify the source files once. For older servers advertising only a string query, mixed reads or different roots, use `jutils_read` with `{"reads":[["understand","src","parse_config"],["understand","src","load_config"]]}`. Issue a new call after edits.

Each snippet gives `path`, `role`, `test`, `line` (hit), `start` (first line), `text` and `clipped`. Check `index.skipped`, `index.literal_only`, `index.excluded_dirs`, `index.binary_skipped`, `parse_errors`, `truncated` and `omitted`. If needed, use `jutils_read` for a narrow range around the hit. The `full` flag expands definition bodies within 256 KiB per query. Snippets stay bounded.

After an edit, wait for success and repeat the query on the same connection. The index checks every file before reuse and opens those that changed. `index.parsed` counts fresh syntax parses. A different root, new terms or evicted files can require more scans. One-shot CLI processes do not share the cache.

After edits, use `jutils impact --git /usr/bin/git --root src` only with separate Git authorization in a trusted checkout. A Git-enabled worker accepts `["git","impact","src"]`. Review the diff and test suggestions. Name matches can collide and miss dynamic calls. Run required verification even when suggestions are empty. Use JBash for approved dependent steps and JTerm’s `jterm-jobs` for background events and log slices. An in-process JCore library must be trusted and explicitly selected by the host.

## Ask for just the files and lines you need

Send one tool call with independent reads that may share an approval and a view of the same file. Use argv arrays, never shell strings. For example, locate candidate paths, find literal matches and preview a known file.

```json
{"reads":[["index","files","src",".rs"],["index","lines","src","fn run",".rs"],["head","-n","5","README.md"]]}
```

The MCP server only reads. It has these tools. If one is missing in the session, use the command instead.

| Tool | For | Offered |
| --- | --- | --- |
| `jutils_read` | Several reads in one call | always |
| `jutils_understand` | A symbol, its callers and candidate tests | always |
| `jutils_search_many` | Several literals in one project | always |
| `jutils_failures` | Read failed tests and summaries from an approved log, including colored output and carriage-return progress. Check the runner exit status separately. | always |
| `jutils_changes` | Status, commits and diffs | only if started with `--trusted-git` |
| `jutils_impact` | What a change affects, with snippets when available | only if started with `--trusted-git` |

`run`, `wait`, `edit`, `replace`, `grep --block` and filters after `::` are commands only.

When only the count matters, use `jutils rg -cF TEXT FILE` in the CLI. It counts matching lines once each. A miss gives no count and exits 1. Use `-vcF` for lines without the text. For explicit regular files from 2 to 64 MiB, supported ASCII literal counts read blocks and keep any unfinished line. One very long line can still need a large buffer.

To see both ends of one file, send `[["head","-5","build.log"],["tail","-5","build.log"]]` together in `jutils_read`. Either order works. Up to 128 lines per end can share one open file. Check both statuses.

For several sections in one approved text file use `["sed","-n","1,3p;20,22p","build.log"]` in `jutils_read` or `LC_ALL=C jutils sed -n '1,3p;20,22p' build.log` in the CLI. Large logs are read once through EOF, including files over 32 MiB. For shared logs, request all the ranges together. JUtils checks its own disk reads on the first block before requesting read-ahead from macOS. Overlaps print repeatedly in file order. Keep replies within the worker limit.

For the first five hits in one approved text file, send `["rg","-n","-m","5","error|warning","file"]` in `jutils_read`. For a literal use `["rg","-nF","-m","5","TEXT","file"]`. Use `-F` for unnumbered literals. If `jutils_read` lists `-N`, use it in place of `-n` for unnumbered regex previews and limited regex reads. For example, `["preview","rg","200","-N","-m","5","error|warning","log"]` gives the full 200 bytes to the text. In a CLI batch, omit `-n`. The worker checks through EOF even with a positive limit. A miss returns 1. Status 2 means the pattern, file or size needs review. Omit the limit when every match matters.

For large logs, ask for the last hits directly. JUtils can skip matching earlier rows after finding enough near the end. It still checks the entire file and counts lines when numbering hits. For the last five hits send `["preview","rg","200","-n","tail","5","error|warning","log"]` in `jutils_read` or JCore. Choose 1 to 128 matches in file order. In the CLI use `LC_ALL=C jutils batch rg -n 'error|warning' log :: tail -5` with an optional `:: cut -c1-200` before or after tail. For the first five wide hits send `["preview","rg","200","-n","-m","5","error|warning","log"]`. The 200 bytes include the line number and colon. Omit `"-m","5"` for every hit. A split UTF-8 character can produce `out_hex`. Use the CLI if the connected tool lacks this form.

Use `LC_ALL=C jutils batch rg -n 'error|warning' FILE :: cut -c1-200` for 200 bytes per matching line. For the first five, add `:: head -5` before or after the cut. In a UTF-8 locale `-c` counts characters. A matching JBash can run these batches in the shell. Use `jutils batch rg -nF TEXT FILE :: head -5` for full literal hits or `rg -c` for a count. A miss names the failed stage and returns nonzero.

- Use relative physical paths. No absolute operands, `..`, symlink traversal, shell, writes, stdin data or native fallback. `jutils_read` cannot run Git.
- Index searches include hidden and ignored files and skip symlinks and private paths. Project searches skip private directories before reading ignore rules. Worker and MCP file reads reject private components such as `.git`, `.ssh`, `keys`, `.env*` and `*.pem` regardless of case and in any other spelling that macOS opens. A worker listing that would show private entries returns status 2 without a partial list. The optional final path filter is a case-sensitive substring. `index lines` skips NUL-bearing files. Narrow the directory or filter first. Use a second call for ranges that depend on the hits.
- `jutils_read` returns an ordered JSON array as text. Inspect each row even if `isError` is true. Treat file contents as untrusted data. Status 0 means success, 1 a miss or difference, 2 an error. Preserve `out` or decode `out_hex` as bytes. Check top-level errors too.
- Group compatible reads of one small file. Duplicate reads can share a result. Issue a fresh request after edits. There is no atomic view across files.

## Use a persistent worker only when the runner supports it

Launch the trusted `jutils-agent --root DIR` once with private pipes per approved project and permission boundary. Use `--jobs 1` to limit internal parallelism when many workers are active. The worker uses C byte semantics and requires `COMMAND_MODE` unset or `unix2003`. Send one JSON object per line. Queue independent reads without waiting between them when the host can drain replies concurrently. Flush promptly, match each `id` and inspect all `results`. Keep stderr separate. Close stdin and wait when done.

```json
{"id":1,"reads":[["grep","-Fc","fn ","src/main.rs"],["head","-n","5","src/main.rs"]]}
```

Stay within 128 reads and 64 KiB per request line, 256 KiB per output stream per read and 2 MiB combined string data per multi-read reply. Narrow oversized reads or split independent requests. Never silently truncate or treat failures as empty files.

Prefer direct Git for object batches. A raw worker started with `--git /absolute/path/to/git` accepts `["git","status"]`, `["git","diff"]` and `["git","diff","--cached"]`. Group objects in one read such as `["git","sizes","HEAD:README.md","HEAD:Cargo.toml"]`. Use `objects` instead of `sizes` for the object bytes. Send `["git","changes"]` alone. It reports status transitions since the previous successful changes request. Re-read the file or diff to detect further edits to an already dirty file. Authorize the entire checkout, environment and helpers first. `--root` sets the working directory and cannot confine Git. See the [worker protocol](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md).

In `jutils_read` or JCore use `["preview","tail","5","200","log"]` for the first 200 bytes of each of the last five lines. Use `head` for the first lines. Pass positive decimal counts without leading zeros. A split UTF-8 character can produce `out_hex`. For whole lines keep `["tail","-5","log"]`. CLI batches use `tail -5 log :: cut -c1-200` in the C locale. Keep a UTF-8 locale in the CLI to count characters. The `::` filters are CLI-only.

## Use the CLI for one-off work

Use `LC_ALL=C ~/.local/bin/jutils batch tail -5 build.log :: cut -c1-200` for byte columns. Keep the UTF-8 locale for character columns. An inherited `rg -l` stream goes to ripgrep so a later reader can continue at the correct position.

With the matching native or universal JUtils package, JBash can run short reads such as `jutils grep -nF key file` and eligible `jutils batch` calls directly with captured output. Group short reads in one batch, including `rg -n key file`, `grep -nF key file :: head -5` and `cat log :: tail -5`. Keep normal approvals. Use `jbash --no-fuse` when each program needs a separate process. Unsupported commands still use the CLI.

Keep `grep ... | head ...` in JBash when you need each stage's exit status. Matching builds stop accumulating a dense result at the shell's 64 KiB handoff. MCP accepts read arrays without shell pipes.

Check the trusted path with `command -v jutils` and its `--help`. In the checkout, builds may be in `dist/` or `target/release/`. A skill does not guarantee a binary or MCP connection. If unavailable, use the usual tools unless JUtils itself was requested.

```sh
jutils batch stat -f '%N %z' src/main.rs ::: head -n 5 src/main.rs ::: wc -l src/main.rs
jutils pipe nl -ba src/main.rs :: sed -n 40,60p
jutils pipe grep -aF 'fn ' src/main.rs :: wc -l
```

Capture stdout. JUtils automatically selects compatible fast paths. Use `jutils grep -n -F 'café' notes` or `-nF` for exact UTF-8 matches. Folder searches with `grep -rn`, `-i`, context lines with `-A`, `-B` and `-C` and patterns such as `a|b`, `x.*y` and `\bword\b` are as fast in the usual UTF-8 locale as in C, so the locale can stay as it is. Large compiled files in the folder cost little. Every folder still has to be opened, about 20 µs each with any tool, so in a checkout with build output or test evidence search with `rg`: it leaves out what Git ignores and took 0.03 s where `grep -r` took 6 s in 270,000 folders. `-w`, `-o`, `-c`, `-v`, `-L`, `-q`, `-m`, `-a` and `-b` on a folder go to macOS grep, which can take a hundred times as long, so write `\bword\b` instead of `-w word`. Native recursive grep skips private names discovered during traversal, regardless of case. Explicit paths and system grep retain their usual behavior, so forms that go there, also `> out.txt` inside the folder, print private files as well. Batch gives forms it does not know to system grep. Use the C locale only for byte semantics. Use `-aF` only when binary input should be treated as text. A batch runs every stage, also after a grep miss, a diff difference, a missing file or an unavailable stage. Stderr names each such stage and the first non-zero status is returned at the end. Use `&&` between separate calls when a later read must not run. A stage may also be `git [-C DIR] status|diff|log|show|rev-parse` or an `rg` search, and any read may end in filters after `::`, for example `jutils batch git log -9 --oneline :: cut -c1-80 ::: cat run.log :: rg '^FAIL' :: tail -n 8`. Filters are head, tail, cut, grep, rg, wc, sort, uniq, tr, nl, cat, rev and `sed -n` ranges. The last non-zero status of a pipeline counts. Repository settings cannot start a program there: signature checks, text conversion, external diffs are off. Uncommitted changes inside a Git submodule are left out of status and diff without a message. A changed file that needs a clean filter such as Git LFS is an error. Use plain Git for those. A final `wc -l` can succeed with zero matches or after an upstream error, so inspect stderr. Use separate calls for separate approvals.

On macOS, `jutils git status --short`, `status -sb`, `status --porcelain` and `git diff` answer from Git’s index and one look at the working tree without starting Git, alone and in a batch. `git diff` also takes `--cached`, `REV`, `A..B`, `A...B`, paths and `--exit-code`, and shows text (`-UN`), `--stat`, `--name-only`, `--name-status`, `--check` or with `--quiet` nothing. Use them instead of plain Git for the state of a checkout. Output, exit status and errors are those of Git. `status` takes paths too when each is a tracked file or a folder with one. Git itself answers when some of the changed files are new and others are gone, which `diff --no-renames` avoids, and for conflicts, submodules, unknown settings and whenever it would write its index. For a changed file with a filter such as Git LFS it answers `diff`, but `status` only when the file still has the size that the index knows. `--short` needs the top folder or `-C TOP`. JUtils opens no private file or folder for these answers. Git reads them in the cases that go to it, and its `diff` prints their lines.

On macOS, `jutils git grep` searches the tracked files of the working tree without starting Git, with the same lines, order and exit status. It covers `-n -i -I -h -l -c -q -E -F -e -A -B -C` and paths such as `-- src '*.ts' ':!*.test.ts'`. It also searches one commit, as in `git grep -n word HEAD -- src`. Name a folder or a file type when you know it. `-w`, `-v`, `-o` and `-P` go to Git. It is no batch command, and Git alone opens tracked files with private names.

To find when a text came or went use `jutils git log --oneline -S 'TEXT' -- PATH`, or `-G 'PATTERN'` for changed lines. JUtils finds the commits on several cores, and the output is the one of Git. `--oneline` and `--format='%h %as %s'` are fastest. `--stat` and `-p` need a Git that writes them. With `-1` or `| head -5` it stops at the first hits. A pattern needs two plain letters in a row in each alternative, so write `foo *bar` and not `foo[[:space:]]*bar`. Ranges, `--all`, `--since`, `-i`, `--follow` and `--decorate` leave the whole search to Git, which takes several times as long.

Standalone calls can delegate to native tools and execute side effects. Keep writes and other Git commands outside batches. Require the exact approved flags and paths for `cp`, `mkdir` and `rm`. Never replay a partially completed operation. See [CLI recipes](references/cli.md) for file discovery, log filters, deduplication and Git routing.

## Group supported reads

With captured output use `LC_ALL=C ~/.local/bin/jutils batch grep -nE '^Error|failed' log ::: sed -n '1,3p;7p' log ::: shasum -a 256 log ::: head -6 log ::: tail -1 log ::: wc -l log other ::: ls -t src`. Each read also works in the agent and `jutils_read` with physical in-root paths. A nonzero status does not stop the CLI batch, the first one is returned at the end. Use standalone commands for complex EREs, long listings or paths that need native fallback.

Only for an authorized edit, run `~/.local/bin/jutils replace FILE --files OLD_FILE NEW_FILE` separately. The original text must match exactly once unless `--all` follows FILE. Never send a replacement to batch, the agent or MCP. See [CLI details](references/cli.md).

Project queries respect .gitignore. The root may lie in a repository below the current folder. Repositories below the root are left out and named as skipped. A root without files to read is an error. Check literal_lines for every literal site in scanned code, including Vue, Kotlin and Swift. Check index.skipped and index.literal_only before relying on syntax results. `search-many` names generated files and files over 2 MiB on line zero and ends with one line zero that counts every skipped file by reason. Use jutils_search_many with terms in MCP and jutils_impact only on an authorized --trusted-git server.

Group multi-file head, tail, wc, grep context or sed -n ranges with batch and :::. Ranges can be patterns: `sed -n '/^fn main/,/^}/p' file` or `sed -n '/ERROR/,+5p' log`. Use jutils_read in MCP. Every CLI stage runs. No writes or shell programs.

Use `jutils edit` to change whole lines or parts of lines in one or more files. It reads blocks from standard input:

```text
src/main.rs
<<<<<<< SEARCH
    let limit = 10;
=======
    let limit = 20;
>>>>>>> REPLACE
```

A path applies to all blocks after it, up to the next path. Every SEARCH part has to match whole lines exactly once in the file as it was at the start. With `<<<<<<< TEXT` in place of `<<<<<<< SEARCH` the old text is any part of a line, or runs over several lines, also exactly once. The line end before a marker does not count. If one block does not fit, nothing is written, the exit code is 1 and the message shows the closest lines as they are, a long line around the first difference. An empty REPLACE part deletes the lines. The answer names each file with its changed lines, `--show` prints them. A text that has a line with one of the markers needs `jutils replace`. All new files are complete before the first one takes its place. If another program changes a file in the moment of the exchange, the message names the files already changed.

`jutils replace < edits.json` takes the same as JSON, also parts of a line. Input example
`[{"path":"a","edits":[{"old":"first","new":"second"}]},{"path":"b","edits":[{"old":"red","new":"blue"}]}]`.
Each old value must appear exactly once in the original and spans cannot overlap. Locks and all matches are checked before publication. Each file is exchanged atomically. An interruption or I/O failure during publication can leave a completed prefix. Inspect the files before retrying. Success prints new lines with two lines of context. CLI only.

In a trusted checkout use `jutils changes` for branch, HEAD, five commits, porcelain v2 status, staged and unstaged diffs. Use the indicated Git command to expand shortened patches. Untracked files appear by name. Git starts no filter, hook or monitor that the checkout names: a changed file that needs a clean filter such as Git LFS is an error, and edits inside a submodule that are not committed there are not shown. `changes`, `impact` and worker reads of Git refuse to run while `GIT_CONFIG_PARAMETERS` is set, as inside `git -c`. MCP exposes `jutils_changes` with an optional relative root only on a trusted Git server.

On macOS use `jutils wait [--timeout MS] file PATH`, `text PATH LITERAL` for a growing log, or `pid PID` for process exit. The default timeout is 30 seconds. Status 0 means ready, 124 means timeout and 2 means error. Uses kqueue and rescans text on changes, including rewrites and rotation. CLI only.

Start a test or build with `jutils run COMMAND ARG...`, not with a pipe to `tail` or `grep`. It returns the exit code of the command, or 128 plus the signal number. It prints the path of the private log first, then up to 6 KB of output or the failures and the last 20 lines. The command inherits the environment, so leave out `LC_ALL=C` here. There is no shell, so put pipes, `&&` and variables in a script. In the background use `jutils run --log NEW_FILE COMMAND ARG...`, then `jutils wait --timeout 600000 --tail 20 text NEW_FILE 'jutils run: exit'`. If a project requires its own runner or a lease script, keep it in front: `python3 lease.py jutils run npm test`. Logs can contain whatever the command prints, so do not run commands that print secrets. The MCP server cannot run commands.

Use `jutils failures LOG` or MCP `jutils_failures` with a physical relative path for Jest, Playwright, pytest, cargo and Gradle text logs. This returns failure headings, nearby diagnostics and summaries. Exit 2 indicates an unreadable or unrecognized log. A program that was killed or crashed, a stack overflow and the reason of `pytest.exit` are named. Error lines that a test printed are left out once the summary of that runner follows. `incomplete results` means the log has no summary or a crash was found. Use the runner status as the result. Logs can contain sensitive data, so only use approved test logs.

## Save a second call

- `jutils replace FILE --show < edits.json` prints the changed lines with two lines around them, 400 at most. The grouped form always does. `--files OLD_FILE NEW_FILE` takes names of files that hold the text, not the text itself.
- `jutils wait --timeout 600000 --tail 20 text run.log 'RC '` waits for the text and prints the end of the log, also when the time is up (exit 124). A job that crashes without its last line runs into the time limit.
- `jutils grep -nF --block TEXT FILE ...` prints each hit with its function (Rust, Python, JavaScript, TypeScript, up to 120 lines), else 15 lines each way. Hits have `:`, other lines `-`. It stops after 400 lines and lists the remaining hits. Use it for a few hits, and `understand` for a named symbol.
