# Reproduce the JUtils comparison

The [summary](utility-results.json) gives the input commands, machine, executable hashes, output sizes, output hashes and wall medians. The [raw observations](utility-rounds.csv) give the randomized order, wall time and total child CPU time in microseconds. Both are from the same run.

## Run

Use a clean directory for results. The script writes `utility-results.json` and `utility-rounds.csv` there. It creates temporary fixtures and never reads a project as input.

1. Use macOS with Python 3, Xcode Command Line Tools and Rust. This run compared release build 6be7855 with the release build at 39e4b9c. The machine was busy with other work, `load_average` in the summary gives the values at the start of the run (1 minute: 162). An earlier run of build 56ad315 is not included. There `search-many` came first in the folder search, ahead of ripgrep, so the two are close.
2. Put GNU `gcat`, `ghead`, `gsort`, `ggrep`, `gsed`, `gwc`, `gfind`, uutils `uu-head`, `uu-tail`, `uu-nl`, `uu-sort`, `uu-wc`, ripgrep `rg` and `fd` on PATH. The [version list](utility-results.json#L13) identifies the tested builds. The Homebrew bottles were unpacked privately for this run.
3. From the JUtils checkout, run the following. Set `--revision` to the build you actually used.

```sh
baseline=/absolute/path/to/39e4b9c/jutils
MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked --bin jutils
script="$PWD/bench/compare_utilities.py"
candidate="$PWD/target/release/jutils"
work=$(mktemp -d) && cd "$work" && python3 -I "$script" \
  --revision 6be7855 --jutils "$candidate" --before "$baseline"
```

The Before column uses the same commands with only the JUtils executable changed. Both versions participate in every randomized round. Omit `--before` to run without a baseline.

## What was timed

[The runner](compare_utilities.py) generates a 32 MiB ASCII log with one matching line per 1,024 records. Each line is 64 bytes including LF. Both excerpts select lines 480,001 through 480,021. JUtils, macOS and GNU use the listed `cat -n` and `sed -n` commands for the numbered range. uutils uses `head` and `tail` to take the slice, then `nl` to restore the original line numbers. The ratios apply to those commands. All four line counts include macOS `awk` to remove padding and filenames.

The sort input repeats 1,024 distinct paths 256 times. The tree has 32 directories of 128 files, including 1,024 Rust files and 32 named `main.rs`. Each file has 16 lines and every sixteenth file has a match on line 17. That gives 256 matching lines. There are no hidden files, ignore rules or symlinks. The folder search and Rust listing include macOS `sort` for every tool. Counts by name include macOS `wc`. Both fd and ripgrep use their default worker counts.

Each process launch and all pipe transfers count toward elapsed time. The runner starts the commands directly without timing a shell. Only the JUtils stage gets `LC_ALL=C`. The other processes have no locale variables.

For each task, the runner warms every executable and input once. It then shuffles competitors within each of 31 rounds using seed 42. It checks every exit status, rejects any stderr and compares all output bytes against the expected fixture, including warmups. Timing stops before comparison. The runner records a result only after a successful check.

Divide the competing median by the JUtils median before rounding. As a conservative reporting convention, call a tie if the medians differ by less than 5% of JUtils time or the lower median won fewer than 22 of 31 rounds. The rule describes this sample.

## Commands by task

The names below match the [raw observations](utility-rounds.csv). Unprefixed system tools use the macOS paths in the runner. The examples assume the generated inputs in the current directory.

### Read and sort

```sh
# number
LC_ALL=C ~/.local/bin/jutils pipe cat -n log :: sed -n 480001,480021p
cat -n log | sed -n 480001,480021p
gcat -n log | gsed -n 480001,480021p
uu-head -n 480021 log | uu-tail -n 21 | uu-nl -b a -v 480001

# excerpt
LC_ALL=C ~/.local/bin/jutils sed -n 480001,480021p log
sed -n 480001,480021p log
gsed -n 480001,480021p log
uu-head -n 480021 log | uu-tail -n 21

# unique
LC_ALL=C ~/.local/bin/jutils sort -u paths
sort -u paths
gsort -u paths
uu-sort -u paths

# lines
LC_ALL=C ~/.local/bin/jutils wc -l log | awk '{print $1}'
wc -l log | awk '{print $1}'
gwc -l log | awk '{print $1}'
uu-wc -l log | awk '{print $1}'

# first
LC_ALL=C ~/.local/bin/jutils head -n 1 log
head -n 1 log
ghead -n 1 log
uu-head -n 1 log
```

### Search text

```sh
# count
LC_ALL=C ~/.local/bin/jutils grep -cF fail log
grep -cF fail log
ggrep -cF fail log
rg -cF fail log

# numbered-hits
LC_ALL=C ~/.local/bin/jutils grep -nF fail log
grep -nF fail log
ggrep -nF fail log
rg -nF fail log

# folder
LC_ALL=C ~/.local/bin/jutils search-many --root tree fail | sort
LC_ALL=C ~/.local/bin/jutils grep -rnF fail tree | sort   # "JUtils grep", without ignore rules
grep -rnF fail tree | sort
ggrep -rnF fail tree | sort
rg --hidden --no-ignore -nF fail tree | sort
```

### Find files

```sh
# discover
LC_ALL=C ~/.local/bin/jutils find tree -name '*.rs' -type f | sort
find tree -name '*.rs' -type f | sort
gfind tree -name '*.rs' -type f | sort
fd --hidden --no-ignore -t f -e rs . tree | sort
rg --files --hidden --no-ignore -g '*.rs' tree | sort

# by-name
LC_ALL=C ~/.local/bin/jutils find tree -name main.rs -type f | wc -l
find tree -name main.rs -type f | wc -l
gfind tree -name main.rs -type f | wc -l
fd --hidden --no-ignore -t f -g main.rs tree | wc -l
rg --files --hidden --no-ignore -g main.rs tree | wc -l
```

The [older M4 report](../docs/benchmarks.md) has its own inputs and generator. Its throughput ratios are separate from these elapsed times.
