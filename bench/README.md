# Reproduce the JUtils comparison

The [summary](utility-results.json) gives the input commands, machine, executable hashes, output sizes, output hashes and wall medians. The [raw observations](utility-rounds.csv) give the randomized order, wall time and total child CPU time in microseconds. Both are from the same run.

## Run

Use a clean directory for results. The script writes `utility-results.json` and `utility-rounds.csv` there. It creates temporary fixtures and never reads a project as input.

1. Use macOS with Python 3, Xcode Command Line Tools and a release build of JUtils at `~/.local/bin/jutils`. The recorded build was `af6c3cd`.
2. Put GNU `gcat`, `ghead`, `gsort`, `ggrep`, `gsed`, uutils `uu-head`, `uu-sort`, ripgrep `rg` and `fd` on PATH. The [version list](utility-results.json#L8) identifies the tested builds. The Homebrew bottles were unpacked privately for this run.
3. From the JUtils checkout, run the following. Set `--revision` to the build you actually used.

```sh
script="$PWD/bench/compare_utilities.py"
work=$(mktemp -d) && cd "$work" && python3 -I "$script" --revision af6c3cd
```

## What was timed

[The runner](compare_utilities.py) generates a 32 MiB ASCII log with one matching line per 1,024 records. Each line is 64 bytes including LF. Both excerpts select lines 480,001 through 480,021. The numbered comparison runs the stated `cat -n | sed -n` pipelines. It does not cover other ways of selecting a range. Each process launch and all pipe transfers count toward elapsed time. No command shell is timed. All processes use the same minimal environment, with `LC_ALL=C` set on the JUtils invocation only. The other tools have no locale variables.

The path test sorts 256 cycles of 1,024 distinct names. The discovery test creates 4,096 files in 32 directories. All scanners include hidden files and skip no paths based on ignore rules. The same macOS sort runs after each scanner, including JUtils. Both fd and ripgrep use their default worker counts. Globs in the JSON are literal arguments, passed without shell expansion.

For each task, the runner warms every executable and input once. It then shuffles competitors within each of 31 rounds using seed 42. It checks every exit status, rejects any stderr and compares all output bytes against the expected fixture, including warmups. Timing stops before comparison. The runner records a result only after a successful check.

Divide the competing median by the JUtils median before rounding. As a conservative reporting convention, call a tie if the medians differ by less than 5% of JUtils time or the lower median won fewer than 22 of 31 rounds. The rule describes this sample. GNU grep had the lowest median on the count, but JUtils won 19 paired rounds. The ripgrep count median was within 5%.

The [older M4 report](../docs/benchmarks.md) has its own inputs and generator. Its throughput ratios are separate from these elapsed times.
