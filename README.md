# JUtils

A small Rust multicall binary for macOS development work. Use it explicitly for byte searches, log filtering, field extraction, counting, and selected pipelines. Unsupported utility forms run the system command with the original arguments. No daemon, shell hooks, persistent index, or background workers.

**0.1.0 · experimental** · The Rust implementations cover the forms below. Broader BSD compatibility depends on the installed system tools. The performance goals are 2× throughput on representative command sequences and up to 100× on suitable individual operations.

## Build and use

Use macOS with Xcode or Command Line Tools, rustup, and Python 3.10 or newer for the test and benchmark scripts. The repository pins Rust 1.100.0. Build a local native binary or create the three ad-hoc signed release files.

```sh
cargo build --locked --release
LC_ALL=C ./target/release/jutils grep -aFn 'fn ' src/main.rs
LC_ALL=C ./target/release/jutils pipe cat src/main.rs :: grep -aF 'fn ' :: wc -l

rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/release.sh
(cd dist && shasum -a 256 -c SHA256SUMS)
```

| Release file | Architecture | Validation |
| --- | --- | --- |
| `dist/jutils` | Universal Mach-O | Both slices and signatures checked. Executed on M4. |
| `dist/jutils-aarch64` | Apple Silicon | Native ARM64 build tested on M4 |
| `dist/jutils-x86_64` | Intel | Cross-built and signature checked. Intel execution pending. |

Both slices target macOS 11.0 or newer. Only macOS 26.6.2 on an M4 MacBook Air was tested. Older systems, M3 Ultra, other Apple Silicon and Intel Macs remain unverified. No Rosetta dependency. The [release script](scripts/release.sh) remaps build paths and sets a content-derived Mach-O UUID before local signing. Two separate build directories on the same toolchain produced identical [hashes](bench/m4-SHA256SUMS). Ad-hoc signatures provide no developer identity or notarization.

Run in place or install under a new, unused name in your own bin directory. No system changes are required.

```sh
mkdir -p "$HOME/.local/bin"
cp -n dist/jutils "$HOME/.local/bin/jutils"
```

## Compatibility

Fast paths operate on a single regular file, with non-terminal stdout and `COMMAND_MODE` unset. Use `LC_ALL=C` or `LC_ALL=POSIX` explicitly for the text and directory operations. The raw file commands `cat`, `head`, `tail`, and `wc` also work without that override. Keep the original locale when language-specific behavior matters.

| Command form | What runs in Rust |
| --- | --- |
| `grep -aF TEXT FILE` | Fixed nonempty literal without a leading dash or newline. Also `-Fa`, `-aFn`, `-aFc`. The `-F`, `-Fn`, `-Fc` forms require bounded text. |
| `cut -d : -f 2 FILE` | One single-byte delimiter other than LF, one field from 1 through 2048 |
| `head [-n N] FILE`, `tail [-n N] FILE` | Positive decimal counts, default 10. Tail scans backward. |
| `cat FILE` | Byte copy |
| `sed -n 30,100p FILE` | Inclusive positive ascending line range. Reads to EOF to catch errors. |
| `ls -1 DIR` | Visible names in byte order, no color environment overrides |
| `find DIR -maxdepth 1 -type f -print` | Direct regular children, including dotfiles, without following symlinks |
| `wc -l FILE` | Also `-c`, `-lc`, `-cl` and `wc -l < FILE`. Uses BSD column spacing. |
| `sort [-r] FILE` | Bounded text, at most 500,000 LF bytes, bytewise order |
| `uniq [-c] FILE` | Adjacent equal lines in bounded text |
| `tr : , < FILE` | Single literal byte to byte with regular stdin. No sets, ranges, or escapes. |
| `awk '{print $1}' FILE` | Exact field-print form for fields 1 through 99 with default separators on bounded text |

Bounded text means at most 8 MiB without NUL bytes. These commands decide whether to delegate before writing output. Directory collection is capped at 65,536 selected names. Large text sorts, unrecognized flags, regular expressions, complex programs, non-UTF-8 arguments, terminal formatting and special inputs generally use native tools. Native fallback can add startup overhead. For a GNU spelling, `jutils --gnu sort ...` runs `gsort` from PATH, with the same prefix rule for other utilities. Missing executables return 127.

