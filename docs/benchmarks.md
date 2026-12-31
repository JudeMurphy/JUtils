> Archived measurements and build notes. See the [latest comparison](../README.md) for current results.

<h1 align="center">
  <img src="images/jutils.webp" width="100%" alt="JUtils — 26 CLI tools for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="guide.md#build-and-use">Install</a> ·
  <a href="guide.md#mcp-for-codex-and-claude-code">MCP</a> ·
  <a href="guide.md#git-and-agents">Agent skill</a> ·
  <a href="#measurements">Benchmarks</a>
</p>

**26 command-line tools in Rust for Intel and Apple Silicon Macs.** Extract a log excerpt, search hundreds of terms in one pass or trace a call chain from Codex or Claude Code.

![331.33× vs macOS cat + sed. 21 numbered lines from 112 MiB  ·  1 job. JUtils led in 70 of 90 vs macOS tools (median 16.85×), 63 of 81 vs GNU tools (median 3.40×), 28 of 28 vs uutils (median 2.53×), 11 of 11 vs ripgrep (median 1.59×), 5 of 5 vs fd with one thread (median 2.39×). Each bar shows the share of matched tests with higher JUtils throughput.](images/compare.svg)

At 30 concurrent jobs, [batching seven file operations](#agent-workflows) delivered **19.86×** the throughput of separate macOS tools. Adding Git status and diff brought the ratio to **3.63×**. The [macOS tools](#file-and-process-commands) won for individual `ps`, `mkdir`, `cp` and `rm` calls.

<details>
<summary><strong>Compare eight workloads and see how the chart was calculated</strong></summary>

| M4 MacBook Air | JUtils | Relative throughput |
| --- | ---: | --- |
| [Unified diff, one changed line](#file-and-process-commands) | **406.2 files/s** | 7.03× macOS diff · 2.16× GNU diff |
| [Number a 21-line excerpt in 112 MiB](#repository-traversal) | **87.8 files/s** | 331.33× macOS cat + sed · 18.54× GNU cat + sed |
| [Deduplicate 1.2M paths, cycling](#filtering-and-deduplication) | **212.5 files/s** | 57.69× macOS sort · 11.87× GNU sort |
| [Deduplicate 1.2M paths, shuffled](#filtering-and-deduplication) | **48.7 files/s** | 10.62× macOS sort · 3.30× GNU sort |
| [Six path checks, 30 jobs](#path-checks-in-one-process) | **4,020.9 runs/s** | 4.37× macOS utilities |
| [Review six reads, 30 jobs](#concurrent-file-and-process-commands) | **1,539.3 runs/s** | 18.99× macOS tools · 5.44× GNU diff, ripgrep and four macOS tools |
| [Seven file reads, 30 jobs](#agent-workflows) | **2,180.8 runs/s** | 19.86× macOS utilities |
| [Inspect files and Git, 30 jobs](#agent-workflows) | **249.4 runs/s** | 3.63× macOS tools and Apple Git |

The first four rows use one job. The rest show combined throughput at 30 jobs. Both `sort -u` cases use the same paths in different orders. The [six-read review](#file-and-process-commands) compares files, checks a process, previews both ends of a file, counts lines and searches for a symbol.

The **331.33×** result is specific to [numbering a short excerpt](../bench/m4-numbered.csv). JUtils completed 87.802 files/s, macOS `cat -n | sed -n` completed 0.265 and the GNU pipeline completed 4.736. All three read the full 112 MiB. The [traversal tests](#repository-traversal) use the same line range and verify output.

The chart covers every matching one-job case in the [report’s 14 throughput CSVs](../bench/report.rs). Pair the `JUtils` row with each listed competitor by case, divide the two `per_sec` values and take the median of the ratios. Count a lead when the rate is higher. Each case has equal weight. Small leads can reflect noise. The sets differ by competitor. The ripgrep tests cover 11 searches of explicit inputs. The five fd tests use one thread, with hidden files included and ignore rules off. [Git reads](#git-throughput) and [worker comparisons](#session-throughput) are separate.

The [CLI build](../bench/m4-SHA256SUMS) comes from [70553c6](https://github.com/JudeMurphy/JUtils/tree/70553c66e6840ee3e208ae05b28b3d1e607946c5). The [worker build](../bench/m4-core-SHA256SUMS) comes from [ff3fc48](https://github.com/JudeMurphy/JUtils/tree/ff3fc48e4d1b3e9595c3093e0112d531d065108a). [Reproduce the tests](#how-to-reproduce).

</details>

### What changed for a coding agent?

In [four live Codex tasks](tasks.md), both modes proposed the correct edit every time. Asking Codex to use context lookup took **47.038 s** total against **37.407 s** with shell reads, **25.7% longer**. The five-file fixture favored direct reads. One trial per task includes model and service latency. Use context when an unfamiliar code path would otherwise require following several references. A faster local read does not guarantee a faster agent turn.

### Session throughput

![JUtils reviews with 100 simultaneous workers compared with JUtils batch and macOS utilities. See the rates and ratios below.](../bench/sessions.svg)

Requests per second on the M4, including startup and shutdown. The last column compares total throughput with the indicated alternative at 100 sessions. Below 1× the alternative was faster.

<details>
<summary><strong>Compare all 11 workloads at 1, 8, 16, 30 and 100 sessions</strong></summary>

| Task | 1 | 8 | 16 | 30 | 100 | Ratio at 100 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| First three lines | 6,364.9 | 6,473.6 | 11,366.7 | 11,313.6 | 12,218.8 | 2.43× macOS head |
| Five file reads | 6,378.2 | 10,446.9 | 12,431.7 | 13,080.4 | 13,210.3 | 3.69× JUtils batch |
| List 128 paths | 6,587.0 | 10,161.5 | 11,389.5 | 12,500.0 | 12,669.0 | 4.22× ripgrep |
| One literal | 867.7 | 1,103.2 | 1,082.6 | 1,125.5 | 1,141.7 | 1.09× ripgrep |
| Eight literals | 814.9 | 1,101.8 | 1,101.3 | 1,117.6 | 1,137.8 | 1.11× ripgrep |
| 256 literals | 510.0 | 1,092.4 | 1,076.0 | 1,130.7 | 1,142.3 | 1.30× ripgrep |
| Code context | 418.6 | 764.4 | 847.2 | 892.9 | 941.3 | 2.06× fresh JUtils |
| Eight code lookups | 515.5 | 856.2 | 879.7 | 925.6 | 929.7 | 6.55× separate worker requests |
| Git impact | 83.0 | 293.5 | 315.1 | 320.9 | 315.3 | 1.39× fresh JUtils |
| Check eight objects | 208.8 | 869.8 | 945.9 | 945.4 | 930.9 | 0.94× Git batch |
| Five reads + status + diff | 144.9 | 324.9 | 320.9 | 318.0 | 325.2 | 1.24× macOS + Git |

</details>

A review runs `head`, `wc -l`, `grep -Fn`, `tail` and `sed` on one 4 KiB file. At **100 sessions** the worker delivered **12.00×** the throughput of the five macOS commands (1,100.7 reviews/s). Warm p95 was 6.37 ms for the worker, 50.58 ms for a JUtils batch and 152.63 ms for macOS.

With **one session**, median review latency was 1.52 ms on the worker’s first request and **23.12 µs** on repeat requests. The warm medians were 1.71 ms for JUtils batch and 5.10 ms for macOS. The **220.60×** warm latency ratio against macOS applies only to this repeated read set. Launching a new worker for every request loses the reuse benefit.

For **eight distinct symbols**, one grouped worker request delivered **6.55×** the throughput of eight sequential requests to the same worker at 100 sessions. Warm p95 for the complete set fell from 884.54 ms to 121.77 ms. The grouped request checks the files once, then runs all eight queries against the verified bytes.

For **code context**, warm p95 at 100 sessions was 90.96 ms versus 346.95 ms for a fresh CLI. Git’s own batch check had higher throughput for eight objects. For the checkout workflow, first-request p95 reached 965 ms versus 745 ms for macOS tools and Git. Check [worker timings](../bench/m4-sessions.csv), [search and context timings](../bench/m4-core.csv) and [how to reproduce them](#how-to-reproduce) before choosing a route.

## Measurements

**M4 MacBook Air** · 10 cores · 24 GiB · macOS 26.6.2 (25G83) · December 25, 2026

<!-- headline -->

On an M4 MacBook Air, JUtils ran **48.6 nine-command workflows per second** at one job and **249.4** at 30 jobs. Compared with macOS utilities and Apple Git, throughput was **3.68× at one job** and **3.63× at 30 jobs**. [See the workloads](#agent-workflows) or [compare traversal commands](#repository-traversal).

<!-- end headline -->

The [universal binary](../bench/m4-SHA256SUMS) ran natively on Apple Silicon. The bars measure `awk 'END {print NR}'` on 1.75 MiB of generated source. The panels compare numbered excerpts from 112 MiB of source. Each command selects lines 1,900,000 through 1,900,020 using `cat -n` or `nl -ba` followed by `sed -n`. Each multiplier divides JUtils throughput by the throughput of the named competitor at the same job count.

![JUtils record counts on 1.75 MiB of source compared with GNU awk and macOS awk. At 1 job, 3.58× GNU awk and 20.65× macOS awk. At 8 jobs, 3.52× GNU awk and 17.48× macOS awk. At 16 jobs, 3.31× GNU awk and 17.39× macOS awk. At 30 jobs, 3.53× GNU awk and 18.10× macOS awk. 21 numbered lines in 112 MiB at one job, 87.8 files per second, 18.54× GNU cat + sed and 331.33× macOS cat + sed. 21 numbered lines in 112 MiB at one job, 70.6 files per second, 25.96× GNU nl + sed and 23.76× macOS nl + sed.](../bench/counts.svg)

<!-- results -->

### File and process commands

Completed operations per second with one job. Each file contains 131,072 generated Rust declarations (7.375 MiB). The changed file differs by one byte on line 65,537. The unified diff uses the same two labels in every tool. **vs best** divides JUtils throughput by the highest measured competitor rate. A dash means no result.

<details>
<summary><strong>View single-job rates and the best measured competitor</strong></summary>

| Operation | JUtils | macOS | GNU | uutils | Mixed | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `diff -q` equal | 436.6 | 306.4 | 308.4 | — | — | 1.42× |
| `diff -q` changed | 573.4 | 508.6 | 466.5 | — | — | 1.13× |
| `diff -u` changed | 406.2 | 57.8 | 187.7 | — | — | 2.16× |
| `ps` one PID | 717.4 | 1,017.2 | — | — | — | 0.71× |
| `cp -c` | 671.0 | 933.5 | 679.3 | 259.2 | — | 0.72× |
| `mkdir` | 710.8 | 1,033.5 | 767.4 | 271.5 | — | 0.69× |
| `rm -f` | 718.4 | 1,008.7 | 791.9 | 282.0 | — | 0.71× |
| `mkdir` × 32 paths | 484.5 | 576.2 | 506.8 | 230.4 | — | 0.84× |
| `rm -f` × 32 paths | 474.9 | 439.5 | 503.3 | 228.4 | — | 0.94× |
| Stage and clean up | 95.7 | 114.9 | — | — | — | 0.83× |
| Review six reads | 298.8 | 13.3 | — | — | 57.1 | 5.23× |

</details>

**Review six reads** compares two equal files, checks the runner’s PID, reads the first and last five lines, counts lines and searches for one symbol. JUtils runs one batch. macOS launches six tools. Mixed uses GNU diff and ripgrep with macOS `ps`, `head`, `tail` and `wc`.

**Stage and clean up** creates a directory, requests a clone, compares the files, checks the PID and removes the copy. Both variants launch five commands. Cleanup removes the directory outside the timer. The copy tests request `cp -c` on macOS and `--reflink=always` from GNU and uutils. The runner verifies contents, without checking shared disk extents.

### Concurrent file and process commands

The first three columns show JUtils operations per second. The remaining columns describe **30 jobs**. CPU is mean user and system time across the children of one operation. Multiplying CPU seconds by throughput estimates busy cores. Peak memory is the largest RSS of one child.

<details>
<summary><strong>Compare file operations at each job count</strong></summary>

| Operation | 8 jobs | 16 jobs | 30 jobs | vs best | p95 ms | CPU ms | Cores | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `diff -q` equal | 2,003.7 | 2,326.2 | 2,360.8 | 3.78× | 18.07 | 3.19 | 7.53 | 1.77 |
| `diff -q` changed | 2,580.2 | 2,872.4 | 3,079.4 | 2.63× | 14.09 | 2.46 | 7.59 | 1.80 |
| `diff -u` changed | 1,798.1 | 2,190.5 | 2,213.9 | 2.38× | 17.82 | 3.50 | 7.75 | 2.19 |
| `ps` one PID | 3,386.1 | 3,744.6 | 4,087.5 | 0.76× | 9.38 | 1.71 | 6.99 | 1.81 |
| `cp -c` | 2,942.1 | 3,491.7 | 3,723.6 | 0.87× | 10.06 | 1.77 | 6.58 | 1.53 |
| `mkdir` | 2,993.3 | 3,580.5 | 3,944.5 | 0.73× | 9.80 | 1.73 | 6.81 | 1.52 |
| `rm -f` | 3,283.7 | 3,687.1 | 3,935.9 | 0.87× | 10.73 | 1.70 | 6.70 | 1.52 |
| `mkdir` × 32 paths | 1,257.1 | 1,547.8 | 971.0 | 1.10× | 49.94 | 8.37 | 8.12 | 1.53 |
| `rm -f` × 32 paths | 1,521.2 | 1,629.1 | 1,643.1 | 1.12× | 24.30 | 4.35 | 7.15 | 1.53 |
| Stage and clean up | 379.7 | 400.8 | 404.6 | 0.90× | 98.36 | 9.72 | 3.93 | 1.81 |
| Review six reads | 1,282.3 | 1,468.0 | 1,539.3 | 5.44× | 24.76 | 5.37 | 8.27 | 2.06 |

</details>

The [agent runner](../bench/agents.rs) checks output, diagnostics and exit status, including status 1 for a difference. Every write gets a private directory. Five shuffled batches collected 50, 80, 160 and 300 samples per variant at the four widths. Timing includes launches and draining stdout. The [CSV](../bench/m4-agents.csv) records one preliminary single-job timing per variant in `first_ms`, repeated at all widths. This probe uses normal OS caches.

### Agent workflows

![JUtils at 30 jobs. 3.63× vs BSD + Apple Git. JUtils batch + Git 249.4 per second, BSD + Xcode Git 82.0 per second, BSD + Apple Git 68.8 per second.](images/scale.svg)

The [workflow benchmark](../bench/m4-tools.csv) models an existing checkout with one tracked edit and three untracked files. The [fresh checkout control](../bench/m4-git-created.csv) keeps the original creation times so Git may need to check the contents of recently indexed files. At 30 jobs the fresh checkout reached **88.3 workflows/s** with batching and **52.1/s** with macOS tools and Apple Git (**1.69×**). The p95 time per workflow was 455 ms versus 863 ms.

Each file batch runs grep, head, sed, cut, tail, find and a cat/grep/wc pipeline. The first two rate columns cover these seven operations. The remaining rates include the two Git reads, which JUtils runs through `apple-git`. Rates are completed workflows per second. The last column shows p95 latency for all nine operations.

| Jobs | BSD files | JUtils batch | BSD + Apple Git | BSD + Xcode Git | JUtils + Git | vs stock macOS | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21.0 | 452.6 | 13.2 | 15.3 | 48.6 | 3.68× | 21.1 ms |
| 8 | 98.0 | 2,005.4 | 61.0 | 76.2 | 229.5 | 3.77× | 38.5 ms |
| 16 | 104.4 | 1,932.5 | 67.7 | 82.8 | 243.2 | 3.59× | 70.5 ms |
| 30 | 109.8 | 2,180.8 | 68.8 | 82.0 | 249.4 | 3.63× | 168.1 ms |

### Path checks in one process

Each run calls `pwd -P`, `realpath`, `readlink`, `stat`, `dirname` and `basename` in order. JUtils runs one batch. The other columns use six separate executables, including external `pwd`. For a single working-directory check, use the shell builtin. Rates are completed sets per second and p95 is in milliseconds.

| Jobs | JUtils | BSD | GNU | uutils | vs best | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 691.4 | 177.0 | 135.5 | 47.9 | 3.91× | 1.55 ms |
| 8 | 3,222.3 | 802.6 | 659.3 | 232.8 | 4.02× | 2.91 ms |
| 16 | 3,682.7 | 944.4 | 781.3 | 273.0 | 3.90× | 5.38 ms |
| 30 | 4,020.9 | 921.0 | 758.6 | 274.6 | 4.37× | 9.20 ms |

### Repository traversal

One job, in operations per second. The first six rows are the individual checks in the batch above. `code.link` points to `code` (1.75 MiB). GNU and uutils use `stat -c %s` for the same byte count. For single path checks, macOS frequently wins on launch time.

The [directory benchmarks](../bench/m4-discovery.csv) use a small tree of 512 files and a larger one with 16,384 files across 16 workspaces and 128 crates. The larger tree contains 4,096 Rust files and 128 manifests. **Search** uses single-threaded fd with hidden entries, no ignore rules and case-sensitive filename filters. It uses ripgrep for the numbered literal search on `logs` (112 MiB), with configuration, color, headings and filename prefixes disabled. That row compares one explicit JUtils batch stage with ripgrep and BSD and GNU grep. The last two rows compare fused excerpts with two-process pipelines using the same flags and full input. All results are checked before timing.

<details>
<summary><strong>Compare discovery, search and excerpt rates</strong></summary>

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `pwd -P` | 720.9 | 1,065.2 | 824.0 | 287.3 | — | 0.68× |
| `realpath code.link` | 704.9 | 1,069.9 | 808.9 | 275.4 | — | 0.66× |
| `readlink code.link` | 660.6 | 940.3 | 779.1 | 254.2 | — | 0.70× |
| `stat -f %z code` | 659.1 | 924.1 | 718.6 | 235.9 | — | 0.71× |
| `dirname tree/file123.rs` | 679.3 | 1,075.0 | 798.0 | 259.4 | — | 0.63× |
| `basename -s .rs tree/file123.rs` | 663.2 | 1,074.0 | 826.5 | 263.3 | — | 0.62× |
| `ls -a tree` | 621.1 | 688.0 | 622.4 | 241.0 | — | 0.90× |
| `nl -ba code` | 458.3 | 151.7 | 134.8 | 191.9 | — | 2.39× |
| `batch rg -nF needle logs` | 69.3 | 1.966 | 19.2 | — | 58.3 | 1.19× |
| `find tree -type f -name '*.rs'` | 635.5 | 716.7 | 605.4 | — | 244.3 | 0.89× |
| `find project -name '*.rs' -type f` | 136.2 | 51.9 | 102.5 | — | 71.1 | 1.33× |
| `find project -type f -name Cargo.toml` | 141.1 | 56.6 | 110.0 | — | 77.7 | 1.28× |
| `pipe cat -n logs :: sed -n 1900000,1900020p` | 87.8 | 0.265 | 4.736 | — | — | 18.54× |
| `pipe nl -ba logs :: sed -n 1900000,1900020p` | 70.6 | 2.973 | 2.721 | — | — | 23.76× |

</details>

### Pipeline throughput

The runner compares `cat code | grep -aF needle | wc -l` with `jutils pipe cat code :: grep -aF needle :: wc -l` on the same 1.75 MiB file. Both return the same count. JUtils handles all three stages in one process. The p95 columns show the time to finish one pipeline.

| Jobs | BSD runs/s | JUtils runs/s | vs BSD | BSD p95 | JUtils p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 90.8 | 657.7 | 7.24× | 15.10 ms | 1.67 ms |
| 8 | 438.1 | 3,042.5 | 6.94× | 20.21 ms | 3.14 ms |
| 16 | 436.1 | 3,484.9 | 7.99× | 39.98 ms | 5.92 ms |
| 30 | 469.1 | 3,477.9 | 7.41× | 97.24 ms | 10.62 ms |

### Utility throughput

Invocations per second at one job. The inputs are 1.75 MiB of generated source (`code`), a 512-file directory (`tree`) and ten million empty lines (`lines`). **vs best** compares JUtils with the fastest measured competitor for that row. Ratios below 1× favor the competitor. The search column uses ripgrep for grep and fd for find. A dash means no equivalent measurement.

<details>
<summary><strong>Compare the 13 individual commands</strong></summary>

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `grep -aF needle code` | 639.4 | 110.6 | 673.0 | — | 328.5 | 0.95× |
| `cut -d : -f 2 code` | 548.7 | 43.5 | 400.0 | 235.6 | — | 1.37× |
| `head -n 100 code` | 691.6 | 1,057.9 | 778.2 | 260.0 | — | 0.65× |
| `tail -n 100 code` | 666.8 | 1,030.7 | 732.4 | 267.9 | — | 0.65× |
| `cat code` | 646.9 | 948.6 | 752.0 | 264.3 | — | 0.68× |
| `sed -n 30,100p code` | 673.0 | 289.3 | 310.9 | — | — | 2.16× |
| `ls -1 tree` | 639.6 | 735.9 | 643.4 | 241.3 | — | 0.87× |
| `find tree -maxdepth 1 -type f -print` | 610.4 | 722.2 | 619.5 | — | 254.9 | 0.85× |
| `wc -l lines` | 401.3 | 103.4 | — | — | — | 3.88× |
| `sort code` | 321.6 | 118.4 | 137.0 | 157.7 | — | 2.04× |
| `uniq code` | 535.4 | 255.8 | 257.1 | 230.0 | — | 2.08× |
| `tr : , < code` | 650.7 | 20.5 | 421.1 | 265.4 | — | 1.55× |
| `awk '{print $1}' code` | 519.2 | 31.3 | 104.2 | — | — | 4.98× |

</details>

### Filtering and deduplication

Files per second at one job. The filter scans 112 MiB of source (`logs`), with 16,640 matching records out of 2,097,152. The line numbering tests print all 524,288 lines in 28 MiB of source (`large`). The runner checks output against macOS before timing and drains stdout during timing.

Each list has 1.2 million paths and 512 distinct names. The [fixture generator](../bench/plans.rs) groups consecutive copies in runs of 256 in `paths`. In `cycling`, it repeats the same 512 names in a fixed order. In `shuffled`, it redistributes the exact same entries with a seeded shuffle. Compare the cycling and shuffled rows for each tool to see how input order affects throughput.

The [first-seen example](guide.md#deduplicate-a-path-list) streams the list with awk. On these inputs `sort -u` reads the whole file into memory. The final column shows JUtils peak resident memory across [ten runs](../bench/m4-selectors.csv).

<details>
<summary><strong>View filtering, deduplication and peak memory</strong></summary>

| Command | JUtils | BSD | GNU | uutils | vs best | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '/needle/' logs` | 79.1 | 0.454 | 6.321 | — | 12.51× | 3.00 |
| `awk '/needle/ {print $2}' logs` | 81.1 | 0.448 | 6.306 | — | 12.87× | 2.41 |
| `awk '/needle/ {n++} END {print n+0}' logs` | 80.4 | 0.448 | 6.390 | — | 12.59× | 2.02 |
| `awk '!seen[$0]++' paths` | 276.0 | 2.298 | 10.7 | — | 25.90× | 2.22 |
| `sort -u paths` | 164.4 | 7.852 | 26.5 | 34.8 | 4.72× | 22.59 |
| `sort -u cycling` | 212.5 | 3.683 | 17.9 | 16.5 | 11.87× | 22.31 |
| `awk '!seen[$0]++' cycling` | 207.6 | 2.276 | 8.653 | — | 23.99× | 2.22 |
| `sort -u shuffled` | 48.7 | 4.586 | 14.7 | 15.0 | 3.24× | 22.61 |
| `awk '!seen[$0]++' shuffled` | 55.3 | 2.300 | 8.236 | — | 6.72× | 2.22 |
| `cat -n large` | 86.5 | 1.295 | 37.6 | 59.7 | 1.45× | 2.03 |
| `nl -ba large` | 68.1 | 11.8 | 10.2 | 38.8 | 1.76× | 30.02 |
| `uniq -c paths` | 194.5 | 16.5 | — | — | 11.81× | 22.33 |

</details>

### Record counts and case-insensitive search

Files per second at one job. The `code` fixture contains 1.75 MiB of generated source. The `large` and `logs` files repeat that source to reach 28 MiB and 112 MiB. The `lines` and `dense-log` stress tests contain 10,000,000 and 41,943,040 empty lines respectively.

<details>
<summary><strong>View matching and counting rates</strong></summary>

| Command | JUtils | BSD | GNU | rg | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'END {print NR}' code` | 654.8 | 31.7 | 183.1 | — | 3.58× |
| `sed -n '$=' code` | 661.9 | 207.7 | 266.9 | — | 2.48× |
| `grep -c '^' code` | 667.1 | 370.0 | 464.1 | 294.9 | 1.44× |
| `awk 'END {print NR}' lines` | 448.2 | 2.073 | 6.274 | — | 71.44× |
| `sed -n '$=' lines` | 462.3 | 0.998 | 4.019 | — | 115.02× |
| `grep -c '^' lines` | 460.1 | 2.746 | 6.218 | 6.823 | 67.43× |
| `grep -i NeEDLe code` | 627.6 | 36.6 | 485.2 | 321.0 | 1.29× |
| `grep -ic NeEDLe large` | 205.2 | 2.378 | 99.3 | 134.1 | 1.53× |
| `awk 'END {print NR}' logs` | 88.8 | 0.553 | 11.2 | — | 7.90× |
| `sed -n '$=' logs` | 89.1 | 4.246 | 6.239 | — | 14.27× |
| `grep -Fc needle logs` | 83.4 | 1.930 | 27.9 | 72.9 | 1.14× |
| `grep -c '^$' lines` | 447.5 | 2.674 | 6.445 | 6.858 | 65.25× |
| `sed -n '$=' dense-log` | 188.0 | 0.237 | 0.960 | — | 195.82× |

</details>

### Record excerpts and anchors

Files per second at one job. The 112 MiB log has 2,097,152 records. The 28 MiB file (`large`) repeats the source fixture 16 times. The final-line test uses 10 million blank lines (`lines`). All variants read through EOF.

<details>
<summary><strong>Compare record and anchor queries</strong></summary>

| Command | JUtils | BSD | GNU | ripgrep | vs best |
| --- | ---: | ---: | ---: | ---: | ---: |
| `awk 'NR>=1900000 && NR<=1900020' logs` | 86.2 | 0.549 | 6.990 | — | 12.33× |
| `awk 'NR==30000 {print $2}' code` | 646.3 | 34.2 | 155.6 | — | 4.15× |
| `awk '{n+=NF} END {print n+0}' large` | 235.7 | 2.188 | 14.7 | — | 16.04× |
| `awk 'END {print $0}' large` | 256.1 | 2.221 | 38.0 | — | 6.74× |
| `sed -n '$p' lines` | 478.7 | 0.994 | 3.997 | — | 119.76× |
| `sed -n '/^needle/p' large` | 232.2 | 9.950 | 21.9 | — | 10.59× |
| `grep -c '^needle' logs` | 80.7 | 3.711 | 32.1 | 67.5 | 1.20× |

</details>

### Field lookups and line numbers

Operations per second at one job. Input sizes are 112 MiB for `logs`, 28 MiB for `large`, 1.2 million entries for `paths` and 8,192 files for the directory `wide`. The search column compares against ripgrep for grep and fd for find. The runner drains stdout for every variant.

<details>
<summary><strong>Compare field extraction and line lookups</strong></summary>

| Command | JUtils | BSD | GNU | uutils | Search | vs best |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `awk '$1 == "needle" {print $2}' logs` | 76.5 | 0.542 | 4.798 | — | — | 15.95× |
| `awk '$1 == "needle" {n++} END {print n+0}' large` | 213.7 | 2.166 | 17.4 | — | — | 12.26× |
| `awk '/needle/ {print NR}' large` | 194.5 | 1.816 | 22.1 | — | — | 8.80× |
| `sed -n '/^needle/=' large` | 208.2 | 9.655 | 22.0 | — | — | 9.48× |
| `grep -n needle logs` | 66.7 | 1.962 | 18.7 | — | 56.4 | 1.18× |
| `grep -Fxc src/module_7.rs paths` | 264.3 | 3.444 | 143.9 | — | 166.3 | 1.59× |
| `ls -1A wide` | 259.9 | 118.4 | 183.8 | 114.5 | — | 1.41× |
| `find wide -maxdepth 1 -type f -print` | 282.6 | 156.4 | 231.3 | — | 116.3 | 1.22× |

</details>

For [numbered fixed-string searches](../bench/m4-sparse.csv) at 30 jobs, JUtils scanned **1,389 path lists/s** with a peak of **2.25 MiB** per process. GNU grep handled 3,244/s, ripgrep 993/s and macOS grep 22/s. Each invocation ran `grep -Fn src/module_7.rs paths` against 1.2 million paths in groups of 256. JUtils reads blocks, counts skipped lines and keeps only the matching output until the entire input passes its text checks.

### Record lengths

Files per second at one job. The `diagnostics` fixture contains 1,048,576 generated rows, including empty lines, UTF-8 messages and 4,096 lines over 120 bytes. The last three rows repeat the byte total on the standard 1.75 MiB, 28 MiB and 112 MiB source files to show how startup affects throughput. All variants read to EOF. The runner checks each answer against macOS awk and drains stdout during timing.

<details>
<summary><strong>Compare length queries</strong></summary>

| Command | JUtils | BSD | GNU | vs best |
| --- | ---: | ---: | ---: | ---: |
| `awk 'length($0)>120 {print NR}' diagnostics` | 177.3 | 2.336 | 11.9 | 14.93× |
| `awk 'length>120 {n++} END {print n+0}' diagnostics` | 201.4 | 2.413 | 11.9 | 16.95× |
| `awk '{if(length>max)max=length} END {print max+0}' diagnostics` | 240.6 | 2.378 | 11.8 | 20.38× |
| `awk '{n+=length($0)} END {print n+0}' diagnostics` | 257.5 | 2.406 | 13.0 | 19.83× |
| `awk '{n+=length($0)} END {print n+0}' code` | 604.0 | 31.7 | 135.5 | 4.46× |
| `awk '{n+=length($0)} END {print n+0}' large` | 229.5 | 2.117 | 20.6 | 11.16× |
| `awk '{n+=length($0)} END {print n+0}' logs` | 84.2 | 0.530 | 5.715 | 14.74× |

</details>

### Git throughput

![JUtils median throughput vs Apple Git was 1.73×. JUtils median throughput vs Xcode Git was 0.76×. JUtils median throughput vs Homebrew Git was 0.74×. Each dot is one Git operation. Below 1×, calling Git directly was faster.](images/detail.svg)

The chart pairs `jutils apple-git` with Apple Git and Xcode Git, and `jutils git` with Homebrew Git. The median gives equal weight to each of the [ten operations](../bench/m4-tools.csv).

Reads per second at one job. `apple-git` calls Xcode Git directly. The `git` wrapper calls the Git on PATH, which was Homebrew Git on this Mac. Both wrappers add launch overhead. Direct Xcode Git beat the `apple-git` wrapper on 10 of 10 single-job reads. If the project already uses the intended Git executable, call it directly. JUtils now answers common forms of `status`, `diff --stat`, `log`, `show` and `rev-parse` without starting Git. [Newer results](../bench/results.md#git-status-and-diff) show where that is faster.

<details>
<summary><strong>View rates for each Git command and route</strong></summary>

| Read | Apple Git | Xcode Git | `apple-git` | Homebrew Git | `git` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `status --porcelain` | 96.6 | 219.7 | 166.9 | 195.5 | 144.4 |
| `diff -- code` | 60.8 | 94.1 | 82.2 | 101.6 | 87.5 |
| `log -1 --format=%s` | 101.4 | 236.8 | 191.4 | 224.6 | 161.9 |
| `show HEAD:code` | 97.3 | 222.7 | 168.1 | 197.6 | 147.3 |
| `grep -F needle -- code` | 92.8 | 200.8 | 152.9 | 197.8 | 151.4 |
| `cat-file -p HEAD:code` | 101.4 | 229.7 | 170.9 | 204.5 | 153.6 |
| `-C tree rev-parse --show-toplevel` | 118.7 | 329.8 | 222.6 | 288.7 | 196.6 |
| `-C tree ls-files` | 116.3 | 316.4 | 215.0 | 279.3 | 192.5 |
| `--no-pager ls-tree --name-only HEAD` | 108.8 | 280.2 | 196.1 | 240.4 | 172.8 |
| `blame -L 1,20 HEAD -- code` | 92.9 | 197.5 | 154.4 | 180.9 | 137.3 |

</details>

### Startup and short reads

The first four timings are median launch and empty-file copy times in milliseconds. A fresh executable and its immediate repeat share a path. Installed binaries are warm. The last two columns count full batches per second, each reading ten lines from 64 separate 256 KiB files.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm | Head batches/s | Tail batches/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 134.624 | 7.179 | 0.933 | 1.419 | 471.2 | 452.3 |
| 8 | 135.561 | 7.463 | 1.429 | 1.902 | 1,889.3 | 1,838.0 |
| 16 | 140.292 | 5.464 | 2.726 | 3.661 | 1,943.0 | 1,876.2 |
| 30 | 140.386 | 7.316 | 4.365 | 6.133 | 1,854.8 | 1,831.1 |

<!-- end results -->

[Files and processes](../bench/m4-agents.csv) · [Tools and workflows](../bench/m4-tools.csv) · [Path checks](../bench/m4-navigation.csv) · [Recursive discovery](../bench/m4-discovery.csv) · [Numbered output](../bench/m4-numbered.csv) · [Counts and excerpts](../bench/m4-counts.csv) · [Filters and paths](../bench/m4-selectors.csv) · [Record excerpts](../bench/m4-excerpts.csv) · [Lookups](../bench/m4-lookups.csv) · [Record lengths](../bench/m4-lengths.csv) · [Byte totals by size](../bench/m4-length-scale.csv) · [Directories](../bench/m4-directories.csv) · [Stress tests](../bench/m4-dense.csv) · [Streaming counts](../bench/m4-stream.csv) · [Startup](../bench/m4-counts-startup.csv)

### Every kind of search against ripgrep

`jutils rg` against ripgrep 16.0.0, 31 rounds each in random order, on a Mac busy with other work (load 65 on 32 cores). Every answer had the same lines and exit code. CPU is user plus system time in milliseconds. Won means a 5% better median and ahead in at least 22 rounds. Of 27 cases JUtils won 14, 13 are ties and none is lost.

| Search | JUtils ms (CPU) | ripgrep ms (CPU) | JUtils ahead | |
|---|---:|---:|---:|---|
| 128 files, rare word | 12.5 (8) | 15.7 (21) | 27 of 31 | won |
| 4,096 files, rare word | 99.9 (327) | 105.8 (513) | 17 of 31 | tie |
| 4,096 files, no hit | 117.9 (274) | 122.2 (433) | 20 of 31 | tie |
| 4,096 files, pattern | 109.6 (290) | 103.2 (434) | 15 of 31 | tie |
| 4,096 files, hidden and ignored too | 94.2 (273) | 115.0 (427) | 20 of 31 | tie |
| 20,480 files, rare word | 786.3 (2598) | 1017.5 (7631) | 20 of 31 | tie |
| 20,480 files, `-g '*.ts' -l` | 470.1 (1979) | 819.6 (6134) | 28 of 31 | won |
| project, rare word | 120.2 (460) | 170.8 (1528) | 24 of 31 | won |
| project, common word | 119.3 (435) | 118.0 (690) | 19 of 31 | tie |
| project, `-i` | 117.6 (458) | 124.3 (754) | 25 of 31 | won |
| project, `-w` | 138.3 (477) | 129.8 (726) | 18 of 31 | tie |
| project, `-l` | 120.1 (456) | 228.2 (1404) | 30 of 31 | won |
| project, `-c` | 84.6 (313) | 177.0 (1107) | 31 of 31 | won |
| project, `-C2` | 86.4 (328) | 93.9 (540) | 22 of 31 | won |
| project, pattern | 81.0 (308) | 86.8 (492) | 26 of 31 | won |
| project, three words | 79.5 (301) | 83.5 (492) | 21 of 31 | tie |
| project, accented letter | 91.8 (346) | 93.9 (545) | 22 of 31 | tie |
| project, two globs | 35.6 (119) | 38.8 (183) | 22 of 31 | won |
| project, no hit | 107.8 (399) | 110.9 (602) | 20 of 31 | tie |
| project, `--files` | 11.6 (21) | 14.7 (36) | 30 of 31 | won |
| one small file | 6.6 (4) | 7.7 (5) | 24 of 31 | won |
| 18 MB file, rare word | 8.7 (9) | 10.1 (7) | 26 of 31 | won |
| 18 MB file, `-c` | 12.1 (9) | 12.6 (9) | 20 of 31 | tie |
| 18 MB file, `-i` | 12.3 (9) | 12.5 (9) | 16 of 31 | tie |
| 18 MB file, pattern | 12.3 (9) | 12.8 (9) | 22 of 31 | tie |
| small file as input | 7.6 (4) | 9.5 (6) | 26 of 31 | won |
| 18 MB file as input | 9.4 (6) | 9.8 (7) | 15 of 31 | tie |

Why the 4,096 small files are a tie: macOS needs about 20 µs to open a file, for every program, and opens them mostly one after the other. JUtils takes as long there as a program that only opens and reads the files. Repeat it with `python3 bench/ripgrep.py target/release/jutils "$(command -v rg)"`. No number exists for an idle Mac. A [newer run](../bench/results.md#searching-whole-folders) includes 4,096 small files.

## How to reproduce

Build the [universal binary](guide.md#build-and-use), then run these commands from the project root. The Rust driver generates fixtures, checks results and times commands in one process. Use `--only` to run selected cases.

```sh
cargo build --locked --release --example benchmark
bench=target/release/examples/benchmark
export JUTILS="$PWD/dist/jutils"
"$bench" --agents --batches 5 --out target/m4-agents.csv
"$bench" --fresh-index --only git-status sequence --out target/m4-git-created.csv
"$bench" --out target/m4-tools.csv
"$bench" --traversal --out target/m4-navigation.csv \
  --only pwd realpath readlink stat dirname basename nl inspect
"$bench" --traversal --jobs 1 --batches 5 --rounds 2 --out target/m4-discovery.csv \
  --only find-small find-source find-manifest ls-all
"$bench" --traversal --jobs 1 --batches 5 --rounds 1 --out target/m4-numbered.csv \
  --only rg cat-window nl-window
"$bench" --counters --out target/m4-counts.csv \
  --only awk-code sed-code grep-code fold-code head-batch tail-batch
"$bench" --counters --out target/m4-dense.csv \
  --only awk-lines sed-lines grep-lines fold-large --jobs 1 --batches 1
"$bench" --counters --jobs 1 --batches 1 --out target/m4-stream.csv \
  --only awk-logs sed-logs grep-logs blank-lines sed-dense-log
"$bench" --selectors --jobs 1 --batches 5 --rounds 2 --out target/m4-selectors.csv
"$bench" --excerpts --jobs 1 --batches 1 --out target/m4-excerpts.csv
"$bench" --lookups --jobs 1 --batches 10 --rounds 1 --out target/m4-lookups.csv \
  --only awk-key awk-key-count awk-locations sed-locations grep-locations grep-whole
"$bench" --lookups --jobs 1 --batches 10 --out target/m4-directories.csv --only ls-wide find-wide
"$bench" --lengths --jobs 1 --batches 10 --rounds 1 --out target/m4-lengths.csv \
  --only awk-long awk-long-count awk-max awk-bytes
"$bench" --lengths --jobs 1 --batches 10 --rounds 1 --out target/m4-length-scale.csv \
  --only awk-bytes-code awk-bytes-large awk-bytes-logs
"$bench" --startup --out target/m4-counts-startup.csv
```

To reproduce the [session benchmark](../examples/sessions.rs), use ripgrep 16.0.0 and Homebrew Git 2.56.1 on PATH. These tests time local Rust processes communicating over pipes. They exclude agent reasoning, MCP client overhead and network calls.

```sh
cargo build --release --locked --example sessions
RG="$(command -v rg)" GIT_BIN="$(command -v git)" REPEATS=3 \
  target/release/examples/sessions 1 8 16 30 100 >target/m4-sessions.csv
CORE_ONLY=1 RG="$(command -v rg)" GIT_BIN="$(command -v git)" REPEATS=3 \
  target/release/examples/sessions 1 8 16 30 100 >target/m4-core.csv
```

The fixture holds 128 generated Rust files and a tracked edit. Each lane starts one worker and sends one initial request plus `max(3, ceil(12 / lanes))` repeat requests. External comparisons use fresh commands on the same data, including one multi-pattern ripgrep command for the eight distinct literals. Ripgrep includes hidden and ignored paths and sorts by path. Three batches rotate the order. The runner checks success and concatenated bytes on every request. Wall time includes launch, replies, JSON decoding, shutdown and reaping. The first request includes process startup with normal OS caches. The CSV reports first and warm median and p95, mean CPU milliseconds per request, average busy cores and peak single-child RSS using `wait4`. CPU and memory exclude the driver.

The [code context tests](../bench/m4-core.csv) add one untracked test file. The eight-symbol workload sends the same eight distinct function names as separate requests and as one grouped request. Each route keeps its worker open. The timed unit is a complete set of eight answers. Eight independent CLI calls provide the untimed reference. Each 256-pattern search combines 128 present and 128 absent literals in a single invocation. Context looks up one function. Impact checks both the tracked edit and untracked test against fresh Git output. The comparison for those two tasks is the same JUtils query in a new process. The driver compares the complete JSON answers except for `index.parsed`, which measures cache reuse. The [live Codex test](tasks.md) is separate and opt-in.

For a benchmark refresh, provide `gdiff` and `rg` for the opening comparisons, refresh the report CSVs in `bench/` for the measured build, update machine details and binary hashes, then run `target/release/examples/benchmark --report`. The [report generator](../bench/report.rs) updates the opening comparisons, workflow summary, [session results](#session-throughput) and the chart and tables under [Measurements](#measurements). Recheck the [CLI comparisons](images/compare.svg), [workflow chart](images/scale.svg), [Git chart](images/detail.svg) and surrounding prose against the refreshed rows. `cargo test --locked --example benchmark` checks them against the CSVs.

<details>
<summary>Inputs, timing and competitor versions</summary>

The [Rust runner](../bench/main.rs) uses seeded inputs and shuffles variant order. For the `previous` rows in the selector CSV, add `--baseline "$CONTROL"` to the `--selectors` command. Set `CONTROL` to the path of the universal binary built from [0874f4d](https://github.com/JudeMurphy/JUtils/commit/0874f4d9d838e378a214ea570b179044e9a14f27). Four regression checks use the same control. The control rows stay out of the comparison tables. At 30 jobs, throughput for the numbered path search was 2.3% lower than the control. At one job the 200-launch checks measured 0.2% lower throughput for `grep -aF` and 0.3% lower throughput for awk field extraction. Small differences can reflect run-to-run variation.

```sh
"$bench" --baseline "$CONTROL" --jobs 1 --out target/m4-controls.csv \
  --only grep cut head tail cat sed ls find wc sort uniq tr awk
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only grep --out target/m4-grep-check.csv
"$bench" --baseline "$CONTROL" --jobs 1 --batches 20 --only awk --out target/m4-awk-check.csv
"$bench" --filters --batches 5 --baseline "$CONTROL" --only grep-number grep-path --out target/m4-sparse.csv
```

[Numbered search](../bench/m4-sparse.csv) · [Utility controls](../bench/m4-controls.csv) · [Fixed-string search check](../bench/m4-grep-check.csv) · [First-field extraction check](../bench/m4-awk-check.csv)

1. The [default suite](../bench/plans.rs) creates a temporary Git repository with 512 files in `tree` and 16,384 pairs of generated records in `code`. Every 127th pair matches. It dates the 512 unchanged files to January 1, 2025 UTC before indexing, commits the fixture and appends one line to `code`. The untracked inputs are `empty`, `large` and `lines`. Git uses isolated configuration and disables optional locks for every variant.
2. The runner checks output, diagnostics and exit codes before timing. For `find` it compares the same pathnames with duplicates, allowing different traversal orders. GNU and uutils versions of `wc` and `uniq -c` use different count padding and are excluded.
3. The [timing harness](../bench/measure.rs) starts jobs together without a shell and uses the C locale. Each variant normally runs in three batches with at least two rounds per job and ten operations per batch. The dense, streaming and excerpt CSVs use one batch of ten launches each. The lookup and both record length CSVs use ten shuffled batches of one launch. The directory CSV uses ten batches of ten launches. An explicit `--rounds` sets the launches per job in each batch. Discovery and selector cases use five shuffled batches of two launches each. Numbered excerpts use five batches of one launch. The counter, selector, excerpt, lookup, traversal and record length suites drain stdout through a pipe. Other tests use `/dev/null`, which can allow shortcuts.
4. Rates divide completed operations by total elapsed batch time. Ratios use the CSV rates before display rounding. p95 uses nearest rank. The CSVs include per-operation elapsed time, mean child CPU time and maximum single-child RSS. Divide samples by operations per second for total measured wall time. Small differences can reflect noise.
5. The [startup test](../bench/main.rs) runs 20 pairs per concurrency, first on a fresh copy written with `F_NOCACHE` and then on the same path. This approximates a cold executable. System caches remain in place.

Git may check file contents again when a file and the index share a timestamp. The [creation-time control](../bench/m4-git-created.csv) retains all `git-status` and `sequence` rows from a run without the fixed file times. Use `--fresh-index` as shown above. Whether the timestamps coincide depends on when the run starts. JUtils leaves repository timestamps alone.

The driver finds optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or under `target/competitors/FORMULA/VERSION/bin`. The build used Xcode 26.4 and SDK 26.4. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, diffutils 3.12, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

</details>
