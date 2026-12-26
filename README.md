![JUtils, fast file tools for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JUtils/main/docs/images/jutils.jpg)

**The file commands you already know, rebuilt in Rust for speed on macOS.** Same input, same output, checked byte for byte.

Biggest measured lead over each competitor: **131× macOS · 9.80× GNU · 3.61× uutils · 2.46× fd · 1.46× ripgrep**

The 131× is a real job: [21 numbered lines from a 32 MiB log](bench/utility-results.json#L44) take **8 ms** instead of **1.1 seconds**, because JUtils numbers only the lines you ask for.

## How it compares

Median milliseconds including startup. Ratios show competitor time divided by JUtils time. Below 1× the competitor won. A dash means no comparison.

| Task | JUtils | macOS | GNU | uutils | ripgrep | fd |
|---|---:|---:|---:|---:|---:|---:|
| [Number 21 lines](bench/utility-results.json#L44) | **8.32** | 1,089.22 · 131× | 81.52 · 9.80× | — | — | — |
| [Sort 262,144 paths, keep unique](bench/utility-results.json#L88) | **6.38** | 45.13 · 7.08× | 20.39 · 3.20× | 23.04 · 3.61× | — | — |
| [Extract 21 lines without numbers](bench/utility-results.json#L58) | **8.43** | 55.11 · 6.54× | 55.30 · 6.56× | — | — | — |
| [List Rust files in sorted order](bench/utility-results.json#L104) | **7.48** | 10.91 · 1.46× | — | — | 10.92 · 1.46× | 18.41 · 2.46× |
| [Count lines containing “fail”](bench/utility-results.json#L72) | 10.00 | 35.98 · 3.60× | 9.46 · tie | — | 10.10 · tie | — |
| [Read the first line](bench/utility-results.json#L120) | 4.77 | **3.62** · 0.76× | 4.26 · 0.89× | 9.26 · 1.94× | — | — |

[Apple M3 Ultra · macOS 27.0.1 · JUtils af6c3cd · Coreutils 9.13 · grep 3.12 · sed 4.10 · uutils 0.13.0 · ripgrep 15.2.0 · fd 10.5.2](bench/utility-results.json)

[31 randomized rounds](bench/utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](bench/README.md).

## Why it’s fast

- `pipe` can select a range before formatting it, avoiding a pipe full of discarded lines.
- `batch` runs independent reads in one process.
- Literal searches scan for bytes without compiling a regular expression.

## Install

Install rustup and the Xcode Command Line Tools first.

```sh
git clone https://github.com/JudeMurphy/JUtils.git
cd JUtils
cargo install --locked --path .
```

Print a numbered excerpt from this checkout.

```sh
LC_ALL=C jutils pipe cat -n src/main.rs :: sed -n 40,60p
```

## For AI agents

Agents read files all day, and JUtils does many reads in one process. [Seven file reads across 30 parallel jobs](docs/benchmarks.md) ran at **19.86×** the throughput of separate macOS tools (earlier test on an M4 MacBook Air).

Use the [JUtils skill](.agents/skills/jutils/SKILL.md) in Codex or Claude Code. The [read-only MCP server](docs/worker.md#codex-and-claude-code) groups file reads with `jutils_read` and traces symbols with `jutils_understand`. Run it only in approved projects.

## Limits

- [macOS and GNU head won the first-line test](bench/utility-results.json#L120). GNU grep had the [lowest median count time](bench/utility-results.json#L72), with no consistent winner.
- Unsupported forms may call the system utility. A batch refuses unsupported stages.
- Exact replacement is a standalone write. [Read the file safety limits](docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.

[Command guide](docs/guide.md) · [Agent workflows](docs/agent-commands.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verification)
