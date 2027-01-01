# Larp 0.6.0 measurements

All numbers come from one computer on 1 January 2027: Ryzen 5 7500F, Windows 11, Balanced power plan, Defender active. Larp 0.6 used Zig 0.16.0 as its optimizer. The peers are Rust 1.101.0, Zig 0.17.1 and Blood 0.0.28. All programs and tasks were written for this project, and nobody outside it has reviewed the peer programs.

## Short answer

- Larp needed fewer cycles than every peer in 13 of 14 programs, often by a few percent only. In the remaining one Rust was 8% faster. Six programs have a Zig version.
- After an edit, the correct output is there in 0.05 ms from a server or 6 to 8 ms from a new process. Larp 0.5 needed 213 to 263 ms.
- A small model still solves tasks with fewer tokens in Rust and Zig than in Larp. Larp 0.6 is far ahead of 0.5 and Blood.
- The compiler grew from 0.95 to 1.48 MB and misses its size goal.

## Speed against Rust, Zig and Blood

Each cell is the median ratio of CPU cycles, peer divided by Larp, over 30 paired rounds, with a 95% bootstrap interval. Above 1 the peer needed more. Both sessions ran the same executables, pinned to one of four processors per round. Every output was checked. Empty cells have no peer program.

| Program | Rust, run 1 | Rust, run 2 | Zig, run 1 | Zig, run 2 | Blood, run 1 | Blood, run 2 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| steps | 1.41 (1.40 to 1.41) | 1.37 (1.31 to 1.42) |  |  | 1.41 (1.40 to 1.41) | 1.38 (1.32 to 1.41) |
| lines | 1.04 (1.03 to 1.05) | 1.06 (1.04 to 1.07) |  |  | 1.05 (1.04 to 1.08) | 1.07 (1.04 to 1.08) |
| sieve | 3.46 (3.27 to 3.63) | 2.14 (2.10 to 2.15) |  |  | 3.87 (3.11 to 3.99) | 2.60 (2.58 to 2.65) |
| sum | 0.92 (0.91 to 0.93) | 0.92 (0.89 to 0.92) |  |  | 1.00 (0.97 to 1.02) | 0.99 (0.98 to 1.00) |
| steps_fast | 1.61 (1.58 to 1.66) | 1.67 (1.59 to 1.68) | 1.59 (1.55 to 1.63) | 1.62 (1.55 to 1.64) | 1.62 (1.56 to 1.66) | 1.68 (1.58 to 1.69) |
| sieve_fast | 2.04 (2.01 to 2.08) | 2.04 (2.02 to 2.07) |  |  | 2.04 (1.98 to 2.06) | 2.03 (1.99 to 2.06) |
| sum_fast | 1.85 (1.79 to 1.93) | 1.83 (1.81 to 1.84) |  |  | 2.00 (1.97 to 2.12) | 1.96 (1.95 to 1.97) |
| lines_fast | 1.07 (1.05 to 1.08) | 1.06 (1.05 to 1.07) | 1.03 (1.01 to 1.04) | 1.02 (1.01 to 1.02) | 1.08 (1.06 to 1.10) | 1.07 (1.07 to 1.08) |
| steps_batch | 1.04 (1.04 to 1.05) | 1.04 (1.04 to 1.05) |  |  | 1.11 (1.10 to 1.12) | 1.10 (1.10 to 1.11) |
| sieve_words | 1.26 (1.24 to 1.28) | 1.22 (1.21 to 1.23) | 1.14 (1.11 to 1.19) | 1.11 (1.09 to 1.11) | 1.25 (1.24 to 1.27) | 1.23 (1.22 to 1.25) |
| sum_simd | 1.09 (1.08 to 1.10) | 1.09 (1.08 to 1.10) | 1.49 (1.48 to 1.51) | 1.48 (1.47 to 1.49) |  |  |
| sort | 1.09 (1.07 to 1.09) | 1.09 (1.08 to 1.12) | 3.17 (3.14 to 3.19) | 3.15 (3.11 to 3.18) | 8.14 (8.01 to 8.75) | 9.74 (9.61 to 9.94) |
| words | 1.81 (1.78 to 1.97) | 1.92 (1.82 to 2.03) | 1.04 (1.03 to 1.07) | 1.05 (1.02 to 1.14) | 1.93 (1.93 to 1.95) | 1.94 (1.90 to 2.01) |
| words_fast | 1.23 (1.14 to 1.39) | 1.20 (1.16 to 1.29) |  |  |  |  |

