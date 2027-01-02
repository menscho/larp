# Local native comparison

The built-in x64 generator ran against Rust 1.101.0, Zig 0.17.1 and Blood 0.0.28 on a shared Windows 11 computer with a Ryzen 5 7500F. The compiler reports 0.6.0. This is a local development build. The [0.6 release measurements](RELEASE06.md) used Clang.

Each cell gives the median of peer cycles divided by Larp cycles, paired by round. **Above 1 means Larp used fewer cycles.** The range in parentheses covers the middle 95% of 2,000 bootstrap medians from [peers.py](peers.py). A dash marks a missing peer implementation.

| Program | Rust | Zig | Blood |
| --- | ---: | ---: | ---: |
| steps | 1.84 (1.82 to 1.85) | — | 1.83 (1.83 to 1.85) |
| lines | 1.06 (1.04 to 1.08) | — | 1.06 (1.05 to 1.07) |
| sieve | 3.75 (3.70 to 3.85) | — | 4.32 (4.24 to 4.40) |
| sum | 0.85 (0.82 to 0.87) | — | 0.90 (0.88 to 0.93) |
| steps_fast | 1.27 (1.24 to 1.30) | 1.24 (1.19 to 1.28) | 1.28 (1.24 to 1.32) |
| sieve_fast | 2.24 (2.15 to 2.35) | — | 2.29 (2.21 to 2.34) |
| sum_fast | 1.99 (1.97 to 2.00) | — | 2.13 (2.04 to 2.14) |
| lines_fast | 1.06 (1.03 to 1.08) | 1.02 (0.98 to 1.03) | 1.04 (1.02 to 1.07) |
| steps_batch | 1.01 (0.98 to 1.03) | — | 1.09 (1.07 to 1.12) |
| sieve_words | 1.32 (1.27 to 1.36) | 1.15 (1.09 to 1.21) | 1.34 (1.26 to 1.39) |
| sum_simd | 1.13 (1.10 to 1.16) | 1.48 (1.43 to 1.52) | — |
| sort | 1.06 (1.02 to 1.09) | 2.95 (2.85 to 3.05) | 10.73 (10.17 to 11.18) |
| words | 2.20 (2.11 to 2.28) | 1.30 (1.24 to 1.34) | 2.03 (2.00 to 2.14) |
| words_fast | 1.45 (1.39 to 1.47) | — | — |
| ledger | 0.76 (0.75 to 0.79) | — | — |

**Larp loses on the handwritten digit parser against Rust and Blood, and on the ledger against Rust.** The intervals include a tie for `steps_batch` against Rust and `lines_fast` against Zig. Several variants reuse the same Larp source. Implementations differ in algorithms, memory layout and libraries. These project-maintained comparisons cannot establish a general speed advantage.

The [ledger](held/ledger.larp) reads a million purchases and refunds, totals cents by merchant and prints the leader. A Python Counter grades both programs. Additional cases check negative balances, repeated keys, ties resolved by first appearance and a missing final newline. The [Rust peer](peers/ledger.rs) uses a buffered line reader and HashMap. Larp uses a fixed dictionary and an array. Larp used 280.2 million median cycles against Rust's 211.1 million. Median peak working sets were 3,668 and 4,948 KiB. Executables were 8,192 and 129,536 bytes.

Each workload ran once to warm up and 30 times for measurement per language. The harness rotates the processor and starting language, checks the output and records cycle counts and executable hashes. The local run used the internal drive, reused the previously built Rust executables after verifying their hashes, rebuilt all Larp programs byte for byte with the packaged compiler and checked every measured binary against the recorded hash. The intervals describe variation within this run. Other machines and workloads can change the result.

To reproduce, use the pinned toolchains in [race.py](race.py) and copy the release compiler to the project root.

```powershell
python bench/race.py --langs larp rust zig blood --rounds 30 --cpus 2 4 6 8 --output target/current.json
python bench/peers.py target/current.json
```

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