Streaming uses 128 KiB blocks and [memchr](https://docs.rs/memchr/) for byte and substring search. It selects supported SIMD implementations, including runtime AVX2 detection on Intel and baseline NEON on Apple Silicon, with portable library fallbacks. Search and cut retain a split record across reads, so memory can grow with the longest line. Each Rust invocation uses one worker. Delegated tools control their own parallelism.

### Pipeline grammar

```sh
LC_ALL=C jutils pipe grep -aF needle code :: wc -l
LC_ALL=C jutils pipe cat code :: grep -aF needle
LC_ALL=C jutils pipe cat code :: grep -aF needle :: wc -l
```

These are literal argument lists. No shell is evaluated. Matching regular-file cases use a single scan. A no-match search returns 1 on its own and a final count returns 0 with the BSD-formatted zero. Supported shapes with other locales, missing inputs or special files use native stages and the last stage's status. Invalid shapes return 2. Keep ordinary shell pipelines for `pipefail`, per-stage statuses, option-like operands, or other stages. Midstream I/O failures on fused paths are reported directly and may have different diagnostics or status from a multi-process shell pipeline.

### Git and agents

`jutils git ...` executes Git from PATH unchanged. `jutils apple-git ...` explicitly selects `/Applications/Xcode.app/Contents/Developer/usr/bin/git` for direct `status`, `diff`, `log`, `show`, `grep` and `cat-file` invocations. This saves Apple's launcher overhead. Use it only when `xcrun --find git` resolves to that installation and the agent permits it. With `DEVELOPER_DIR` set, a missing Xcode Git, leading global options, mutations or other commands it runs `/usr/bin/git`. Git handles all history, filters, attributes, hooks, repository discovery, index updates and errors. No Git results are cached.

1. In Claude Code or Codex, request the exact executable and arguments in the project session. Preserve existing approval rules for each underlying operation. A blanket allow rule for JUtils would also permit delegated commands such as Git mutations and awk programs.
2. In JBash, run `jbash -c 'LC_ALL=C ./dist/jutils wc -l src/main.rs'` from this checkout.
3. With RTK, run `LC_ALL=C rtk run ./dist/jutils grep -aF name Cargo.toml`. Use the executable directly for byte-exact comparisons.
4. Roll back by removing only your own JUtils copy and any opt-in project instructions. System binaries, PATH and global agent settings remain untouched.

## Measurements

Measured on 2026-12-24 on an Apple M4 MacBook Air (Mac16,13, 10 cores, 24 GiB), macOS 26.6.2 build 25G83, Xcode 26.4, SDK 26.4. Benchmarks use the universal binary running natively on ARM64.

The nine-command sequence reached **2.43×** the BSD and Apple Git baseline at one job and **1.65×** at 30. It missed the 2× goal at 8, 16 and 30 jobs. The 28 MiB single-byte translation reached **107×** BSD throughput. On that same case uutils beat JUtils. Small file copies and short head and tail requests favor the system tools. Direct Xcode Git was faster than routing those reads through JUtils. The benchmarks cover generated fixtures and one machine. Performance on whole development sessions remains unverified.

<!-- results -->

### Nine-command sequence

Throughput in sequences per second. Latency is the JUtils p95 for a complete sequence. The last two columns show mean child CPU time per sequence and the largest individual child RSS.

| Jobs | BSD + Apple Git | BSD + Xcode Git | JUtils | vs Apple | vs Xcode | p95 | CPU | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 11.66 | 13.28 | 28.30 | 2.43× | 2.13× | 36.5 ms | 29.6 ms | 13.5 MiB |
| 8 | 39.76 | 44.47 | 66.06 | 1.66× | 1.49× | 127.6 ms | 108.0 ms | 13.5 MiB |
| 16 | 45.48 | 54.28 | 75.86 | 1.67× | 1.40× | 272.6 ms | 115.6 ms | 13.5 MiB |
| 30 | 48.69 | 55.74 | 80.41 | 1.65× | 1.44× | 567.7 ms | 107.8 ms | 13.5 MiB |

### Utility throughput

The first five result columns are invocations per second at one job. Ratios compare JUtils to BSD at each concurrency. The search column uses ripgrep for grep and fd for find. A dash means no comparable measurement.

| Tool | BSD | JUtils | GNU | uutils | Search | 1 job | 8 jobs | 16 jobs | 30 jobs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 108.6 | 657.7 | 651.2 | — | 324.4 | 6.05× | 6.76× | 6.08× | 6.41× |
| cut | 42.3 | 571.8 | 385.6 | 223.5 | — | 13.52× | 12.18× | 13.08× | 12.97× |
| head | 1,064.9 | 717.8 | 803.1 | 278.1 | — | 0.67× | 0.71× | 0.73× | 0.78× |
| tail | 1,026.2 | 702.1 | 776.6 | 268.7 | — | 0.68× | 0.72× | 0.72× | 0.73× |
| cat | 913.6 | 617.2 | 633.2 | 239.6 | — | 0.68× | 0.76× | 0.76× | 0.76× |
| sed | 278.7 | 680.9 | 301.1 | — | — | 2.44× | 2.53× | 2.57× | 2.64× |
| ls | 726.2 | 624.7 | 628.6 | 240.0 | — | 0.86× | 1.02× | 0.99× | 0.79× |
| find | 383.7 | 291.1 | 537.7 | — | 163.2 | 0.76× | 1.04× | 1.09× | 0.99× |
| wc | 104.0 | 451.6 | — | — | — | 4.34× | 3.57× | 3.90× | 3.72× |
| sort | 108.8 | 249.1 | 125.0 | 148.3 | — | 2.29× | 2.50× | 2.28× | 2.23× |
| uniq | 238.8 | 520.5 | 230.3 | 196.2 | — | 2.18× | 2.23× | 2.41× | 2.22× |
| tr | 18.7 | 551.7 | 406.3 | 260.2 | — | 29.46× | 25.76× | 29.31× | 14.51× |
| awk | 28.6 | 496.8 | 100.8 | — | — | 17.36× | 14.40× | 14.58× | 15.39× |
| pipeline | 92.1 | 630.5 | — | — | — | 6.85× | 7.27× | 7.03× | 8.08× |

### Git throughput

All five rates are invocations per second at one job. Apple is the system launcher. Xcode and Homebrew are direct invocations. The two JUtils modes run the corresponding native Git.

| Read | Apple | Xcode | apple-git | Homebrew | git | vs Apple | vs Xcode | vs Homebrew |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| status | 60.9 | 99.5 | 86.1 | 104.8 | 88.4 | 1.41× | 0.87× | 0.84× |
| diff | 58.2 | 90.6 | 79.9 | 99.8 | 84.4 | 1.37× | 0.88× | 0.85× |
| log | 101.9 | 259.8 | 183.4 | 226.3 | 164.0 | 1.80× | 0.71× | 0.72× |
| show | 88.6 | 210.6 | 157.3 | 190.8 | 137.8 | 1.78× | 0.75× | 0.72× |
| grep | 85.2 | 178.1 | 141.5 | 183.6 | 132.4 | 1.66× | 0.79× | 0.72× |
| cat-file | 89.7 | 208.7 | 144.8 | 161.7 | 136.7 | 1.61× | 0.69× | 0.85× |

### Large file

The same operations on 28 MiB with one job, in invocations per second.

| Tool | BSD | JUtils | GNU | uutils | ripgrep | vs BSD |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| grep | 7.1 | 254.1 | 647.7 | — | 172.3 | 36.03× |
| cut | 2.7 | 123.3 | 44.5 | 69.5 | — | 45.85× |
| tr | 1.3 | 135.0 | 49.9 | 152.4 | — | 107.00× |
| sed | 24.0 | 313.3 | 29.9 | — | — | 13.04× |

### Startup

Median wall time in milliseconds for an empty-file copy. Fresh uses a newly written executable for each wave. Repeat immediately reuses that path. The installed columns use the main matrix.

| Jobs | JUtils fresh | JUtils repeat | BSD installed warm | JUtils installed warm |
| --- | ---: | ---: | ---: | ---: |
| 1 | 882.352 | 4.454 | 1.026 | 1.462 |
| 8 | 872.571 | 4.698 | 1.600 | 2.249 |
| 16 | 884.357 | 6.498 | 2.503 | 3.564 |
| 30 | 883.868 | 7.306 | 4.496 | 6.378 |

<!-- end results -->

### How to reproduce

```sh
cargo build --locked --release --example measure
export JUTILS="$PWD/dist/jutils"
python3 bench/run.py --out target/bench.csv
python3 bench/run.py --large --jobs 1 --out target/large.csv
python3 bench/startup.py > target/startup.csv
```

The [driver](bench/run.py) discovers optional competitors on PATH using Homebrew names such as `gcut`, `uu-cut`, `rg` and `fd`, or locally extracted bottles under `target/competitors/FORMULA/VERSION/bin`. Match versions for comparable runs. The measured versions were macOS BSD tools (grep 2.6.0-FreeBSD, awk 20200816), Apple Git 2.50.1 (Apple Git-155), Homebrew Git 2.56.1, GNU Coreutils 9.13, grep 3.12, sed 4.10, findutils 4.11.0, gawk 5.4.2, uutils 0.13.0, ripgrep 16.0.0 and fd 10.5.2.

1. A seeded fixture duplicates 16,384 source-like records in pairs, matches every 127th pair, and appends one changed line after a Git commit. The tree has 512 files. The large case repeats the original 1.75 MiB file 16 times. The count fixture uses ten million newline bytes to exercise wide columns. GNU and uutils counts are excluded because their padding differs.
2. The sequence runs Git status and diff, grep, head, sed, cut, tail, find, then a cat/grep/wc pipeline. The direct control uses Xcode Git plus BSD tools. The standalone Git comparisons also time Homebrew Git. Git system and global configuration are isolated, with optional locks disabled for all variants. No live working tree is modified.
3. A first observation precedes output validation. Warm samples follow byte and exit checks. Find compares the same pathname multiset because fd traversal order differs. All runs use the C locale and identical input for each case. The [timing harness](examples/measure.rs) starts jobs at a barrier, runs fresh commands without a shell and sends final stdout to `/dev/null`. A null sink can enable shortcuts in some tools, so these timings do not predict terminal or downstream pipe costs. Three shuffled batches each run at least two rounds per job and ten operations in total.
4. Throughput divides total completions by combined elapsed batch time. Speedup divides JUtils throughput by the reference rate. p95 uses nearest rank. Darwin `wait4` supplies user plus system CPU and the maximum RSS of any one child, excluding harness and aggregate concurrent memory. The first observation is repeated across job rows for context. Small differences may be noise.
5. The [startup experiment](bench/startup.py) runs 20 pairs per concurrency using fresh executable copies written with `F_NOCACHE`, then the same paths warm. This is a cold-executable proxy for JUtils and may include macOS security checks. macOS terminated a fresh copy of the system cat executable, so only installed BSD timings are shown. System, dyld and storage caches remain uncontrolled. No reboot or system-wide cache purge was performed.

Full measurements including p95, CPU time and RSS are in [the matrix](bench/m4.csv), [large workloads](bench/m4-large.csv) and [startup waves](bench/m4-startup.csv). After repeating the full M4 protocol, update the three CSVs and run `python3 bench/report.py` to refresh the tables. Keep other machines' measurements separate.

## Verification

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
JUTILS=dist/jutils FUZZ=125 SEED=4903 python3 tests/differential.py
```

Rust tests exhaustively check short inputs from a four-byte alphabet and inject read and write failures. The [differential suite](tests/differential.py) compares output bytes, diagnostics and status, exercises generated binary and malformed inputs, Unicode, long records, permissions, symlinks, native fallback, real temporary Git repositories, pipeline errors and concurrent readers. Increase `FUZZ` or change `SEED` for additional reproducible cases. These tests sample compatibility and cannot certify every BSD flag or filesystem race.
