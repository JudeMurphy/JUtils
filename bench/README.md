# Reproduce the JUtils comparison

The [summary](utility-results.json) gives the input commands, machine, executable hashes, output sizes, output hashes and wall medians. The [raw observations](utility-rounds.csv) give the randomized order, wall time and total child CPU time in microseconds. Both are from the same run.

## Run

Use a clean directory for results. The script writes `utility-results.json` and `utility-rounds.csv` there. It creates temporary fixtures and never reads a project as input.

1. Use macOS with Python 3, Xcode Command Line Tools and Rust. This run compared release build 2156e8d with the release build at 2cc38da. The machine was busy with other work, `load_average` in the summary gives the values at the start of the run (1 minute: 51). In earlier runs the order of `search-many` and ripgrep in the folder search changed, so the two are close.
2. Put GNU `gcat`, `ghead`, `gsort`, `ggrep`, `gsed`, `gwc`, `gfind`, uutils `uu-head`, `uu-tail`, `uu-nl`, `uu-sort`, `uu-wc`, ripgrep `rg` and `fd` on PATH. The [version list](utility-results.json#L13) identifies the tested builds. The Homebrew bottles were unpacked privately for this run.
3. From the JUtils checkout, run the following. Set `--revision` to the build you actually used.

```sh
baseline=/absolute/path/to/2cc38da/jutils
MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked --bin jutils
script="$PWD/bench/compare_utilities.py"
candidate="$PWD/target/release/jutils"
work=$(mktemp -d) && cd "$work" && python3 -I "$script" \
  --revision 2156e8d --jutils "$candidate" --before "$baseline"
```

The Before column uses the same commands with only the JUtils executable changed. Both versions participate in every randomized round. Omit `--before` to run without a baseline.

## Byte previews of long lines

Use `d8d9c93` as the baseline. Set `OLD` to the directory containing its signed `jutils` and `jutils-agent`. Build this revision with `cargo build --release --locked`. Run each comparison on the same Mac.

```sh
python3 -I bench/columns.py "$OLD/jutils" target/release/jutils --jutils --rounds 31 --seed 293084
python3 bench/columns.py "$OLD/jutils" target/release/jutils --jutils --cold --rounds 31 --seed 293085
python3 -I bench/mcp_preview.py "$OLD/jutils-agent" target/release/jutils-agent --columns --rounds 51 --seed 293086
```

The CLI test shuffles both releases in each round. Every fresh process reads the same file once or four times in a single batch and returns exactly four 200-byte prefixes with line endings per read. The cold test invalidates only the disposable file and checks that no mapped pages remain resident before each group. The harness checks stdout, stderr and exit status for every run. In a group with four reads the file can warm up after the first. Wall times include startup through the last exit.

Median milliseconds on an Apple M3 Ultra running macOS 27.0.1 with other work on the machine. Each 4 MiB file contains four equal lines. CPU is the median group total divided by the number of clients. The two releases return identical output.

| Cache | Clients | Reads each | Previous | New | CPU per client, previous → new | Wins of 31 |
|---|---:|---:|---:|---:|---:|---:|
| Warm | 1 | 1 | 2.974 | 2.835 | 2.344 → 2.209 | 24 |
| Warm | 1 | 4 | 4.777 | 3.993 | 4.065 → 3.168 | 27 |
| Warm | 10 | 1 | 6.259 | 5.432 | 3.266 → 2.575 | 26 |
| Warm | 10 | 4 | 10.498 | 7.177 | 6.601 → 4.146 | 29 |
| Warm | 30 | 1 | 18.404 | 16.819 | 3.343 → 2.775 | 17 |
| Warm | 30 | 4 | 29.644 | 20.691 | 10.501 → 5.702 | 30 |
| Cold | 1 | 1 | 9.971 | 4.969 | 4.161 → 3.215 | 31 |
| Cold | 1 | 4 | 10.943 | 5.585 | 5.393 → 3.900 | 31 |
| Cold | 10 | 1 | 12.352 | 6.073 | 4.394 → 2.848 | 30 |
| Cold | 10 | 4 | 16.445 | 7.830 | 8.287 → 4.566 | 31 |
| Cold | 30 | 1 | 25.879 | 13.893 | 9.706 → 2.919 | 31 |
| Cold | 30 | 4 | 54.966 | 15.897 | 26.497 → 4.359 | 31 |

JUtils takes the requested bytes during the reverse scan. After two full 128 KiB blocks without a line break, it can ask macOS to read earlier pages if the scan caused disk I/O. A hint covers at most 1 MiB and can fetch unneeded data if the scan ends early. Ordinary `tail` keeps its original read sizes.

The new build finished first in 185 of 186 cold pairs and 153 of 186 warm pairs for 4 MiB. The 4 KiB control showed no consistent gain, with 87 wins in 186 pairs. With one client and one read, its median moved from 2.076 to 2.114 ms.

### MCP response time and size

MCP uses one persistent connection per client and release. Each group sends one request per connection. Timing ends when all replies arrive. The harness checks every request ID, status and byte after timing. The full request asks for the last five lines. The preview asks for the first 200 bytes of each of those lines. Reply size is the median byte count for the first client, including JSON-RPC framing and a request ID whose length varies.

Group medians in milliseconds on an Apple M3 Ultra running macOS 27.0.1. Input records were 256 bytes, 8 KiB and 32 KiB respectively. A win compares the preview against the previous full request, which returns more text.

| File | Clients | Previous full | New full | Preview | Reply bytes, full → preview | Wins of 51 |
|---|---:|---:|---:|---:|---:|---:|
| 4 KiB | 1 | 0.1631 | 0.1610 | 0.1640 | 1410 → 1135 | 28 |
| 128 KiB | 1 | 0.1857 | 0.1782 | 0.1383 | 41091 → 1136 | 46 |
| 4 MiB | 1 | 0.3755 | 0.3735 | 0.1758 | 163971 → 1136 | 51 |
| 4 KiB | 10 | 0.3147 | 0.3096 | 0.3089 | 1410 → 1135 | 28 |
| 128 KiB | 10 | 0.5191 | 0.5065 | 0.3683 | 41091 → 1136 | 51 |
| 4 MiB | 10 | 0.9420 | 0.9135 | 0.4530 | 163971 → 1136 | 51 |
| 4 KiB | 30 | 0.8430 | 0.8185 | 0.8454 | 1410 → 1135 | 24 |
| 128 KiB | 30 | 1.9568 | 1.9258 | 1.0073 | 41091 → 1136 | 48 |
| 4 MiB | 30 | 2.8553 | 2.7698 | 1.3505 | 163971 → 1136 | 49 |

Full replies stayed byte-identical. The smaller reply won 151 of 153 pairs on the 4 MiB log and 80 of 153 on the 4 KiB log. Use the preview when the first few columns answer the question. The same byte limit can split a UTF-8 character, in which case the response uses `out_hex`.

### CLI comparisons with other programs

Put `gtail`, `gcut`, `uu-tail`, `uu-cut` and `mawk` on PATH to include the extra competitors. These runs included GNU coreutils 9.13, uutils 0.13.0 and mawk 1.3.4-20261228. Dash launches the additional pairs of utilities. The direct mawk command stores five prefixes in a ring and reopens the input for each read in the same process. Each row gives the median group time in milliseconds over nine shuffled rounds for the 4 MiB input. The fastest rival can vary by row.

```sh
python3 bench/columns.py "$OLD/jutils" target/release/jutils --jutils --cold --native --rounds 9 --seed 293087
python3 -I bench/columns.py "$OLD/jutils" target/release/jutils --jutils --native --rounds 9 --seed 293088
```

| Cache | Clients | Reads each | JUtils | Fastest rival | Rival time | macOS Bash | macOS Dash |
|---|---:|---:|---:|---|---:|---:|---:|
| Warm | 1 | 1 | 3.248 | mawk | 3.657 | 76.92 | 70.16 |
| Warm | 1 | 4 | 4.072 | mawk | 4.636 | 282.11 | 281.54 |
| Warm | 10 | 1 | 9.733 | mawk | 8.580 | 117.73 | 121.41 |
| Warm | 10 | 4 | 9.542 | mawk | 9.743 | 391.31 | 369.05 |
| Warm | 30 | 1 | 28.627 | mawk | 23.960 | 268.99 | 246.85 |
| Warm | 30 | 4 | 24.438 | mawk | 30.731 | 866.26 | 873.28 |
| Cold | 1 | 1 | 3.942 | mawk | 3.354 | 78.46 | 76.98 |
| Cold | 1 | 4 | 5.011 | mawk | 4.775 | 282.13 | 278.96 |
| Cold | 10 | 1 | 5.816 | mawk | 5.404 | 102.37 | 98.32 |
| Cold | 10 | 4 | 9.079 | mawk | 10.955 | 369.75 | 362.13 |
| Cold | 30 | 1 | 22.742 | mawk | 22.254 | 234.08 | 232.91 |
| Cold | 30 | 4 | 26.762 | mawk | 30.936 | 949.86 | 860.58 |

JUtils led six of twelve 4 MiB rows by median. Direct mawk led the other six, including all three single cold reads. The 10- and 30-client single warm reads were also slower than the prior version in this nine-round run. The paired run above had 26 and 17 wins out of 31 for those two cases. Both runs shared the Mac with other work, so compare programs within a run.

To check load sensitivity, we repeated only the two JUtils builds and direct mawk, with the same commands and fixtures. For this comparison keep `before`, `after` and `mawk` in `binaries` after the native programs are added. Use 41 rounds and seeds 293092 (cold) and 293093 (warm). On 4 MiB, JUtils led by median in all six warm cases and four cold cases. With one cold read, mawk led at one client (4.87 vs 4.95 ms) and ten clients (7.71 vs 7.86 ms). JUtils won 19 and 23 of those 41 pairs respectively. Those margins were small.

## Several sections of a log

Build the current release and keep the previous binary (a4910f7). For the optional comparisons put GNU sed as `gsed` and mawk on PATH. Run on macOS with Python 3.10 or later.

```sh
python3 -I bench/columns.py /absolute/previous/jutils target/release/jutils --sed-ranges --native --locale en_US.UTF-8 --rounds 11 --seed 291736
```

Each client starts a fresh process and reads one cached file of numbered 64-byte rows. One `sed -n` script prints the first three lines, three starting halfway through and the last three. The equivalent mawk command uses NR. Every process must return the expected 576 bytes, no stderr and status 0. The timer covers process launch through exit. Compare within rows. Each cell is the median elapsed time in milliseconds for the whole group across 11 shuffled rounds on a shared Apple M3 Ultra running macOS 27.0.1.

| File | Clients | Previous | JUtils | macOS sed | GNU sed 4.10 | mawk 1.3.4 20261228 |
|---|---:|---:|---:|---:|---:|---:|
| 4 KiB | 1 | 3.159 | 3.098 | 2.697 | 3.747 | 3.566 |
| 4 KiB | 10 | 6.679 | 6.960 | 5.768 | 9.931 | 9.833 |
| 4 KiB | 30 | 14.250 | 13.793 | 15.240 | 19.362 | 22.404 |
| 16 MiB | 1 | 7.928 | 5.257 | 28.088 | 28.361 | 22.345 |
| 16 MiB | 10 | 15.835 | 10.092 | 53.023 | 57.612 | 29.334 |
| 16 MiB | 30 | 28.668 | 22.651 | 176.769 | 176.380 | 48.922 |
| 48 MiB | 1 | 80.664 | 8.234 | 76.616 | 75.829 | 58.942 |
| 48 MiB | 10 | 154.041 | 14.887 | 150.979 | 155.587 | 66.759 |
| 48 MiB | 30 | 507.808 | 28.524 | 502.433 | 511.227 | 95.341 |

JUtils beat the previous build in all 66 pairs on the two larger files. At 16 MiB median peak RSS per process fell from 19.047 to 2.953 MiB. At 48 MiB the previous binary delegated to macOS sed and used 1.781 MiB. The new reader used 2.953 MiB. For 30 clients at 48 MiB, median group mean CPU per child fell from 359.255 to 7.184 ms. On 4 KiB files the old and new timings were close. macOS sed won at 1 and 10 clients. Memory grows with the selected input. These numbers cover small selections.

## First and last matches

Use the native CLI and agent from `84981a3` as `BEFORE` and `OLD_AGENT`. Run from the JUtils checkout with the release binaries in `target/release` and ripgrep on PATH.

```sh
python3 bench/columns.py "$BEFORE" target/release/jutils --rg-head --alternatives --native --locale en_US.UTF-8 --rounds 21 --seed 291954 --cold --late
python3 -I bench/mcp_preview.py "$OLD_AGENT" target/release/jutils-agent --bounded --rounds 51 --seed 291955
```

The CLI test checks the first five numbered hits of `needle|other` against the expected bytes, status and empty stderr. Each group starts 1, 10 or 30 fresh processes in random tool order. Both JUtils builds use `batch rg -n … :: head -5`. Ripgrep uses `-n -m 5`, and macOS grep uses `-En -m 5`. Each 64-byte line is either a hit or a miss. Remove `--late` to match every line. Remove `--cold` to use cached 4 KiB and 4 MiB inputs. The cold run evicts only the 4 MiB temporary file and checks that it has zero resident pages before each group.

On an Apple M3 Ultra with macOS 27.0.1 and ripgrep 16, 30 clients took a median 12.190 → 10.651 ms for cold late hits and 10.404 → 8.988 ms for cold early hits. Median peak RSS per client fell from 7.98 to 3.47 MiB in both cases. With cached late hits, JUtils took 11.136 ms and ripgrep took 11.527 ms. With one cold reader and early hits, macOS grep won at 1.904 ms versus 2.669 ms for ripgrep and 3.093 ms for JUtils. JUtils validates the file through EOF even for an early hit.

For MCP, the benchmark checks fixed-string requests with the same five-hit limit on both builds. The additional `alternatives` row uses the new `-n` pattern form on the same input. One warm connection on 4 MiB took 347 → 268 µs for the literal and 277 µs for the pattern. At 30 clients, the literal took 3.33 → 3.23 ms and the pattern took 3.17 ms. The new literal request won only 25 of 51 pairs at 30 clients. Smaller inputs also had mixed results.

## Five matches over MCP

Use two release builds of `jutils-agent` and Python 3.10 or later. The baseline here is 28f3948. The task is to return the first five numbered lines containing a fixed string. The previous worker had to return every match to the caller for selection. The new worker can accept `["rg","-nF","-m","5","needle","log"]`. Both still validate the file through EOF.

```sh
python3 -I bench/mcp_preview.py /absolute/previous/jutils-agent target/release/jutils-agent --rounds 101 --seed 291723
python3 -I bench/columns.py /absolute/previous/jutils target/release/jutils --rg-head --native --locale en_US.UTF-8 --seed 291724 --rounds 15
```

Median milliseconds for the group on a shared Apple M3 Ultra running macOS 27.0.1 with cached files. Each 64-byte line contains one hit. Each client has a private pipe. Timers cover sending requests through receiving all replies, excluding startup, JSON decoding by the client and any local slicing. The driver checks every full response, warms each method once and shuffles order each round. The child environment uses en_US.UTF-8 and the worker uses byte semantics.

| Input and request | 1 client | 10 clients | 30 clients |
|---|---:|---:|---:|
| 4 KiB, previous full result | 0.124 | 0.276 | 0.838 |
| 4 KiB, five lines | 0.116 | 0.259 | 0.816 |
| 128 KiB, previous full result | 0.349 | 0.891 | 2.169 |
| 128 KiB, current full result | 0.336 | 0.867 | 2.170 |
| 128 KiB, five lines | 0.151 | 0.417 | 1.184 |
| 4 MiB, five lines | 0.425 | 0.868 | 4.169 |

At 128 KiB the preview beat the previous full request in 302 of 303 pairs. Median JSON reply size per client was 461 bytes versus 144,422, including framing. At 4 KiB the time difference was small. At 4 MiB a full reply exceeds the 256 KiB output limit, so there is no full-result timing.

The second command measures fresh processes separately. For the same five lines from 4 MiB, macOS grep took 2.932 / 5.646 / 12.391 ms at 1 / 10 / 30 clients, ripgrep took 3.977 / 8.078 / 14.922 ms and JUtils batch took 4.358 / 11.299 / 18.721 ms. The native commands use `-m 5` and can stop reading early. JUtils batch checks the whole file. Startup and output handling differ from the open MCP connections above.

## Large log counts

Use native release builds from eabe87d and the revision under test. Set `BEFORE` and `AFTER` as below. Use ripgrep 16 and GNU grep 3.12 (`ggrep`) on PATH.

```sh
python3 -I bench/columns.py "$BEFORE" "$AFTER" --rg-count log --native --rounds 15 --clients 1 10 30 --seed 291705 --locale en_US.UTF-8
python3 -I bench/columns.py "$BEFORE" "$AFTER" --rg-count sparse --native --rounds 15 --clients 1 10 30 --seed 291706 --locale en_US.UTF-8
```

Every row is 64 bytes ending in LF. In `log` all rows begin with `needle`. In `sparse` only the first of every 64 does. Each program receives `-cF needle FILE`. Each process must exit 0, write no errors and report 786,432 or 12,288 matching lines for 48 MiB, 64 or 1 for 4 KiB. Timing and validation use the same runner described below.

Median milliseconds for the 48 MiB group on a shared Apple M3 Ultra with macOS 27.0.1 and warm files. Compare entries within a row.

| Mode | Clients | eabe87d rg | Block reader | JUtils grep | GNU grep | ripgrep | macOS grep |
|---|---:|---:|---:|---:|---:|---:|---:|
| Log | 1 | 17.72 | 16.37 | 5.91 | 22.50 | 22.50 | 94.58 |
| Log | 10 | 34.40 | 22.34 | 13.99 | 28.21 | 31.10 | 102.11 |
| Log | 30 | 54.65 | 38.16 | 33.57 | 44.21 | 51.67 | 146.97 |
| Sparse | 1 | 10.61 | 8.64 | 5.10 | 9.53 | 9.51 | 329.25 |
| Sparse | 10 | 23.42 | 14.31 | 12.05 | 15.08 | 17.40 | 332.14 |
| Sparse | 30 | 46.45 | 25.02 | 28.81 | 28.77 | 38.73 | 476.14 |

Median peak resident MiB per process at 30 clients on the sparse file was 51.34 before, 3.25 after, 10.44 for JUtils grep, 2.73 for GNU grep, 4.39 for ripgrep and 1.84 for macOS grep. Mean CPU per child fell from a median 17.84 ms to 8.19 ms. The parallel JUtils grep often wins on wall time when cores are free.

## Count matching lines

Median milliseconds for the group, 21 shuffled rounds on warm 4 MiB files. The two modes ran separately on a shared Apple M3 Ultra, macOS 27.0.1, `en_US.UTF-8`. Compare entries within each row. Load changed during the run.

| Mode | Clients | 43f3e69 rg | eabe87d rg | JUtils grep | GNU grep | ripgrep | macOS grep |
|---|---:|---:|---:|---:|---:|---:|---:|
| Hits | 1 | 16.99 | 3.17 | 4.46 | 22.62 | 34.02 | 93.53 |
| Hits | 10 | 28.16 | 7.89 | 10.21 | 30.64 | 48.10 | 110.56 |
| Hits | 30 | 59.12 | 25.05 | 47.66 | 57.02 | 80.77 | 163.54 |
| Inverse | 1 | 9.54 | 3.01 | 65.24 | 7.82 | 12.30 | 63.12 |
| Inverse | 10 | 12.06 | 5.12 | 67.88 | 9.69 | 14.46 | 65.43 |
| Inverse | 30 | 21.34 | 10.73 | 107.87 | 16.55 | 22.81 | 92.29 |

For one client counting hits, median peak resident memory in MiB was 41.30 before, 7.30 after, 5.19 for JUtils grep, 2.73 for GNU grep, 4.39 for ripgrep and 1.86 for macOS grep. For the 4 KiB control, one client took 1.99 ms before and 1.88 ms after, compared with 1.83 ms for JUtils grep and 1.85 ms for macOS grep.

Use native macOS release builds (`cargo build --release --locked --offline`) from 43f3e69 and eabe87d. Set `BEFORE` and `AFTER` to the two JUtils paths. Put ripgrep 16 and GNU grep 3.12 (`ggrep`) on PATH to match the published comparisons. If `ggrep` is missing the runner omits the `gnu` entry.

```sh
python3 -I bench/columns.py "$BEFORE" "$AFTER" --rg-count hits --native --rounds 21 --clients 1 10 30 --seed 291595 --locale en_US.UTF-8
python3 -I bench/columns.py "$BEFORE" "$AFTER" --rg-count inverse --native --rounds 21 --clients 1 10 30 --seed 291596 --locale en_US.UTF-8
```

For `hits` each row is `x` followed by LF and each program receives `-cF x FILE`. For `inverse` the row is `y` followed by LF and the flags are `-vcF`. All programs must print 2,048 for the 4 KiB file and 2,097,152 for the 4 MiB file, each followed by one LF, with empty stderr and status 0. The `before` and `after` entries use JUtils rg, `jgrep` uses the second build's grep command and `rg` and `grep` run ripgrep and macOS grep directly. These are dense stress tests. Ordinary files often have longer lines and fewer hits.

The runner uses the same shuffling method, client barrier and units as the preview benchmark below. With `--rg-count --native`, both builds have the same ripgrep on PATH. This includes the cost of an occasional fallback by the old build when concurrent macOS lookups of `/dev/fd/1` fail. Omit `--native` to test with only `/usr/bin:/bin` on PATH. A missing fallback program or any wrong answer fails the run.

## First five matches

Median milliseconds to finish each group on the 4 MiB fixture, 31 rounds in `en_US.UTF-8`. The optimized preview first shipped in 43f3e69.

| Clients | JUtils 21c069a | JUtils 43f3e69 | ripgrep -m 5 | macOS grep -m 5 |
|---:|---:|---:|---:|---:|
| 1 | 5.10 | 2.51 | 2.62 | **1.69** |
| 10 | 7.40 | 4.61 | 4.24 | **3.69** |
| 30 | 13.31 | 10.17 | 8.90 | **8.88** |

Use native release binaries built with `cargo build --release --locked --offline` at 21c069a and at the revision under test. Set `BEFORE` and `AFTER` to their paths. Put ripgrep on PATH.

```sh
python3 -I bench/columns.py "$BEFORE" "$AFTER" --rg-head --native --rounds 31 --clients 1 10 30 --seed 291580 --locale en_US.UTF-8
python3 -I bench/columns.py "$BEFORE" "$AFTER" --rg-head --native --rounds 21 --clients 1 10 30 --seed 291584 --locale C
```

Every 64-byte row in both cached fixtures (4 KiB and 4 MiB) starts with `needle `. Each round shuffles the two JUtils binaries, macOS grep and ripgrep. The direct commands use `-nF -m 5 needle FILE`. The equivalent JUtils batch uses `rg -nF needle FILE :: head -5`. The runner checks all five numbered lines, empty stderr and success for each process. Maximum match counts and line previews can differ on other inputs, including context searches.

For each size, client count and executable, take the median across rounds. Each JSON line gives wall time in milliseconds from the first spawn to the last wait, mean CPU milliseconds per child, median peak resident MiB per child, mean minor faults and total block operations. Clients start from a barrier and use separate temporary output files. This measures fresh CLI processes with warm input data.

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
