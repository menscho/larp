# Local native comparison

The built-in x64 generator ran against Rust 1.101.0, Zig 0.17.1 and Blood 0.0.28 on a shared Windows 11 computer with a Ryzen 5 7500F. The compiler reports 0.6.0. This is a local development build. The [0.6 release measurements](RELEASE06.md) used Clang.

Each cell gives the median of peer cycles divided by Larp cycles, paired by round. **Above 1 means Larp used fewer cycles.** The range in parentheses covers the middle 95% of 2,000 bootstrap medians from [peers.py](peers.py). A dash marks a missing peer implementation.

| Program | Rust | Zig | Blood |
| --- | ---: | ---: | ---: |
| steps | 1.87 (1.86 to 1.88) | — | 1.87 (1.86 to 1.87) |
| lines | 1.06 (1.04 to 1.07) | — | 1.07 (1.06 to 1.07) |
| sieve | 2.48 (2.44 to 2.50) | — | 3.02 (2.99 to 3.07) |
| sum | 1.27 (1.27 to 1.28) | — | 1.36 (1.35 to 1.36) |
| steps_fast | 1.68 (1.66 to 1.70) | 1.64 (1.63 to 1.66) | 1.69 (1.68 to 1.71) |
| sieve_fast | 2.24 (2.15 to 2.27) | — | 2.17 (2.16 to 2.23) |
| sum_fast | 1.96 (1.93 to 1.96) | — | 2.10 (2.07 to 2.12) |
| lines_fast | 1.06 (1.05 to 1.09) | 1.02 (1.01 to 1.05) | 1.09 (1.08 to 1.11) |
| steps_batch | 1.09 (1.08 to 1.10) | — | 1.14 (1.13 to 1.15) |
| sieve_words | 1.33 (1.29 to 1.36) | 1.20 (1.16 to 1.23) | 1.38 (1.33 to 1.40) |
| sum_simd | 1.13 (1.12 to 1.15) | 1.54 (1.52 to 1.55) | — |
| sort | 1.07 (1.07 to 1.08) | 3.11 (3.10 to 3.13) | 9.21 (9.00 to 9.67) |
| words | 2.05 (2.01 to 2.09) | 1.20 (1.18 to 1.22) | 2.06 (2.03 to 2.08) |
| words_fast | 1.40 (1.37 to 1.48) | — | — |
| ledger | 1.68 (1.67 to 1.71) | — | — |

**Larp used fewer cycles in every comparison of this table.** The closest are `lines_fast` against Zig and `lines` against Rust. That does not hold everywhere, see [the losses](#losses). Several variants reuse the same Larp source. Implementations differ in algorithms, memory layout and libraries. These project-maintained comparisons cannot establish a general speed advantage.

The [ledger](held/ledger.larp) reads a million purchases and refunds, totals cents by merchant and prints the leader. A Python Counter grades both programs. Additional cases check negative balances, repeated keys, ties resolved by first appearance and a missing final newline. The [Rust peer](peers/ledger.rs) uses a buffered line reader and HashMap. Larp uses a fixed dictionary and an array. Larp used 109.1 million median cycles against Rust's 184.8 million. Median peak working sets were 3,672 and 4,952 KiB. Executables were 6,144 and 129,536 bytes.

Each workload ran once to warm up and 30 times for measurement per language. The harness rotates the processor and starting language, checks the output and records cycle counts and executable hashes. The local run used the internal drive and built every program anew. The intervals describe variation within this run. Other machines and workloads can change the result.

To reproduce, use the pinned toolchains in [race.py](race.py) and copy the release compiler to the project root.

```powershell
python bench/race.py --langs larp rust zig blood --rounds 30 --cpus 2 4 6 8 --output target/current.json
python bench/peers.py target/current.json
```

## Losses

**The functions of `math` take about twice the cycles of Rust's or more.** Larp rounds every result correctly. Rust calls the C library of Windows, which does not. These are cycles per call in a loop over a million arguments, the lowest of 11 runs, with the loop included.

| Function | Larp | Rust | Larp / Rust |
| --- | ---: | ---: | ---: |
| exp | 36 | 22 | 1.6 |
| log | 43 | 23 | 1.8 |
| pow | 96 | 48 | 2.0 |
| sin | 54 | 25 | 2.1 |
| atan2 | 91 | 32 | 2.9 |

**Programs that models wrote in the plain form are often slower than those they wrote in Rust.** Each task has three answers per language from the pilot, here with larger inputs and without the start of the process. The numbers are Larp cycles divided by the median of the Rust answers, so above 1 is a loss.

| Task | Answers for Larp | Answers for Python |
| --- | ---: | ---: |
| ant | 0.99 to 1.28 | 1.02 to 1.04 |
| primes | 0.99 to 1.22 | 1.41 to 1.67 |
| coins | 1.20 to 1.58 | 3.47 to 3.93 |
| queens | 2.45 to 3.59 | 1.41 to 1.51 |
| climb | 2.09 to 3.78 | 5.94 to 6.99 |
| orders | 10 to 95 | 52 to 54 |

Algorithms explain most of `orders` and `queens`. For `orders` the Rust answers step from one permutation to the next in place, while the Larp answers build a set of texts and sort it. Nothing in the compiler turns one into the other.

## Replay of the second pilot

Run `python bench/agents/replay.py` to grade the first answer saved for each of the 28 stages in [the second pilot](agents/haiku-2-larp.json). It runs them through the current evaluator, including the additional mixed median cases. **26 of 28 passed** here. The original run recorded 23 first attempts accepted. Three formerly rejected sources now pass. One answer still misses the first empty line and another has an unmatched parenthesis. This replay measures compatibility with old answers. It cannot measure the token cost or repair rate of a new run.

## Model comparison prepared for later

The [extended suite](agents/extended.py) has 60 new tasks across sequences, text, words, intervals, grids and stateful operations. Six tasks include a follow-up edit. The 66 stages have 132 public examples and 440 hidden cases. Each stage also has a hand-calculated check of its first example. Every hidden set requires more than one distinct answer. Tasks within each family share input fixtures. Hidden means withheld from prompts. The suite itself is public and the graders are maintained in this repository.

These commands run offline and require no model account.

```powershell
python bench/agents/tasks.py
python bench/agents/matrix.py --models haiku sonnet --langs larp rust zig --samples 2
```

Use `--card short` for the [compact prompt](agents/short.md) or keep the default full language card. Compare the variants in separate output directories and retain the card choice with each result. A shorter prompt reduces input bytes. Its effect on repairs and total tokens is unmeasured.

The second command validates the suite and counts 792 planned stages before repairs. **No fresh model scores have been collected.** The original pilot used repeated values in two median inputs because it reset the random generator for every number. The new pilot keeps those inputs and adds two mixed samples. Historical scores used the original inputs.

For a future approved run, the matrix accepts model identifiers from the Claude CLI. Adding `--execute` sends prompts, consumes account credits and runs returned programs locally. Use an isolated Windows machine with the toolchains installed and a fresh output directory. Review the budget first. Each stage allows up to four repairs. Only compiler failures and public example failures are shown to the model. A failed stage skips its follow-up.

The per-model files and combined summary under `target/agent-matrix` report first builds, first correct answers, accepted stages, successful repairs, attempts, input and output tokens including cached input, tokens per accepted stage, reported spend, errors and skipped stages. A timeout preserves earlier grades and token counts from completed responses. Compare accepted counts and errors alongside token use. Network failures and retries can make the reported spend incomplete.
