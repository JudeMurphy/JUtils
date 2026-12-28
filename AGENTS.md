# JUtils for agents

Fast macOS file tools in Rust: the `jutils` command, the read-only MCP server and worker `jutils-agent`, and the library `jcore`, which JBash embeds.

## Tools

For first use, updates or missing fast paths on macOS, follow the [agent setup guide](docs/agent-setup.md). Run the read-only `check-agent-tools.py` if installed. Older installers can ignore `--check`. Confirm the approved project before configuring MCP.

- Run shell commands with JBash (`jbash -c '...'`), file reads, searches and edits with JUtils (`jutils batch`, `jutils grep`, `jutils edit`), and several light commands at once with JTerm (`jterm-jobs run`). The skills are in `.agents/skills/jutils` here and in the JBash and JTerm repositories. Use `/bin/bash` for what JBash does not know, such as `select`.
- Run tests with `jutils run cargo test --release --locked --offline`, so the exit code and the failures are kept.

## Rules

- Same bytes, same exit code, same order as the macOS tool. A form that is not proven goes to the original program, and the caller never notices.
- Every fix gets a test that fails without it. Compare new fast paths with the original program in random cases, in C and in a UTF-8 locale.
- Before a release: `python3 bench/originals.py --jutils target/release/jutils --rg "$(command -v rg)" --seed NEW`, and once more with `--worker target/release/jutils-agent`.
- Measure in the locale that people use. Compare in alternating rounds and say how many.
- A new or changed command, option, limit or default changes `.agents/skills/jutils/SKILL.md`, `docs/guide.md` and the tool descriptions of the MCP server in the same commit.
- The MCP server only reads. It starts no program that a repository names and follows no link out of its root.
