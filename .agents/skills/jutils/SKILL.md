---
name: jutils
description: Use JUtils in an opted-in macOS project to inspect known files, count literal matches, extract fields, or batch short reads during coding and debugging.
---

# JUtils

Use the project's trusted JUtils executable. The examples assume `jutils` is on PATH. Check `command -v jutils` and `jutils --help` if availability or version is uncertain. In the JUtils checkout, an existing `./dist/jutils` or `./target/release/jutils` also works. If unavailable, use the project's usual tools. Adoption does not require installing shims, changing PATH or editing global settings.

Respect the project's search tools, sandbox and approvals for every operation. Keep recursive or ignore-aware searches with `rg` and syntax queries with `ast-grep` when those semantics matter. Use JUtils for the follow-up reads.

## Pick the command

Capture stdout. The Rust paths expect regular files, non-terminal output and `COMMAND_MODE` unset. Scope `LC_ALL=C` to individual commands when byte semantics are appropriate. Preserve the original locale for language-sensitive work.

```sh
# Locate a literal in a known text file, then inspect a line range.
LC_ALL=C jutils grep -aFn 'fn ' src/main.rs
LC_ALL=C jutils sed -n 10,30p src/main.rs

# Extract one colon-delimited field or list distinct lines in byte order.
LC_ALL=C jutils awk -F: '{print $2}' report.txt
LC_ALL=C jutils sort -u paths.txt

# Count lines without a literal, or extract byte columns from a fixed-width report.
LC_ALL=C jutils grep -vc PASS report.txt
LC_ALL=C jutils cut -b 8-19 report.txt

# Count matching lines in one scan.
LC_ALL=C jutils pipe grep -aF 'fn ' src/main.rs :: wc -l

# Gather independent results with one process launch.
LC_ALL=C jutils batch wc -l src/main.rs ::: wc -c src/main.rs
```

- **Standalone** — Use `jutils TOOL ARGS...` for one operation. Unsupported forms can execute the native utility, including its side effects. Preserve flags and quote paths and literals. Use `-aF` only for literal searches where treating binary data as text is intended.
- **Pipeline** — `::` connects stages. The supported shapes are `grep -aF TEXT FILE :: wc -l` and `cat FILE :: grep -aF TEXT` with an optional final `:: wc -l`. Keep ordinary pipes for other shapes, `pipefail`, or individual exit statuses.
- **Batch** — `:::` separates commands. Use it when ordered, concatenated output and stopping on the first nonzero status are correct. No separators are added. Each named file is reopened. Stdin is shared. Keep commands separate if they need distinct approvals, output boundaries or independent failures.

## Handle results

A standalone grep returns 1 for no match, which also stops a batch. A final `wc -l` prints zero and succeeds for no matches. Check stderr even on success because a native pipeline can report an earlier error. On an unavailable batch stage (status 2), retain earlier output and run the affected read separately for diagnostics. Never silently drop errors or replay completed work.

Keep Git outside batches. `jutils git` delegates to PATH Git. Use `jutils apple-git` for direct `status`, `diff`, `log`, `show`, `grep` or `cat-file` reads only when the project permits Xcode Git and `xcrun --find git` resolves to `/Applications/Xcode.app/Contents/Developer/usr/bin/git`. Follow the normal Git workflow and approval rules for mutations.
