# Mac command guide for Codex and Claude Code

Use [JUtils](../.agents/skills/jutils/SKILL.md) for supported file reads, [JBash](https://github.com/JudeMurphy/JBash/blob/main/.agents/skills/jbash/SKILL.md) for shell logic and [JTerm](https://github.com/JudeMurphy/JTerm/blob/main/.agents/skills/jterm/SKILL.md) for streamed background jobs or a requested visible session.

After adopting the skill, invoke `$jutils` in Codex or `/jutils` in Claude Code. These examples assume trusted binaries on PATH, captured stdout, UTF-8 arguments and `COMMAND_MODE` unset or `unix2003`. JUtils automatically selects compatible fast paths. Use `LC_ALL=C` only for byte semantics. Preserve the locale for language-sensitive work.

## Choose a runner

Read a known file directly. For several unfamiliar symbols, call [`jutils_understand`](worker.md#code-context) once with `{"root":"src","query":["context_row","with_sources"]}`. Check each row’s `status` and `context` or `error`. Use a fresh request after edits.

For mixed reads in one approved project, prefer the [JUtils worker](worker.md) when the host provides it. The `jutils_read` tool accepts an array of argument lists and returns one result per read. Reuse one process across calls. For one-off CLI work, use `batch` when output can be concatenated. It runs every read, also after a miss.

```json
{"reads":[["index","files","src","main"],["index","lines","src","fn run",".rs"],["head","-n","5","README.md"]]}
```

An index search includes hidden and ignored files, skips `.git` and symlinks and matches literal bytes. Preserve the project’s ignore rules with native ripgrep when required. Never mix reads across permissions or projects. Inspect each status before using the output.

JBash automatically fuses eligible captured pipelines such as `jbash -c 'cat README.md | wc -l'`. Use `--no-fuse` when the host requires separate launches for auditing or approvals. For a noninteractive command, pass an absolute executable and arguments directly. Use [jterm-exec](https://github.com/JudeMurphy/JTerm/blob/main/docs/guide.md#run-an-agent-without-a-terminal) when the runner needs a JTerm entry point without a PTY.

## Choose the command

| Task | Example | What matters |
| --- | --- | --- |
| Locate an implementation | `rg -n -F 'fn run' src` or `rg --files -g '*.rs'` | `jutils rg` gives the same answer without starting ripgrep. Use the project's syntax search, such as `ast-grep`, for code structure. |
| Include hidden and ignored files | `jutils find src -name '*.rs' -type f` | This skips symlink targets. Omit `-type f` to include matching directories and links. Append `-print0` for NUL delimiters. Use native `find` for pruning or richer globs. |
| Find a declaration and callers | `jutils understand --root src context_row` | Check [syntax limits](worker.md#code-context) and verify the candidate references. |
| Search for any literal | `jutils search-many --root src -- TODO FIXME` | Respects .gitignore. Line 0 names generated and oversized files. The last line 0 counts every skipped file by reason. The root may lie in another repository. Repositories below the root are left out and counted, and so are built files (`.min.`, `.map`, `.bundle.js`) and tool folders such as `vendor` or `build` that the project does not ignore itself. Line 0 names up to 20 tool folders, and `--root vendor` reads one. Only one `--root`. A root without files to read is an error (2). |
| Change lines in files | `jutils edit < blocks` | Writes. Path, then SEARCH (whole lines) or TEXT (part of a line) and REPLACE. All fit exactly once or nothing changes. |
| Inspect a trusted checkout | `jutils changes` | Includes staged and unstaged patches. |
| Run a test or build | `jutils run cargo test` | The whole output stays in a private log. The answer has the failures, the last lines, the exit code and the time. The exit code of the command is returned, a pipe to `tail` would lose it. |
| Check a test log | `jutils failures tests.log` | Unrecognized input returns 2. Keep logs private. |
| Wait for output | `jutils wait --timeout 3000 text tests.log finished` | Timeout returns 124. |
| Suggest checks after edits | `jutils impact --git /usr/bin/git --root src` | Requires a trusted checkout and approved Git. Start it inside the repository, a root in another one is refused. It starts no filters or monitors: a changed file that needs a clean filter, such as Git LFS, is an error. Verify the full suite before shipping. |
| Search a known file | `jutils batch rg -nF 'fn run' src/files.rs` | This uses one explicit stage with the batch exit and pipe rules. Patterns, several files and context lines work too. Folders and ignore rules work as in ripgrep. Use ripgrep directly for a configuration file. |
| Compare files | `jutils diff -q old.rs new.rs` or `jutils diff -u old.rs new.rs` | Status 1 means different. Use a separate call if the next read must still run. Keep repository diffs with Git. |
| Check a process before a read | `jutils batch ps -p "$$" -o pid=,ppid=,pgid= ::: head -n 5 src/main.rs` | Use one live process owned by the caller. Prefer native `ps` for a single check or other formats. |
| Inspect a match with context | `jutils grep -Fn 'fn run' src/files.rs` then `jutils pipe nl -ba src/files.rs :: sed -n 40,75p` | The excerpt keeps original line numbers. Use `cat -n` in place of `nl -ba` for BSD cat numbering. |
| Check paths and links | `jutils pwd -P`, `jutils realpath src`, `jutils readlink .claude/skills/jutils` | Use `pwd -L` for a logical path. `realpath` resolves an existing path. `readlink` reports the stored target and `-n` omits the newline. |
| Inspect a build log | `jutils tail -n 40 build.log` or `jutils awk 'END {print NR}' build.log` | AWK counts a final unterminated record. `wc -l` counts LF bytes. Use native `tail -f` for a live stream. |

## When to use the shell or the original tool

Use the shell's own `pwd`, `cd`, `command -v`, `test` and globbing for shell state or a single check. A batch becomes useful when several external reads can share stdout. Use `git ls-files` for tracked files and `git ls-tree` for committed contents. A physical `find` can visit ignored files and untracked build outputs.

Run `cp`, `mkdir` and `rm` separately with the exact approved flags and paths. The [standalone forms](guide.md#compatibility) can modify files. Never combine them with read-only batches or replay a failed sequence automatically.

Keep `du`, `df`, `file`, `jq`, compilers, package managers and tests with their own implementations. Preserve environment, approvals and working directory for writes, network access and any command that may run project code. Never feed a filename list into a shell as source. For arbitrary names, keep NUL separators end to end.

## Review a change

Keep Git separate. This batch reports paths, byte sizes and modification times in epoch seconds, then a directory and two names without extensions. Use `stat -f %i` for inodes and `basename -a` to keep extensions.

```sh
git status --porcelain
git diff -- src/main.rs
LC_ALL=C jutils batch stat -f '%N %z %m' src/main.rs src/files.rs ::: \
  dirname src/main.rs ::: basename -s .rs src/main.rs src/files.rs
```

**A batch runs every stage** and joins stdout without separators. It names a miss, a missing file or an unavailable stage on stderr and returns the first nonzero status at the end. A grep miss returns 1. An unavailable stage returns 2. Retry only the affected read. Standalone commands can run native tools with their usual side effects. Respect approvals for every operation.

`LC_ALL=C jutils pipe grep -aF ERROR build.log :: wc -l` treats binary data as text and succeeds on zero matches. Check stderr. To propagate search failures, use `pipefail` and pass the path as data.

```sh
LC_ALL=C jbash -o pipefail -c 'grep -aF ERROR "$1" | wc -l' inspect ./build.log
```

## What the repositories exercise

| Source | Routing decision |
| --- | --- |
| [JUtils agent sequence](../bench/plans.rs) and [command cases](../bench/cases.rs) | Git status and diff precede grep, head, sed, cut, tail, find and a count pipeline. Git handles repository semantics. Batch only compatible reads with shared failure behavior. |
| [JBash agent workload](https://github.com/JudeMurphy/JBash/blob/main/bench/cases.rs) | Use a shell for conditional execution, `grep` into `head` and `find` into `sort`. Preserve the interpreter declared by the [JUtils release script](../scripts/release.sh) and [JTerm build checks](https://github.com/JudeMurphy/JTerm/blob/main/Tests/Build.sh). |
| [Combined Mac test](../tests/mac_suite.rs) | JTerm hosts a shell, JBash handles branching and arrays, and JUtils writes captured output. Use ⌘F to search retained terminal rows. Verify results with the runner's exit status, stderr and saved output. |