What the programs do, and why the gaps exist:

- `steps`, `lines`, `sieve` and `sum` are the plain versions. `sum` parses digits by hand, byte by byte. Here Rust wins.
- `steps_fast`, `sieve_fast`, `sum_fast` and `lines_fast` use a better algorithm or a larger buffer in all languages. `sum_fast` is `(print (sum (ints)))` in Larp and a hand-written parser of eight digits at a time in the others.
- `steps_batch`, `sieve_words` and `sum_simd` copy the algorithm that the Larp compiler chose by itself into the peers. With equal algorithms the distance to Rust shrinks to 4 to 26%.
- `sort` uses the sort function of each library. Larp's is a radix sort for numbers. The others accept any comparison.
- `words` counts words with the hash map of each library. Rust's default map resists chosen keys and the map in Larp does not, which explains part of the gap. `words_fast` is Rust with a hand-tuned table. Larp reserves a fixed number of entries, the peers grow.

| Program | Measure | Larp | Rust | Zig | Blood |
| --- | --- | ---: | ---: | ---: | ---: |
| `words`, 34 MB | Million cycles | 258 | 487 | 273 | 507 |
| | Wall ms | 73.5 | 135.5 | 77.9 | 141.2 |
| | Peak working set MiB | 4.9 | 71.1 | 39.0 | 71.7 |
| | Executable KB | 5.6 | 126.5 | 597.5 | 147.5 |
| | Source tokens | 89 | 125 | 230 | 249 |
| `sort`, 4 million | Million cycles | 191 | 207 | 604 | 1,584 |
| | Peak working set MiB | 19.2 | 19.7 | 19.5 | 51.7 |
| | Source tokens | 113 | 137 | 195 | 177 |
| `sum_fast`, 54 MB | Million cycles | 102 | 184 | | 201 |
| | Source tokens | 6 | 548 | | 584 |
| `steps` | Source tokens | 144 | 93 | | 153 |
| `sum` | Source tokens | 407 | 176 | | 219 |

Simple loops are shorter in Rust than in Larp. The Larp files of `steps` and `sum` include tests, which add to their count. See the [first session](windows-peers-0.6.json) and the [repeat](windows-peers-0.6-repeat.json).

Larp cannot do everything that the peers can. Programs with growing data, graphs of objects, recursion, packages or long-lived network services were not measured because Larp has no good answer for them.

## The edit loop

A threshold in a program that counts numbers changes in every round. Each executable then reads four numbers around the threshold, so stale output always fails. Medians of 30 rounds in milliseconds, from process start to exit:

| Operation | 0.5 | 0.6 | 0.5, pinned | 0.6, pinned |
| --- | ---: | ---: | ---: | ---: |
| `larp --version` | 6.5 | 6.5 | 5.7 | 5.9 |
| `check` | 6.8 | 6.5 | 5.8 | 6.0 |
| Edit, then `eval` | | 6.9 | | 6.2 |
| Edit, then `run` | 262.8 | 8.3 | 213.2 | 7.3 |
| Edit, then `build --backend fast` | | 11.6 | | 9.8 |
| Edit, then optimized `build` | 239.3 | 81.8 | 186.7 | 65.4 |
| Unchanged `build` | 14.1 | 13.3 | 9.9 | 8.5 |

`run` and `eval` produce no executable. Code from the fast backend needed 1.05 times the cycles of optimized code in `sort` and `lines_fast`, 1.2 times in `words`, 2.1 times in `steps` and `sieve_fast` and 2.7 times in `sum_fast`. A second copy of the 0.6 compiler differed from the first by up to 3% in these medians.

An open server answers a change of one function as follows. Times are the 95th percentile of 100 edits. Tokens use `o200k_base`.

| Functions in the program | 0.5 `patch` | 0.6 `apply` | 0.6 `apply` with a run |
| ---: | ---: | ---: | ---: |
| 1 | 0.029 ms, 215 tokens | 0.018 ms, 32 tokens | 0.051 ms, 45 tokens |
| 10 | 0.058 ms, 656 tokens | 0.035 ms, 29 tokens | 0.043 ms, 45 tokens |
| 100 | 0.48 ms, 5,067 tokens | 0.16 ms, 30 tokens | 0.29 ms, 47 tokens |
| 1,000 | 4.65 ms, 49,167 tokens | 1.79 ms, 30 tokens | 2.74 ms, 47 tokens |

