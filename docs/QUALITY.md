# Larp release goals

The primary question is how often an agent can deliver and maintain a correct program within a fixed budget. Count failed attempts, skipped edits, input and output tokens including cached input, and external tool failures. Report results per model, platform and task family. The targets below are proposed release criteria. An unmeasured result stays open.

| Area | Acceptance criteria | How to check |
| --- | --- | --- |
| Correctness | No known mismatches in output, exit code, preceding output or trap location. Every fixed defect has a regression test. | Run the release suite, differential tests on at least 5,000 new programs and 20,000 mutations. Repeat on supported hosts in CI. |
| Agent results | At least 95% correct first answers, at least as many accepted stages as the best peer, and 25% fewer total tokens per accepted stage. | Freeze tasks before tuning. Use at least two models, two samples each and unpublished follow-up tasks from outside the project. Compare whole programs and incremental edits separately with equivalent tools and budgets. |
| Editing | An unsuccessful request preserves source, revision, limits and retry behavior. An agent can check several examples and change part of a script in one round trip. | Exercise failed edits, malformed requests, byte-exact output and stale revisions in the real server. Track request and reply sizes separately from model tokens. |
| Compiler | No wrong results. Keep the 0.6 goal of 1 MiB for the small compiler. Keep p95 edit and check under 2 ms on 1,000 functions on the reference host. | Compare release builds from the same commit, publish binary sizes and paired measurements. Report regressions including programs that lose. |
| Native performance | On previously unseen programs use at most 1.05 times Clang's cycles by geometric mean. Investigate every loss above 1.25. | Preserve the existing suites. Add separately maintained workloads with equivalent algorithms, memory policies and validation. Alternate runs on the same core. |
| Portability | The portable library has identical behavior across supported targets. Document all OS-specific services. | Test valid and malformed input in the evaluator, native builds and WASI. Run native target binaries on matching hosts. Cross-compiling alone is insufficient. |
| Production use | Protect source during failed repairs. Ship reproducible packages, a versioned compatibility contract and migration tests. | Test multi-file changes, pinned dependencies, upgrades, interrupted builds and a clean installation outside the checkout. Publish a support matrix and outstanding defects. |

## Work on the quality branch

