# JUtils CLI recipes

Use UTF-8 arguments, captured stdout, regular files and `COMMAND_MODE` unset or `unix2003` for the Rust paths. Use `LC_ALL=C` for byte-oriented tasks. Preserve the requested locale for character counts and language-sensitive sorting. The examples assume a trusted `jutils` on PATH. Substitute the selected executable and paths.

## Inspect a checkout

```sh
jutils find src -name '*.rs' -type f -print0
jutils batch pwd -P ::: stat -f '%N %z %m' src/main.rs ::: dirname src/main.rs ::: basename -s .rs src/main.rs
jutils batch rg -nF 'fn main' src/main.rs
jutils batch ps -p "$$" -o pid=,ppid=,pgid= ::: head -n 5 src/main.rs
```

The physical walk includes hidden and ignored files. Pass `-print0` output to a NUL-aware reader. Use `ls -1A` or `ls -la` for a directory listing, also with several names, `stat` for the link itself, `readlink` for its stored target and `realpath` for an existing resolved path. Use macOS `ps` for isolated checks and full listings.

Use `rg -nF` in a batch for one explicit, unconfigured text file. A standalone piped `jutils rg` delegates to ripgrep. Prefer native ripgrep for recursion, configuration, BOMs or binary files. Use `diff -q A B` for equality and standalone `diff -u A B` for a patch. Status 1 means the files differ.

## Narrow logs and lists

| Task | Arguments after `jutils` |
| --- | --- |
| Match UTF-8 bytes | `grep -n -F 'café' notes` or `grep -nF 'café' notes`. No Unicode normalization. Files with invalid UTF-8 or NUL bytes go to native grep by themselves. |
| Locate literal hits | `grep -Fn ERROR report.txt` or `grep -in error report.txt` for a short ASCII term ignoring case |
| Count whole-line matches | `grep -Fxc 'src/main.rs' paths.txt` |
| Count records, including an unterminated one | `awk 'END {print NR}' report.txt`. `wc -l` counts newline bytes. |
| Extract a field | `cut -d : -f 2 report.txt` or `awk '$1 == "error" {print $2}' report.txt` |
| Print numbered text | `pipe cat -n report.txt :: sed -n 10,30p` for BSD cat formatting or `pipe nl -ba report.txt :: sed -n 10,30p` for nl |
| Identify lines longer than 120 bytes | `awk 'length($0)>120 {print NR}' report.txt` in C locale. Excludes LF and counts CR. |
| Deduplicate paths | `awk '!seen[$0]++' paths.txt` preserves first occurrence, `sort -u paths.txt` sorts and `uniq -c paths.txt` counts adjacent runs. |

Keep data out of awk programs and shell source. Use plain positive decimal line numbers without leading zeros. Prefer standalone tools for complex regular expressions, unusual operands or data that may need fallback. For the exact flag and size limits see the [command matrix](https://github.com/JudeMurphy/JUtils/blob/main/docs/guide.md#compatibility).

## Keep delegation explicit

A compatible macOS JBash can execute `jutils batch head -n 2 file ::: wc -l file` in the shell for bounded regular files. `jutils batch ls -l dir` still requires a separate supported command. The embedded reader handles no writes. Replacing a file during native grep fallback leaves the open input and its original label intact.

A chain in a batch, such as `jutils batch cat FILE :: grep -n TEXT :: cut -c1-200 :: head -20`, runs in one process. Filters JUtils does not know, such as `sort -k 2`, start their program, and the stages before them do not.

`jutils --gnu TOOL ...` requests a corresponding installed GNU tool. Use it only for requested GNU semantics. `jutils git log --oneline -5 [NAME]`, `jutils git log -5 --format='%h %as %s'`, `jutils git show REV:FILE`, `jutils git branch --show-current` and `jutils git rev-parse [--short] NAME` are answered without starting Git when no setting changes them. On macOS, `jutils git status --short`, `status --porcelain`, `git diff` and `git grep` read an ordinary working tree directly too. The [guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/guide.md#git-routing) lists what goes to Git. In every other form `jutils git` invokes PATH Git. Prefer the intended Git directly. Use `jutils apple-git` only for approved reads. It starts the Git of the selected Xcode directly, and `/usr/bin/git` when `DEVELOPER_DIR` is set or another developer folder is selected. Both wrappers can execute mutations. Preserve normal Git approval checks.

## Several patterns, ranges and files

Use `grep -nE '^Error|failed$' FILE` for anchored alternatives, or `grep -F -e abc -e xyz FILE` for literal strings. Use byte order for `grep -viE 'foo|bar' FILE`, `ls -t DIR` and `comm -23 left right`. The two comm inputs should be sorted and newline-terminated. Expressions such as `a.*b` and `-i` work in every locale.

Use `sed -n -e 1,4p -e 3p FILE` or `sed -n '1,4p;3p' FILE` to print line 3 twice. Short positive `head -6 FILE`, `tail -1 FILE`, `wc -l A B` and `shasum -a 256 A B` share the batch, agent and MCP readers. Other hash algorithms delegate.

After write approval, use `jutils replace FILE < edits.json` with `[{"old":"a","new":"b"}]`, or repeat `--files OLD_FILE NEW_FILE` pairs after FILE. Both are names of files that hold the text. Only use `--all` after FILE for intentional multiple matches. Missing or overlapping matches, ambiguous targets by default, symlinks at any depth except the macOS root aliases `/tmp`, `/var` and `/etc`, multiple hard links, NUL data and metadata copy failures stop the edit. The CLI checks the displaced file after the swap and attempts rollback if it changed. Avoid competing writers that ignore advisory locks. Inspect any reported recovery path before retrying. This is a standalone write and is refused by every read interface.
