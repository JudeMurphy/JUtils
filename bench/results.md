# JUtils benchmark results

[JUtils](../README.md) · [Reproduce the tests](README.md) · [Earlier benchmarks](../docs/benchmarks.md)

## How it compares

The macOS comparison across three tools before the [Rust changes below](#rust-and-blood) recorded 76 wins, 18 ties, 17 losses and 9 open cases. JUtils losses include four Git status checkouts, two cat cases, sed ranges, head, the first and last lines of a large log, small-file line counts and one search-many tree. JBash loses two startup cases. JTerm loses startup and two job batches. The five real Git diff comparisons were open then. [Git status and diff](#git-status-and-diff) and [`search-many`](#searching-whole-folders) have been measured again since. There is no new score yet.

The score combines measurements from different runs. The tables below show individual workloads. A median within 5% counts as a tie. Otherwise at least three quarters of the pairs must agree for a win or loss.

**Time** is the median for the whole command, startup included. **Speed** is how often it finishes per second. The last column compares each tool with JUtils.

macOS and GNU use their own `cat`, `sed`, `sort`, `grep` and `find`.

### [Get 21 numbered lines from a 32 MiB log](utility-results.json#L64)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **9.1** | **109** | **Fastest** |
| macOS | 1,106 | 0.9 | 121× slower |
| GNU | 81 | 12 | 8.9× slower |
| uutils | 27 | 36 | 3.0× slower |

### [Search 4,096 files](utility-results.json#L183)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **211** | **4.7** | Tied |
| macOS | 299 | 3.3 | 1.4× slower |
| GNU | 228 | 4.4 | tie |
| ripgrep | 287 | 3.5 | tie |

### [Sort 262,144 paths, keep unique ones](utility-results.json#L98)

This earlier run used a different path list. See [Rust and Blood](#rust-and-blood) for the new `C.UTF-8` results.

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **6.3** | **160** | **Fastest** |
| macOS | 43 | 23 | 6.9× slower |
| GNU | 18 | 57 | 2.8× slower |
| uutils | 20 | 49 | 3.3× slower |

### [Count matches in a 32 MiB log](utility-results.json#L149)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.1** | **141** | **Fastest** |
| macOS | 34 | 29 | 4.8× slower |
| GNU | 9.0 | 111 | 1.3× slower |
| ripgrep | 9.7 | 103 | 1.4× slower |

### [Get 21 plain lines from a 32 MiB log](utility-results.json#L81)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.8** | **129** | **Fastest** |
| macOS | 54 | 19 | 6.9× slower |
| GNU | 52 | 19 | 6.6× slower |
| uutils | 24 | 41 | 3.1× slower |

### [Count all lines](utility-results.json#L115)

This earlier run used `wc -l`. The [new test](#rust-and-blood) counts both lines and bytes with `wc -lc`.

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **8.1** | **123** | **Fastest** |
| macOS | 35 | 28 | 4.3× slower |
| GNU | 10 | 100 | 1.2× slower |
| uutils | 13 | 80 | 1.5× slower |

### [Print numbered hits](utility-results.json#L166)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **8.5** | **117** | **Fastest** |
| macOS | 34 | 29 | 4.0× slower |
| GNU | 13 | 78 | 1.5× slower |
| ripgrep | 12 | 85 | 1.4× slower |

### [List Rust files in order](utility-results.json#L202)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **17** | **58** | Tied |
| macOS | 24 | 41 | 1.4× slower |
| GNU | 16 | 62 | tie |
| fd | 28 | 35 | 1.6× slower |
| ripgrep | 20 | 51 | tie |

### [Find every main.rs in a folder](utility-results.json#L221)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **15** | **67** | Tied |
| macOS | 21 | 48 | 1.4× slower |
| GNU | 16 | 63 | tie |
| fd | 25 | 41 | 1.7× slower |
| ripgrep | 16 | 63 | tie |

### [Read the first line](utility-results.json#L132)

| Tool | Time (ms) | Speed (per s) | vs JUtils |
|---|---:|---:|---:|
| **JUtils** | **7.2** | **139** | Not first |
| macOS | 5.0 | 199 | 1.4× faster |
| GNU | 7.0 | 143 | tie |
| uutils | 13 | 74 | 1.9× slower |

[Apple M3 Ultra · macOS 27.0.1 · JUtils 2156e8d · Coreutils 9.13 · grep 3.12 · sed 4.10 · findutils 4.11.0 · uutils 0.13.0 · ripgrep 16.0.0 · fd 10.5.2](utility-results.json)

[31 randomized rounds](utility-rounds.csv) per task with a warm cache. Every run checked output byte for byte, stderr and exit status. [Reproduce the tests and see the tie rule](README.md). Other work kept the Mac busy during this run (load average 51 on 32 cores at the start), so times are higher than on an idle Mac. All tools ran under the same conditions in shuffled order.

### Searching whole folders

macOS checks one after another, for the whole Mac, who may open a file. Many searches at once used to hold each other up. `grep -r`, `rg`, `search-many` and `understand` now [take turns](../docs/guide.md#compatibility). Times are medians in milliseconds until the last agent has finished `jutils grep -rn needle`, before → after.

| Folder | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| 4,000 files, 16 MB | 43 → 34 | 560 → 345 | 3,361 → 1,011 |
| 4,000 files, 48 MB | 54 → 50, tie | 526 → 303 | 3,231 → 1,005 |
| 2,000 files, 64 MB | 23 → 23, tie | 265 → 169 | 1,640 → 564 |
| 1,500 files, 90 MB | 19 → 18, tie | 201 → 171 | 1,100 → 524 |
| 1,000 files, 100 MB | 14 → 15, tie | 115 → 109 | 779 → 374 |
| 600 files, 178 MB | 14 → 13, tie | 79 → 81, tie | 477 → 236 |
| 480 files, 529 MB | 20 → 20, tie | 84 → 87, tie | 349 → 249 |

JUtils `e174b19` and `96ef2a2` on December 30, 2026, 9 shuffled rounds with 1 and 10 agents and 5 with 30. In folders of large files ten agents are not faster than before.

The next table compares JUtils `c79c98e` with the fastest other tool in the same rounds. There were 15 rounds with 1 agent, 7 or 11 with 10 and 5 with 30. ripgrep ran with four threads.

| Search | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| `search-many`, one word, 3,001 files | 24.4, ugrep 34.1 | 321, ugrep 869 | 909, ripgrep 3,619 |
| `search-many`, three words, same files | 23.4, ripgrep 29.3 | 321, ugrep 878 | 894, ripgrep 3,468 |
| `search-many`, one word, 4,096 small files | 32.4, ripgrep 40.3 | 460, ugrep 1,057 | 1,150, ugrep 4,400 |
| `grep -rnF`, 3,001 files | 26.2, ripgrep 31.6 | 273, GNU grep 357* | 952, macOS grep 2,369* |
| `grep -rnE`, same files | 24.7, ugrep 32.3 | 281, macOS grep 383* | 1,091, macOS grep 2,463* |
| `grep -rnF`, 4,096 small files | 29.9, ugrep 41.7 | 368, macOS grep 457* | 1,168, macOS grep 2,738* |

\* Only macOS grep and GNU grep ran in this group.

These numbers are from a quiet Mac. Turns help while the programs that open files take them. Beside others that don't, a search [stops waiting](../docs/guide.md#compatibility), which the builds above could not do yet. The next table has JUtils `e174b19` → `3a30767` with a word that is in none of 1,000 small files in 1,013 folders, beside 0, 4 or 8 programs that open files without a pause. The Mac was busy with other work, too, with a load of 27 to 89.

| Search, programs beside it | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| `rg`, none | 37.6 → 41.3, tie | 623 → **226** | 2,485 → **781** |
| `rg`, 4 | 129 → 134, tie | 1,532 → 1,062, tie | 3,848 → **3,032** |
| `rg`, 8 | 255 → 266, tie | 1,558 → 1,335, tie | 4,828 → 4,167, tie |
| `grep -r`, none | 96 → **88** | 434 → **294** | 3,323 → 3,462, tie |
| `grep -r`, 4 | 744 → 877, tie | 1,773 → 1,980, slower | 4,093 → 3,958, tie |
| `grep -r`, 8 | 1,265 → 1,255, tie | 2,508 → **1,745** | 4,041 → 3,725, tie |

There were 25 pairs with 1 agent, 11 to 21 with 10 and 7 with 30, in one random order. With 30 agents and `grep -r` the first three rounds took 740 to 838 ms, and the later ones, when the Mac was busier, as long as before.

The slower case lost 9 of 11 pairs. We ran it again on a calmer Mac, 42 pairs with 4 programs and 21 with 2. It was about 8% slower and opened 65 to 68% of all files instead of 70 or 71%. We did not find the cause. Part of it can be the comparison: the older build was the installed file, and on this Mac a copy starts 5 to 10% slower. With nothing beside it ten agents took 377 ms instead of 456 in 11 of 11 pairs, and a third of the processor time.

Since `9a36df9` a search goes on without turns after three slow ones in a row, or one that took four times as long. This is `9363474` → `10d22f1` on December 31, 2026, with plain ripgrep searches running beside it all the time. `rg` searches 4,497 source files and `grep -r` a folder below them with 1,471.

| Search, ripgrep loops beside it | Agents | Milliseconds | Rounds won |
|---|---:|---:|---:|
| `rg -n`, 4 | 10 | 6,662 → **4,010**, ripgrep 2,947 | 7 of 7 |
| `rg -n`, 4 | 30 | 9,893 → **8,058**, ripgrep 6,715 | 5 of 5 |
| `rg -n`, none | 10 | 2,319 → 1,710, tie, ripgrep 2,148 | 6 of 11 |
| `rg -n`, none | 30 | 1,583 → 1,578, tie, ripgrep 5,962 | 5 of 7 |
| `grep -rn --include='*.ts'`, 4 | 30 | 3,408 → **2,612** | 14 of 15 |
| `grep -rln`, 4 | 30 | 3,632 → **3,289** | 14 of 15 |
| `grep -rnC2`, 4 | 30 | 3,660 → **3,077** | 13 of 15 |
| `grep -rn --include='*.ts'`, 1 | 30 | 1,289 → 1,691, slower | 2 of 21 |
| `grep -rn --include='*.ts'`, none | 30 | 351 → 351, tie | 14 of 25 |

ripgrep itself is still ahead beside its own kind. The slower row lost 2 to 13% in three later runs, with 4 of 11, 6 of 15 and 9 of 21 rounds won. With one or no ripgrep loop beside them, `grep -rln` and `grep -rnC2` had no clear winner.

Those runs with 1, 10 and 30 agents missed a slowdown. Next to a few programs without turns our four threads got a small share, and one or three searches took about twice as long as before there were turns. Now three searches at a time have up to 16 threads there, and a thread without work gets half of the files of another. This is `e174b19`, from before the turns, against `5a8e67b` and the commit after it: `rg` with two words in 3,233 Python files, while other searches without turns ran all the time. There were 15 rounds next to four such searches, with a load of 52 to 86. Median milliseconds.

| Agents | `e174b19` | `5a8e67b` → now | Rounds won |
|---:|---:|---:|---:|
| 1 | 753 | 1,493 → **840** | 14 of 15 |
| 3 | 813 | 2,002 → **1,006** | 14 of 15 |
| 10 | 1,514 | 2,375 → **1,803** | 13 of 15 |

So next to such programs the version before the turns was still ahead, by 12 to 24%. With nothing beside them the new one is far ahead of it, and there this change is a tie with 30 agents.

A search then still needed about 150 ms to see that its neighbors take no turns, and only three searches at a time had more threads. Now it sees that sooner, and each search has up to 24 threads there. This is `1fb91a8` against the commit after it on December 31, 2026, with four endless ripgrep searches beside them and the same two words in 3,216 Python files. Median milliseconds.

| Agents | Before → now | ripgrep | Rounds won |
|---:|---:|---:|---:|
| 1 | 436 → **312** | 357 | 9 of 9 |
| 3 | 711 → **573** | 543 | 9 of 9 |
| 10 | 1,670 → **1,373** | 1,168 | 9 of 9 |
| 30 | 4,632 → 4,570, tie | 3,534 | 3 of 4 |

With 5 agents the median was a tie, 853 and 844 ms, and the last one was done after 848 ms instead of 1,153. ripgrep stays ahead beside its own kind with 3 agents or more, except for `rg -l` in one folder, where 3 agents took 520 ms and ripgrep 598. Next to a single ripgrep loop the change is a tie, and ripgrep is 15 to 25% ahead with 3 to 30 agents. With nothing beside them, or with 40 programs that only use the processor, it is a tie with 1 to 30 agents, and there JUtils takes a quarter to nine tenths of the time of ripgrep. `grep -r` is a tie everywhere. A search takes about 3 MB more memory in a crowd.

`grep -rni` no longer leaves files with letters other than ASCII to macOS grep. In one source folder it went from 495 to 16.0 ms alone, from 917 to 244 ms with 10 agents and from 1,928 to 784 ms with 30. ripgrep took 30.3, 434 and 1,303 ms. These 31, 15 and 9 rounds compare the builds just before and after that change. Five other forms of `grep -r` showed no difference.

### Several words in a large log

Patterns such as `error|warning` and searches with `-i` now compare 16 bytes at a time. Median milliseconds with the build just before this change → with it.

| Search | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| `rg -n 'error\|warning'`, 32 MiB log | 42.6 → 9.3 | 55.4 → 18.5 | 97.1 → 40.2 |
| `grep -nE 'error\|warning'`, same log | 10.2 → 3.9 | 30.6 → 15.3 | 60.9 → 26.5 |
| `grep -niE 'error\|warning'`, same log | 12.5 → 4.0 | 32.8 → 13.2 | 70.1 → 26.9 |
| `rg -n 'error\|warning'`, 240 files | 49.1 → 11.0 | 97.6 → 52.1 | 216 → 138 |
| `grep -rnE 'error\|warning'`, 240 files | 45.6 → 10.9 | 116 → 49.1 | 263 → 136 |
| `grep -nF error`, same log | 3.8 → 3.8, tie | 10.6 → 10.7, tie | 28.7 → 29.1, tie |
| `rg -n error`, 240 files | 10.1 → 10.2, tie | 42.1 → 42.4, tie | 157 → 194, tie |

There were 31 shuffled pairs with 1 and 10 agents and 15 with 30. Words that begin with several spaces gained nothing. `grep -nE` for two of them in 32 MiB of source code took 16.6 → 17.7 ms in 15 pairs, a tie. No other program ran in these tests.

### Git status and diff

JUtils answers `git status` and `git diff --stat` in [an ordinary checkout](../docs/guide.md#git-routing) without starting Git. Median milliseconds in five private checkouts, next to the faster of Homebrew and Xcode Git.

| Command, tracked files | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| `status`, 1,100 | 5.3, Git 14.6 | 25.3, Git 63.4 | 46.2, Git 134 |
| `status`, 1,400 | 6.6, Git 17.4 | 17.6, Git 65.0 | 67.1, Git 229 |
| `status`, 1,700 | 5.9, Git 15.2 | 31.6, Git 76.1 | 72.8, Git 168 |
| `status`, 4,500 | 8.6, Git 20.0 | 53.5, Git 152 | 151, Git 478 |
| `status`, 6,600 | 8.4, Git 25.8 | 87.5, Git 208 | 289, Git 702 |
| `diff --stat`, 1,100 | 5.8, Git 10.6 | 18.0, Git 35.4 | 45.7, Git 86.3 |
| `diff --stat`, 1,400 | 5.2, Git 9.1 | 17.6, Git 33.1 | 57.6, Git 97.0 |
| `diff --stat`, 1,700 | 5.1, Git 9.5 | 29.6, Git 54.2 | 66.5, Git 124 |
| `diff --stat`, 4,500 | 14.0, Git 39.9 | 91.7, Git 152 | 212, Git 428 |
| `diff --stat`, 6,600 | 8.6, Git 17.2 | 96.0, Git 133 | 315, Git 449 |

JUtils `84f1687` was ahead in every round, 21 with 1 agent and 11 with 10 and 30. `diff --stat` was slower than Git on a file of 60,000 lines that had nearly all changed, 181 ms against 143 ms.

JUtils reads the history itself, too. In the JUtils checkout `git log --oneline -5` took 2.1 ms with 1 agent, 4.6 ms with 10 and 25.3 ms with 30. Homebrew Git took 6.7, 11.3 and 34.0 ms. `git log --oneline -100` took 5.3, 17.4 and 150 ms against 11.1, 25.8 and 157 ms, a tie with 30. These are medians of 31, 21 and 15 rounds.

### More Git questions without Git

`status -sb`, `diff` in its usual forms and `git grep` over the working tree are answered here, too. Median milliseconds in a private checkout with 6,600 tracked files, 75 of them changed, next to Homebrew Git 2.56.1.

| Command | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| `git grep -n WORD` | **69.6**, Git 591 | **384**, Git 3,063 | **690**, Git 6,350 |
| `git grep -n WORD -- src` | **51.3**, Git 420 | **253**, Git 2,123 | **494**, Git 4,734 |
| `git status -sb` | **17.6**, Git 50.1 | **101**, Git 226 | **302**, Git 710 |
| `git diff` | **19.6**, Git 49.4 | **112**, Git 181 | **360**, Git 536 |
| `git diff --check` | **16.8**, Git 42.4 | **98.7**, Git 168 | **286**, Git 500 |
| `git diff HEAD --stat` | **16.6**, Git 43.4 | **106**, Git 176 | **292**, Git 479 |
| `git diff --name-only` | **14.4**, Git 25.3 | **87.6**, Git 134 | **269**, Git 416 |
| `git diff -- FILE` | **4.3**, Git 9.7 | **7.9**, Git 20.9 | **12.5**, Git 31.3 |

JUtils `10d22f1` was ahead in every round, 21 with 1 agent, 9 with 10 and 5 with 30. `git grep` takes small unchanged files from the pack instead of opening them. [When it may do that](../docs/guide.md#git-routing) is in the guide.

In front of `head`, `git grep` inside JBash now ends when it has the lines that `head` takes. Median milliseconds for `git grep -nE 'A|B' | head -40` in a private checkout with 4,509 tracked files.

| Agents | Before | Now | Bash with Git |
|---|---:|---:|---:|
| 1 | 43.6 | **13.9** | 17.5 |
| 10 | 220.8 | **35.8** | 48.4 |
| 30 | 506.9 | **80.1** | 117.0 |

These are 31, 11 and 7 shuffled rounds on December 31, 2026, and the new build was ahead in all of them. With `| cut -c1-200 | head -20` one agent took 16.1 ms instead of 48.4, and Bash with Git 14.4, so Git is still ahead there. Beside four endless ripgrep searches the first command took 149 ms instead of 383, and Bash with Git 132.

Some calls got slower. `status -sb` with more than 4,000 commits between the branch and its upstream looks first and then asks Git, with 63 to 80% more instructions than before. `diff --stat` takes 2 to 5% more than in the last build, because it looks at each changed file once more after reading it. Against that build it was a tie in time.

### Questions in an open session

An open MCP session or worker now keeps what it has read and asks macOS whether a file has changed. Median milliseconds until the last session had its answer, `9363474` → `10d22f1`, in a private project with 4,468 files and 56 MB of source text.

| Question | 1 session | 10 sessions | 30 sessions |
|---|---:|---:|---:|
| `jutils_understand`, another symbol | 112 → **41.6** | 791 → **370** | 5,608 → **1,985** |
| The same symbol after an edit | 101 → **34.8** | 764 → **309** | 6,864 → **2,264** |
| `jutils_search_many`, one word | 122 → **47.4** | 961 → **391** | 5,558 → **3,270** |
| The same word again | 109 → **42.3** | 1,182 → **407** | 7,707 → **2,958** |
| First question of a new session | 89.2 → 84.7, tie | 2,337 → 2,015 | not measured |
| Eight reads with `jutils_read` | 0.39 → 0.40, tie | 2.13 → 2.20, tie | 8.18 → 8.17, tie |

There were 15 rounds with 1 session, 7 with 10 and only 2 with 30 on December 31, 2026, and the new build won all but one of them in the first four rows. The first question had 5 and 3 rounds. That build kept up to 32 MiB of text per session, so in this project it read about 1,500 files again for each question. Memory went from 67 to 61 MB per session.

A session now keeps a 1,024th of the memory of the Mac, between 32 and 256 MiB. On this Mac with 512 GB the project fits, and only what has changed is read. `10d22f1` → this change, medians in milliseconds.

| Question | 1 session | 10 sessions | 30 sessions |
|---|---:|---:|---:|
| `jutils_understand`, another symbol | 60.4 → **19.5** | 423 → **95.9** | 1,171 → **319** |
| The same symbol after an edit | 47.4 → **7.3** | 407 → **79.4** | 1,200 → **299** |
| `jutils_search_many`, one word | 51.3 → **15.4** | 437 → **144** | 1,283 → **450** |

It was ahead in each of 15, 7 and 3 rounds. The first question of a new session and eight reads were ties. A session takes 86 MB here instead of 64. A Mac with 32 GB or less keeps the old limit.

### Long lists of files

`ls` with `-l`, `-t` or `-S` now asks macOS for the details of hundreds of plain files at once. Median milliseconds with the build just before this change → with it, next to macOS `ls`.

| Command | 1 agent | 10 agents | 30 agents |
|---|---:|---:|---:|
| `ls -la`, 1,200 files | 5.9 → 4.1, macOS 7.3 | 37.6 → 16.5, macOS 34.1 | 194 → 68.3, macOS 146 |
| `ls -t`, 1,200 files | 3.4 → 2.5, macOS 2.6 (tie) | 16.9 → 9.1, macOS 9.9 (tie) | 62.5 → 36.3, macOS 37.5 (tie) |
| `ls -la`, small folder | 2.8 → 2.6, macOS 2.6 (all tie) | 6.4 → 6.1, macOS 5.7 (all tie) | 22.1 → 21.2 (tie), macOS 17.2 (faster) |

The times are from the first of two runs, 61 rounds each with 1 agent and 41 with 10 and 30. The ties count the pairs of both runs.

### Read the first and last lines together

In `jutils_read`, send `[["head","-5","build.log"],["tail","-5","build.log"]]` as the `reads` array. With 30 persistent MCP clients reading one cached 4 MiB file, the median fell from **1.42 to 0.93 ms**. For the equivalent `-n 5` requests it fell from **2.11 to 0.95 ms**. On a 4 KiB file the short form improved, while `-n 5` was about even. [Reproduce the paired previews](../docs/guide.md#paired-head-and-tail).

### Read several sections from one log

Use `jutils sed -n '1,3p;20,22p' build.log` for two sections in one pass. Overlapping ranges repeat each matching line in file order. The reader checks through EOF before writing.

For nine lines spread across a cached 48 MiB file, one client took **8.23 ms** instead of 80.66 ms. With 30 clients the group took **28.52 ms** instead of 507.81 ms. The fastest rival, mawk, took 95.34 ms at 30 clients. Peak memory per process rose from 1.78 to 2.95 MiB on this file because the previous build used macOS sed. At 16 MiB it fell from **19.05 to 2.95 MiB**. macOS sed won at 4 KiB with 1 and 10 clients.

[Reproduce the range comparison](README.md#several-sections-of-a-log) on macOS. Medians cover 11 shuffled rounds per group on an Apple M3 Ultra.

With **cold input pages** on a shared 48 MiB file, 30 fresh CLI processes took **25.57 ms** with read-ahead, down from 166.39 ms without it. On the same input mawk took 100.63 ms and macOS sed took 1,436.08 ms. Cached CLI reads showed no consistent gain.

With **30 persistent MCP workers**, checking disk activity and requesting the next section earlier cut the median from 25.79 to **23.99 ms** on cold pages and from 21.77 to **20.57 ms** on cached pages compared with the timer in `da23185`. [Compare both runs and cache states](../docs/guide.md#cold-and-warm-range-reads).

### Count matches in large logs

On a cached 48 MiB log, `jutils rg -cF needle log` used **3.25 MiB** of peak memory per process, down from **51.34 MiB**. The reader works on complete lines in blocks. A long line crossing blocks needs extra space.

With one match every 64 lines, 30 clients finished in **25.02 ms**, down from 46.45 ms. GNU grep took 28.77 ms, ripgrep 38.73 ms and macOS grep 476.14 ms. For a single client JUtils’ parallel grep was faster, 5.10 ms against 8.64 ms for JUtils rg, with 10.44 MiB of peak memory. Small files showed no consistent gain.

[Reproduce the dense and sparse log runs](README.md#large-log-counts) on macOS. These medians cover 15 shuffled rounds per group on an Apple M3 Ultra.

### Count matching lines

In the earlier eabe87d build, `jutils rg -cF x log` counted 2,097,152 matching lines in **3.17 ms**, down from 16.99 ms. Peak memory fell from **41.30 to 7.30 MiB**. That build removed the list of match positions and could check eight bytes at a time for frequent single-byte literals.

This was a dense 4 MiB stress test. GNU grep took 22.62 ms, ripgrep 34.02 ms and macOS grep 93.53 ms. All three used less peak memory. On 4 KiB, macOS grep was slightly faster than JUtils rg for a single client. See [positive and inverted counts at 1, 10 and 30 clients](README.md#count-matching-lines) for 21 shuffled rounds on an Apple M3 Ultra with macOS 27.0.1.

### First five matches in one file

`jutils batch rg -nF needle log :: head -5` now saves only the matches needed for the preview. It still reads the file to check for binary data. Counts, folders and searches across multiple files keep their previous behavior.

On a cached 4 MiB text file where every line matched, one fresh client took **2.51 ms**, down from 5.10 ms. Median peak memory fell from **18.22 to 7.36 MiB**. The 4 KiB case showed no consistent gain.

With 30 clients the median fell from 13.31 to 10.17 ms. Direct macOS grep and ripgrep could stop at five matches on this input and finished in 8.88 and 8.90 ms. See [all three client counts and the commands](README.md#first-five-matches) for the 31 shuffled CLI rounds on an Apple M3 Ultra with macOS 27.0.1 and `en_US.UTF-8`.

### Last five matches in one file

Use `LC_ALL=C jutils batch rg -n 'error|warning' log :: tail -5`. To limit each hit to 200 bytes, add `:: cut -c1-200` before or after tail. In `jutils_read` or JCore send `["preview","rg","200","-n","tail","5","error|warning","log"]`. Choose 1 to 128 hits in file order. The reader checks through EOF and keeps a bounded set of matches.

On a warm 64 MiB log where every 64-byte line matched, a fresh process took **8.68 ms**, down from 1,178.01 ms. Peak memory fell from 156.44 to 3.38 MiB. The previous build passed all numbered hits to a pipeline. Ripgrep with GNU tail took 95.27 ms. On a 4 KiB file macOS awk won at 1.72 ms versus 2.34 ms for JUtils.

On a cold 4 MiB file with 512-byte lines, 30 readers clipping each hit finished in **12.42 ms**, down from 15.29 ms. With 30 warm MCP clients and a 128 KiB log, returning five hits took 1.40 ms and 476 bytes per client. Returning all 2,048 hits took 2.60 ms and 144,422 bytes. [Commands and paired results](README.md#last-matching-lines).

### Clip numbered hits while searching

Use `LC_ALL=C jutils batch rg -n 'error|warning' log :: cut -c1-200 :: head -5` to see up to 200 bytes from the first five hits. In `jutils_read` or JCore use `["preview","rg","200","-n","-m","5","error|warning","log"]`. The number and colon count toward the limit. Omit `"-m","5"` to get every hit. A split UTF-8 character can return `out_hex`.

On a warm 4 MiB log with matches on every line, one client took **2.60 ms**, down from 4.17 ms. Peak RSS fell from **17.20 to 3.27 MiB**. macOS awk exited after five hits in 1.76 ms. JUtils still checks through EOF. With 30 readers and the only five hits at the end of a cold file, JUtils took **10.74 ms**, down from 12.59 ms. The fastest external command was mawk at 11.60 ms.

For every numbered match on a 4 MiB multilingual log, keeping 200 characters in a UTF-8 locale took 4.37 ms, down from 11.48 ms. With 30 clients it took 13.73 ms, down from 26.88 ms. [Reproduce the CLI and MCP runs](README.md#clipping-numbered-hits).

### Grep previews in JBash

The embedded reader now checks the shell's output limit after each block of matches. For `grep -n entry log | head -5 | cut -c1-20` on a cached 8 MiB file with every line matching, ten shells running four previews each finished in **17.51 ms**, down from 35.14 ms. At 30 shells, median peak memory per shell fell from **44.42 to 6.62 MiB**. Sparse searches showed no consistent speedup.

[Reproduce the 22 shuffled pairs](https://github.com/JudeMurphy/JBash/blob/main/bench/results.md#previewing-frequent-grep-matches) on the paired shell and reader. The baseline used JUtils `fad4e47` and JBash `9f15e60`. This result covers the shell pipeline on an Apple M3 Ultra running macOS 27.0.1. The standalone CLI and MCP have separate output limits.

### Byte previews in MCP and the CLI

On a 4 MiB log with 32 KiB lines, `["preview","tail","5","200","log"]` returned **1,136 bytes** over MCP. Asking for all five lines returned 163,971 bytes. For 30 persistent clients, the previous full request took 2.855 ms, the new full request 2.770 ms and the shorter preview **1.351 ms**. These are medians over 51 shuffled rounds.

In the CLI, 30 fresh clients each requested four `tail -5 log :: cut -c1-200` previews in one `jutils batch` on a 4 MiB log with four equal lines. With identical output to `d8d9c93`, median time fell from 54.97 to **15.90 ms** starting cold and from 29.64 to **20.69 ms** with a warm file. The cold comparison reduced CPU time per client from 26.50 to 4.36 ms. Direct mawk was faster on single cold reads. [Reproduce the benchmarks and compare the alternatives](README.md#byte-previews-of-long-lines).

### Trimming long log lines

Thirty clients each ran `tail -5 log :: cut -c1-200` four times in one batch on a cached 4 MiB file with four long lines. The median time for the group fell from **265.19 to 34.77 ms** compared with `17c1c11`. Median peak memory per client fell from 14.48 to 13.61 MiB. At 1 and 10 clients, the group took 4.32 and 9.74 ms, down from 7.08 and 82.88 ms. On the 4 KiB control there was no consistent gain.

[Reproduce the comparison](columns.py) with `python3 bench/columns.py /path/to/old/jutils target/release/jutils --jutils --seed 381402` and seed `481402`. The 22 shuffled pairs ran on an Apple M3 Ultra with macOS 27.0.1 in the C locale. Each timed group starts fresh processes and includes the last exit. The benchmark checks every output, stderr and exit status.

## Rust and Blood

On 27 December 2026 we tested [Blood v0.0.25](https://github.com/anomalyco/blood/releases/tag/v0.0.25) on an Apple M3 Ultra running macOS 27.0.1. The Rust baseline and release used rustc 1.100.0. The Blood comparison used rustc 1.101.0 and JUtils at `35c6b6cf`.
The SHA-256 of `blood-0.0.25-macos-arm64.tar.gz` was `d480f13c805a11a829297fd5dcc9cb0cef71fbcbbacae87725dd3edaabdbe566`.

**Whole commands.** Median milliseconds including startup, 30 pairs per case. Differences under 5% count as ties. The three sizes are 1, 17 and 100 MiB, in that order.

|Command|Blood|JUtils before this change|
|---|---:|---:|
|Literal grep|5.14 / 6.86 / 11.70|4.68 / 6.18 / 9.86|
|Diff|4.82 / 8.75 / 29.73|4.69 / 7.49 / 23.02|
|Grep, 500 files each, one private project per run|16.62 / 15.62|16.60 / 15.54|
|`wc -lc`, 17 MiB|5.93|6.30|
|Sort, 1 MiB|5.33|5.16|
|Sed, 1 MiB|4.49|4.33|

Blood won the 17 MiB count. Rust won five cases and five tied. We excluded `wc -l` because spacing differed and larger sed runs because Blood stopped reading early and could miss a late error.

**Kernels.** Median milliseconds for 100 MiB of ASCII except the last row. Each cell gives Blood / Rust. The first pair uses matching loops. The second uses optimized Blood and the fastest Rust implementation we tested.

|Work|Same algorithm|Optimized|
|---|---:|---:|
|Literal search|52.72 / 52.00|12.29 / 2.47|
|Ignore ASCII case|60.38 / 54.06|13.95 / 10.18|
|Index newlines|30.40 / 30.43|12.18 / 12.42|
|Find JSON token starts|175.97 / 63.60|175.97 / 63.60|
|Match `*a?b*`|43.88 / 44.12|43.88 / 18.91|
|Check multibyte UTF-8|44.59 / 45.46|6.08 / 13.31|

Blood checked multibyte text faster, but the gain in real commands stayed below 5%. A checked three-byte call took 8–9 ns. The original linked probe, including thread and error checks, grew by 244 KB. The smaller call-only example here grew by 42 KB. The host could only cancel after a call returned. Given these results, Blood’s pre-alpha status and the static library’s requirement for Apple silicon and macOS 15 or later, JUtils stays in Rust. This decision applies to these workloads and this version.

**What changed in Rust.** Compared with `35c6b6cf`, `sort -u` in `C.UTF-8` took 11.8% less time on 56,000 paths and 9.1% less with 30 processes at once. Peak memory on a separate 600,000-row input fell from 87.6 to 62.2 MiB. On 100 MiB, `wc -lc` took 7.3% less time alone. At 30 processes we found no clear gain. Tiny inputs showed no measurable change. The Intel build compiled but we did not run it.

Run `python3 bench/release50.py` from a full clone on macOS with Python 3.10+, Cargo and the pinned Rust toolchain. It generates inputs and reports median paired changes over two sets of 30 pairs. For the optional comparison, add `--blood blood-0.0.25-macos-arm64.tar.gz source.tar.gz` using the release archive and the [tagged source](https://codeload.github.com/anomalyco/blood/tar.gz/refs/tags/v0.0.25). The script checks both hashes and runs Blood in a temporary folder without installing it. It omits the private project searches.

## Limits
- `search-many`, measured under “Search 4,096 files”, was close to ripgrep: 211 and 287 ms there, but it led in only 20 of 31 rounds, too few to count as faster by our rule. In an earlier run ripgrep had the lower median. ugrep 7.8.5 was faster than both in a separate run with such files (165 ms, `search-many` 210 ms). Since searches [take turns](#searching-whole-folders) `search-many` was ahead of both on a quiet Mac. It leaves out files that Git ignores. If you want every file, use `jutils grep -rnF`.
- Other tools are still faster at some jobs, such as GNU `cut` at a column of a large file (19 and 50 ms). With 30 agents macOS `diff` was faster at two files that differ (8.8 and 10.5 ms) and macOS `grep -C2` in four small files (8.8 and 11.7 ms). Alone JUtils was faster at both, 1.8 against 2.1 ms and 2.0 against 2.3 ms.
- `search-many` and `understand` stay in one Git repository. They leave out other repositories below the folder, and say so. `impact` only works in the repository you are in.
- macOS head reads the first line faster, by about 0.4 ms alone and 5 ms with 30 agents.
- For `git status` and `git diff --stat`, JUtils opens no private files or folders. Git handles these cases and may read them, but neither command prints file contents.
- Unsupported forms may call the system utility. A batch only reads: it takes `git status`, `diff`, `log`, `show` and `rev-parse`, but no scripts and no commands that write.
- In a batch, uncommitted changes inside a Git submodule are left out without a message. A changed file that needs a clean filter, such as Git LFS, is an error. Use plain Git for both.
- `jutils run` starts one program without a shell. For pipes, `&&` or variables, run a script.
- `jutils failures` can miss a crash message it does not know. The exit status of the test runner decides.
- `jutils edit` and `jutils replace` write files. Each old text must match exactly once. [Read the safety limits](../docs/guide.md#replace-exact-text-with-the-standalone-cli) before editing.