The starting point is [5a870fb](https://github.com/menscho/larp/commit/5a870fb88c29995b01b1fa9d419b22b3c4aeb5b5). Its [CI run](https://github.com/menscho/larp/actions/runs/53325609686) passed Windows x64, Linux x64 and ARM64, and macOS ARM64. The historical measurements below predate that run.

| Priority | Deliverable | Evidence needed |
| --- | --- | --- |
| 1. Agent efficiency (40%) | Let an agent locate an unfamiliar expression, inspect limited context and change just one occurrence. Keep diagnostics accurate on the open document. | Check repeated and overlapping matches, Unicode, stale revisions, retries and failed examples. Count discovery and verification along with the edit. |
| 2. Compiler engineering (30%) | Remove the Windows startup warning at its source. Reduce embedded data while retaining every backend. Inspect the remaining native losses. | Compare both profiles with the starting binaries. Verify runtime bytes, imports, generated programs, trap locations and paired cycles. |
| 3. Design and tooling (20%) | Document a complete editing session and make the evaluation harness report missing usage accurately. | Exercise the documented protocol and grader offline, including failures before and after a successful stage. |
| 4. Production readiness (10%) | Exercise a complete application against an independent oracle. Verify clean builds, upgrades, packaging and cross-platform behavior. | Preserve source and earlier output on failure. Run release tests, fuzzing, mutations, fixture checks and CI on the branch. |

For the final assessment, freeze the compiler and evaluation harness before measuring new model answers. Keep independent tasks out of the tuning loop. Report results against each target above, including misses. A fixed trace, a replay or a cross-build cannot substitute for a fresh model answer, an independent workload or a native run.

## Original order of work

1. Reproduce editing and repair failures and preserve them in tests. Preserve failed operations as observable failures.
2. Reduce the amount of source an agent must repeat. Verify examples in one bounded evaluator batch before accepting a change.
3. Exercise the portable library on a real data interchange format, including malformed input and a round trip against an independent reader.
4. Measure edits locally with fixed answers and verify that the hidden grader remains independent. Then run the paid model comparison in an isolated environment with an agreed spending limit.
5. Prioritize remaining work by failed cases and measured costs. Recheck new workloads after freezing the release. Do not reuse the development suite as a held-out result.

The [native comparison](../bench/CURRENT.md), [0.6 measurements](../bench/RELEASE06.md) and [code generation study](../bench/held.md) give the baselines. The [platform plan](PLAN-0.7.md) tracks the longer-term application and library work.

## Status of the quality branch

Measured on Windows x64 on 2 January 2027, after objects with shared fields, lists of objects and read-only borrows joined the branch. The targets are those of the table at the top.

| Area | State | Evidence and misses |
| --- | --- | --- |
| Correctness | Met | 278 release tests passed. 5,000 generated programs agreed in the model, the evaluator and native code with seed 55120943, including 1,563 traps. 20,000 mutations with seed 6620115 gave no disagreement, 2,259 ran to an equal result and 12 more were declined by the model. The first CI run then found that the evaluator kept the scratch of `for_u64` empty, where native code stores the input. That is fixed, has a test, and the generator of random programs now covers it. |
| Agent results | Open | No new model answers were paid for. The replay of old answers passes 26 of 28 at first and 27 after automatic repair, which says nothing about new tasks. |
| Editing | Met for the fixed tasks | The [guide](guide.md#a-complete-session) has a session with a failed example, a typo and a stale revision, and a test compares every reply. Both edit methods pass 5 of 5 tasks with 9,120 and 1,058 request bytes. |
| Compiler | Size missed | The small build has 1,521,152 bytes, 472,576 over 1 MiB. The normal one has 1,872,384. The p95 latency was 1.366 ms for a function, 1.313 ms for text and 1.500 ms for text with examples, under the 2 ms limit. |
| Native code | Open | Cycles against Clang over seven rounds have a geometric mean of 0.930 on the 21 original programs and 0.872 on the 20 under `bench/held`. The worst ratios are `chacha` at 1.15, `fannkuch` at 1.12 and `moving` at 1.09. Both suites were used for tuning. An independent one is missing. |
| Portability | Met in CI | The [CI run](https://github.com/menscho/larp/actions/runs/53352687348) passed on Windows x64, Linux x64, Linux ARM64 and macOS ARM64. WASI passed locally. |
| Production use | Partly met | The CSV report matches Python on 504 records, and 73 sources from releases 0.4 to 0.6 still check and keep their output, also with the small build. No new package was built. |

Of the milestones above, the harness still counts an answer without usage as an error instead of a missing value. `heapsort` measured 0.94 here after 1.31 to 2.51 in the runs below. Nothing in this work aimed at it, so treat its ratio as unstable.

Objects cost fewer cycles than in the first compiler that had shared fields, as the median of 15 paired rounds of [this benchmark](../bench/objects.py): 2.50 times fewer for borrowing a struct, 1.56 for a parent with a shared child, 1.22 for a local box and 1.09 for a handle that escapes.

## Verification on 2 January 2027

A later build on the same day includes small x64 copies, literal comparisons, quotient reuse and more precise object storage accounting. The earlier measurements below remain as a baseline.

- Release tests passed on Windows x64 (249) and Linux x64 under WSL (222). Release Clippy passed on both. All nine embedded runtime files matched a fresh build. Native macOS and ARM results are still open.
- All 5,000 generated programs agreed across the reference, evaluator and native backend with seed 861904507, including 1,495 traps. Of 20,000 mutations with seed 246096351, 17,403 were rejected, 274 hit the fuel limit, 14 hit the output limit and 49 were declined. The evaluator and native code agreed on all 2,260 remaining cases, including 10 the model declined.
- The release compiler was 1,878,528 bytes. The small build was 1,537,024 bytes, 488,448 bytes over the 1 MiB target. Both profiles passed the historical source and output fixtures.
- With 20 warmups and 100 edits on 1,000 functions, p95 was 1.508 ms for function replacement, 1.510 ms for text replacement and 1.505 ms for text replacement with examples. The replay still passed 26 of 28 first attempts and 27 after automatic repair.
- In seven paired rounds the geometric mean of Larp cycles divided by Clang cycles was 1.0194 on the original 21 programs and 0.9512 on the 20 previously tuned programs under `bench/held`. Larp used more cycles on 13 and 12 programs respectively, with one rounded tie in the first suite.
- Four losses exceeded 1.25 in those runs. A separate 21-round repeat gave the following ratios. The large change on `heapsort` warrants an isolated rerun before attributing the difference to code generation.

| Program | Seven rounds | Repeat, 21 rounds |
| --- | ---: | ---: |
| `heapsort` | 2.510 | 1.313 |
| `chacha` | 1.322 | 1.317 |
| `moving` | 1.378 | 1.110 |
| `ranges` | 1.340 | 1.037 |

## Earlier results on 2 January 2027

These are Windows x64 development measurements from a shared machine. The compiler still reports 0.6.0. The historical release archives predate these changes.

### Agent workflow

Both editing methods passed all five [fixed tasks](../bench/agents/edits.py). The totals below cover one submission per task. The prompt includes the original source, instructions and public examples. The text counts use `o200k_base` on the prompt and fenced answer. Request and reply bytes measure the server exchange separately.

| Method | Prompt tokens | Answer tokens | Total | Request bytes | Reply bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Full source | 3,075 | 2,776 | 5,851 | 9,120 | 465 |
| Replacements | 3,170 | 177 | 3,347 | 1,058 | 498 |

This saves 42.8% of the fixed text. Replacements increase the instruction and reply sizes. A model can also choose a wrong or ambiguous match. The [second pilot replay](../bench/agents/replay.py) passed 26 of 28 first answers. With one automatic repair pass on each original answer, 27 passed. The compiler removed an extra parenthesis in one answer. A different program still gives the wrong index for an empty first line. All these inputs are public. Fresh model results, retries and a comparison with peer languages remain open.

Three runs of [the latency test](../bench/agents/latency.py) used 20 warmups and 100 measured edits each. The 95th percentiles in milliseconds were 2.212, 2.575 and 1.387 for replacing a function, 2.303, 1.572 and 1.439 for changing text, and 1.998, 1.533 and 1.400 for changing text with two examples. The 2 ms target was missed in three of nine runs. A development baseline before reuse of the checked bodies gave 2.550, 2.235 and 2.043 for the same two-example requests. Machine load varied between runs.

### Correctness and delivery

- All 247 release tests passed. Formatting and release Clippy checks passed. The Windows linker reports LNK4210 for the custom release entry point. The debug build uses normal CRT startup.
- With seed 1295337027 all 5,000 generated programs agreed across the reference, evaluator and native backend. This includes 1,464 traps. Of 20,000 mutations with seed 160419916, 17,415 were rejected, 265 hit the fuel limit, 12 hit the output limit and 37 were declined. The evaluator and native code agreed on the remaining 2,271, including 11 that the model declined.
- The behavior comparison found all 163 observable changes in its mutation suite. Generated tests caught 154. The interrupted-build test ran 20 forced stops plus competing writers. The next build cleaned up one leftover file.
- The CSV round trip checked 504 records in two quoting modes against Python. The cross-target suite ran Linux x64 and WASI binaries, including malformed CSV and retained output. Native ARM and macOS results remain open.
- Both compiler profiles checked 73 historical examples across releases 0.4 through 0.6 and passed five output fixtures per release. The normal compiler is 1,868,800 bytes. The optional small build is 1,528,832 bytes, still 480,256 bytes over its goal.

### Native performance

Short field scans now merge the separator masks from two overlapping eight-byte reads. In a separate 21-round comparison the median ratio of new to old cycles on `ledger` was 0.729. Separating the x64 vector constants increased the compiler by 8,704 bytes and reduced the Windows `words` program from 8,192 to 6,144 bytes. All 117 PE checks passed.

On the 20 programs under `bench/held`, the seven-round geometric mean of Larp cycles divided by Clang cycles was 0.9119. Seven ratios were below 1. The other thirteen were above 1, including `ledger` at 1.033, `moving` at 1.106 and `factors` at 1.117. Earlier tuning used these same programs. An independently maintained suite is still needed for the native performance criterion.

On the original 21 programs the seven-round geometric mean was 0.9732. The largest loss was `heapsort` at 1.773. The generated sink loop uses conditional moves to select a child but still checks both the child and parent indices against the array length. The next experiment is to prove which guards are redundant and compare cycles while preserving trap positions for invalid inputs. The assembly alone does not establish how much those checks cost.

See [benchmark commands](../bench/README.md#editing-existing-programs) and [archive compatibility](guide.md#compatibility) for the measurement procedures.