An earlier trial on the same day measured 2.9 ms for `apply` at 1,000 functions. Checking a batch of 2,046 small programs takes 24% fewer cycles than in 0.5. See the [raw data](windows-edits.json).

## Can a model use it?

Claude Haiku 5.5 worked on [12 tasks](agents/tasks.py) twice per language. Two tasks have a second stage that changes the program, which makes 28 stages. The model saw the brief, one language card and its last error. It had one submission and up to four repairs. Hidden cases decided.

| Language | Accepted | First submission correct | Output tokens | Tokens per accepted stage |
| --- | ---: | ---: | ---: | ---: |
| Rust | 26 | 26 | 34,604 | 2,642 |
| Zig | 28 | 26 | 56,801 | 4,085 |
| Larp 0.6, second run | 27 | 23 | 78,216 | 6,490 |
| Larp 0.6, first run | 23 | 18 | 107,905 | 8,858 |
| Blood | 21 | 10 | 103,496 | 22,166 |
| Larp 0.5 | 26 | 7 | 431,276 | 38,375 |

The first run showed which errors the model makes. Language and messages were changed for these errors, and the second run used the same tasks. Its result is therefore optimistic. More changes followed, such as free order of definitions and branches that may end in `return`. Their effect has not been measured. A third run was stopped early and is not used. Larp loses most in tasks that need a stack or a grid, where the model thinks for a long time about a language it has never seen. One stage of the first run failed because of a locked file, and it counts as not accepted.

This is a pilot. Two samples, one model and tasks from the project itself do not support a general claim. [Raw data of run 1](agents/haiku-1.json), [run 2](agents/haiku-2-larp.json).

## Correctness

| Check | Result |
| --- | --- |
| Random programs against an [independent model](../tools/reference.py), evaluator and fast backend | 80,000 each, no difference in the final version |
| The same with optimized C, its size variant and its native variant | 300 each, no difference |
| Number formatting and parsing against Python | 339,289 cases, no difference |
| Edited executables, changed dependencies, 75 builds killed at random times | No stale or partial output. The next build removed all 24 leftovers |
| 163 seeded changes of behavior | `diff` found all. The tests that `gentests` writes caught 154 |

These checks found defects during development. The last one appeared shortly before the release: in 1 of 20,000 programs the fast backend overwrote a parameter if another one was read only by unreachable code. It is fixed and has its own test. The speed results above come from the build before this fix, which writes identical optimized executables. Rare defects of this kind can remain.

## Goals of the plan

| Goal | Result | |
| --- | --- | --- |
| No known semantic difference | None known | Reached |
| Edit to output in a server, 95th percentile ≤ 1 ms | 0.05 ms for the small program | Reached |
| Edit to output in a new process ≤ start + 3 ms | + 0.5 ms with `eval`, + 1.8 ms with `run` | Reached |
| Edited optimized build ≤ 70 ms | 65 ms pinned, 82 ms unpinned | Partly |
| Unchanged build ≤ start + 2 ms | + 2.6 ms pinned, + 6.8 ms unpinned | Missed |
| Reply to an edit ≤ 80 tokens | 29 to 47 | Reached |
| 1,000 functions, check after an edit ≤ 2 ms | 1.8 ms, 2.9 ms in an earlier trial | Borderline |
| 1.25 times the speed of plain peers in three families | Sieve, number streams and Collatz yes, line scanning 1.04 to 1.07 | Partly |
| At least 0.95 times with equal algorithms | 1.02 to 1.49 | Reached |
| 30% less memory than the best peer | `words` and `sieve` only | Partly |
| Compiler ≤ 1 MiB | 1,477,120 bytes, compact profile 1,258,496 | Missed |
| 90% of first submissions correct | 82% in the second pilot run | Missed |
| 25% fewer tokens per accepted task than the best peer | 2.5 times as many as Rust | Missed |

## Reproduce

```powershell
.\tools\build.ps1 -Test
python bench/race.py --rounds 30 --cpus 2 4 6 8 --output run1.json
python bench/peers.py run1.json
python bench/release06.py --output edits.json
python tools/fuzz.py --backend eval fast --count 20000
python tools/fuzz.py --backend cc size native --count 300
```

`race.py` expects the pinned compilers below `target/toolchains` or the paths in `BLOOD_EXE`, `ZIG_EXE` and `RUST_PEER_HOME`, and stops if a version differs. `bench/agents/run.py` repeats the pilot. It calls the `claude` command and spends tokens of its account.
