# Make Larp the easiest language for agents to get right, and exceptionally fast to build and run

Act as Larp's lead language designer, compiler engineer, performance engineer and developer-tools researcher. Write a decision-ready engineering plan for this repository. The reader should be able to give the first three work items to coding agents immediately.

**Plan only.** Inspect the checkout and existing results. Use read-only checks where helpful. Leave source, packages, caches and user data alone. Describe experiments, commands and code changes for a future implementation phase. Label evidence as measured, derived, proposed or unknown. Never report a target as a result.

## What winning means

Optimize the whole journey from a task description to a correct, tested, maintainable native program. Also make that program fast and small on real inputs. An agent should be able to discover the right operation, write one obvious solution, repair a precise error, change a function safely and see the cost of the result.

Set separate goals against today's Larp and the best eligible Rust, Blood and Zig implementation **for each workload and metric**. Include C, C++, Go or another relevant specialist where it would raise the bar. Name the most likely losses and the experiment that would change your mind. Show tradeoffs openly. A faster wrong answer fails immediately.

Use these as **stretch hypotheses**. Recalibrate them from baseline distributions, explaining each change before looking at candidate results.

| Outcome | Proposed bar | Guardrail |
| --- | --- | --- |
| Agents solve more tasks | At least 90% correct on the first submitted solution in the core suite, plus a lead over the strongest peer | Held-out behavior and resource tests must pass. Report hard tasks and later maintenance separately |
| Agents spend less | 40% fewer total model tokens and 2x as many accepted tasks per hour as the best peer on the same suite | Include failed attempts, documentation, tool traffic and repairs. Preserve quality |
| Edits feel immediate | On a pinned reference machine, median unchanged CLI build under 5 ms, edited stdin counter under 25 ms and warm one-function validation p95 under 1 ms | Verify the new behavior. Report fresh-process and persistent modes separately |
| Programs run faster | Aim for 2x throughput over the fastest peer in three preselected families at matched resource limits | Compare latency, CPU per unit of work and every loss across the whole suite |
| Programs and tools stay small | Target 30% less peak memory on selected data workloads, smaller shipped artifacts than peers, and a compact Windows CLI below 600 KiB | Report executable, runtime dependencies, complete install, caches and speed cost separately |
| Optimizations stay trustworthy | Zero known semantic differences on the release suite, deterministic diagnostics, bounded cache growth and recovery from interrupted builds | Any wrong result, bad reuse, crash or unapproved compatibility break blocks that change |

Specify baseline, denominator, unit, machine, noise floor, acceptable regression and rollback trigger for every gate. Avoid a single weighted score. Identify which targets can be achieved together and when speed, size or minimal memory warrant separate profiles.

## Ground the plan in this checkout

1. Confirm the revision or a reproducible snapshot identifier, source version, installed CLI version, host, backend and toolchains. Flag any mismatch. Read `README.md`, `docs/language.md`, `docs/guide05.md`, `docs/spec.json`, `examples/`, `tests/cli.rs` and `tests/roadmap.rs`. Trace one source edit from `src/agent.rs` through checking, lowering, building and running. Cite files and symbols.
2. Audit `bench/RELEASE05.md`, `bench/release05.py`, its raw runs, `bench/agent_check.py`, `bench/EFFICIENCY.md`, `bench/race.py` and `bench/peers/`. The 0.5 report compares two Larp releases on one Windows x64 machine. The older peer results need a fresh run. Distinguish a Zig program from Larp compiling generated C through Zig.
3. Treat these historical 0.5 medians as leads. An unchanged build took 11.36 ms, a changed constant program 11.25 ms, and an edited stdin counter 188.62 ms. A batch of 2,046 validations took 22.95 ms. That batch measures checker throughput. How often an agent solves the task remains open.
4. Verify current competitors using primary documentation, release tags and buildable source. Link dated sources, pin exact revisions, confirm which Blood project the existing suite uses and record missing platforms or capabilities as gaps. Distinguish observed behavior, documentation and hypotheses. If tools or data are unavailable, specify the smallest reproducible way to obtain them.
5. For Rust, Blood and Zig, find one design that makes a hard task easier, one that buys performance and one tradeoff a Larp user could avoid. Show the same task in each language where supported. Explain what to adopt, simplify or decline. Propose two original Larp designs that exploit its prefix syntax, checked effects or known storage bounds. Compare each with a smaller change to existing tooling.

### First experiment to design

The historical stream benchmark changes a threshold yet tests with `2 40000`, yielding the same answer across the recorded edits. A stale executable could pass that check. Design a stronger test before optimizing the build.

```larp
(print (count x (ints) (>= x 200)))
```

Change 200 to 201 and back at the same output path. With stdin `199 200 200 201` the outputs must be 3, 1, 3, each followed by LF. Check each against a fresh build and an independent count. Also vary the input near every generated threshold, force a no-change rebuild and invalidate one dependency at a time. Time compilation separately from verification. Attribute time to startup, parsing, checking, lowering, tool launch, object generation, linking, hashing and disk I/O. Use the profile to decide what to optimize first.

## Measure how agents actually program

- Design a pilot of 12 tasks and a held-out suite of at least 60 independent tasks. Balance new programs, debugging, local edits, cross-module refactors, API discovery and optimization under budgets. Include tiny snippets and unfamiliar multi-file applications. Keep prompt families separated across development and evaluation.
- Give concrete task briefs with public examples, private edge cases, an independent oracle and an acceptance rule. Include a streaming counter with arbitrary read splits, a checked average with zero samples, a UTF-8 diagnostic repair, a library signature change with dependent callers, a bounded JSON transform and a responsive UI with a cancellable job. Label any required new capabilities. Separate shared tasks from platform-specific challenges.
- Compare identical model versions, tokenizers, sampling settings, budgets, hardware, tool permissions and starting information. Pair runs by task, model and seed where supported. Try at least two model families when available. Run both a minimal-context track and a normal tooling track. Measure what prior familiarity and extra examples change.
- Freeze the first complete submission before compiler or test feedback and score it against hidden behavior, regression and resource tests. Then allow a fixed repair budget. Measure compile success, first-pass correctness, eventual correctness and success on a follow-up change separately. Track regressions, hallucinated APIs, unnecessary edits, tool calls, time to acceptance and the distribution of failures.
- Divide all input, output and tool-context tokens across **all** attempts by total accepted tasks. Show raw counts, cached-token costs and wall time. Count a zero-success cohort as a failure. Keep Larp lexical token counts separate. Blind the evaluator to the proposed optimization where possible. Keep private tests out of agent context and reject hardcoded answers.
- Run controlled comparisons that change one feature at a time. Test compact operation lookup, typed completions, grammar-constrained generation, canonical formatting, minimal examples, structured fixes and function patches against today's workflow. Quantify which feature prevents which real failure. Prefer fewer concepts and local reasoning over extra syntax that saves a few characters.

## Design a fair performance comparison

Choose workloads before collecting candidate results. Include the current sieve, decimal sum, Collatz and LF scans, then add structured parsing, branch-heavy transforms, hash-table or graph work, many small modules, a real file-processing CLI, a long-lived service and a native desktop app. Cover tiny, cache-sized, memory-bound and streaming inputs. Vary selectivity, entropy and error rates. Define a useful unit such as records per second, cycles per byte or time per accepted edit.

1. For each peer supply an idiomatic version and a comparably tuned version. Match algorithms in one track and allow the best valid algorithm in a separate track. Equalize input, output, error semantics, overflow, safety guarantees, target ISA, thread and memory budgets. Disclose unsafe code, dependencies, linking, allocator, vectorization, profile-guided optimization and build flags. Compare portable, host-tuned, speed and size configurations separately. Attribute compile-time precomputation and library work.
2. Check outputs, side effects, resource bounds and failures before accepting timings. Include unseen runtime inputs. Prevent dead-code removal and benchmark-specific shortcuts. A missing feature gets a capability entry and no speed ratio. Publish the entire coverage denominator.
3. Alternate or randomize paired runs on the same machine. Record CPU, OS, power policy, core affinity, cache state, warmups, raw samples, seeds and reproduction commands. Start with a noise pilot. Size the study for the smallest effect worth shipping. Repeat across sessions and a second CPU where possible. Report paired ratios, uncertainty intervals, medians and tail latency only where sample counts support it. Use tasks as the sampling unit for agent comparisons. Declare uncertain outcomes inconclusive.
4. Separate clean installs, cold builds, warm builds, no-op rebuilds, one-body changes, signature edits, dependency edits, check-only, test and edit-to-first-correct-output. Count CPU and peak memory across the compiler, linker and child processes. Measure startup separately from steady-state work. Include blocked I/O, allocation counts, page faults and energy only where reliable instrumentation exists.
5. Break down planned buffer bytes, actual peak working set, private committed memory, executable sections, stripped size, debug symbols, dynamic dependencies, full toolchain footprint, temporary writes, retained caches and cleanup after 1,000 edits. Account for shared Zig caches. A static buffer limit covers only part of process memory.
6. For UI workloads include first useful frame, idle CPU and wakeups over minutes, input-to-paint p95, resize or high-DPI behavior, long jobs, cancellation, accessibility and leaked resources after repeated open/close cycles.

## Investigate designs in priority order

Treat each idea as a candidate. For each, connect a measured bottleneck or agent error to a mechanism, a cheaper alternative, a counterexample, expected costs, an experiment and a reason to stop.

- **Agent interface and language.** Evaluate generating docs, examples, grammar, completions and diagnostic schemas from one versioned operation contract. Try a compact query for valid operations at a cursor with types, effects and storage remaining. Show a realistic before/after Larp program and JSON Lines exchange. Include exact UTF-8 byte spans, expected and actual types, one minimal edit, revision checks, atomic multi-function updates, rollback, idempotent retries and full revalidation. A compiling fix can still change intent. Test behavior. Explore how to turn `gentests` completion probes into assertions using independent examples or invariants. Measure ambiguity before expanding inference or adding generics, pattern matching or new aliases.
- **Fast edits.** Trace `src/agent.rs`, `src/program.rs`, `src/modules.rs`, `src/driver.rs` and `src/build_cache.rs`. Compare persistent checking, dependency-aware invalidation, prebuilt runtime objects, incremental code generation and linking, and expanding `src/direct.rs` beyond closed programs. Price cold startup, background RAM, idle CPU, cache bytes and correctness complexity. Include a bounded, disposable cache and a reliable fresh-build path.
- **Automatic optimization.** Inspect `src/constant.rs`, `src/lower/`, `src/storage.rs` and the C runtime. Determine whether shared typed intermediate representation would remove duplicate semantics. Evaluate range and alias analysis, check elimination with proofs, loop fusion, storage reuse, safe narrowing, copy removal, vector dispatch, batched I/O and workload-aware parallelism. Preserve observable evaluation order and the first trap. Give each fast path an eligibility rule, fallback and reason the compiler can explain.
- **Size and distribution.** Investigate pay-for-use runtime linking, shared cold error paths, smaller metadata, code duplication, dependency budgets, offline builds and reproducible packages. Include the cost of features that a hello-world program never uses. Compare trimming the CLI with improving its validation throughput.
- **Useful applications.** Rank the missing standard-library operations and data structures that block real tasks. Study typed errors, modules, dependency locking, formatter, test runner, editor support, debugging and migration. Evaluate streaming text, files, SQLite, networking, secure OS-backed services, native accessible UI, event-driven idle behavior and bounded workers. Show what should remain a library. Keep the core small.
- **Platform reach.** Separate Windows x64, Linux x64, macOS x64/Arm64 and WASI support by feature. Distinguish built, executed and behavior-verified. Include unsupported-feature diagnostics and a portability strategy. Keep compatibility with existing programs explicit.

For a new optimization show three cases with expected outcomes. Include an eligible program, a near-identical program that must use the fallback and a case where applying the optimization would silently change behavior.

## Require an edge-case test plan

For each row, identify the invariant, a smallest failing input or plausible bug, expected result or diagnostic, independent oracle, relevant backends, test location, automation frequency and coverage gap. Mark unspecified behavior for a language decision. Give high-risk interactions concrete test cases.

| Area | Cases to cover |
| --- | --- |
| Source and modules | Empty or truncated input, malformed UTF-8, BOM, CRLF, embedded NUL, escapes, deep forms, name limits, shadowing, import diamonds and cycles, symlinks, path escape, source maps after expansion |
| Types and effects | Literal inference across skipped branches, enum and result misuse, wrong arity, effect changes through callers, recursion, unreachable invalid code, read-only vs writable aliases, exhaustive handling |
| Numeric semantics | Every integer width, signed extrema, wrap, division and remainder by zero or signed minimum with -1, shifts at width, signed shifts, zero bit counts, exact cast limits, NaN, infinities, signed zero, subnormals, ordered float reductions |
| Evaluation | Left-to-right once, short-circuiting, nested traps, old value read before mutation, empty and reversed ranges, early exit, zero loop iterations, output before a fault, first trap code and byte position |
| Memory and SIMD | Empty slices, overlapping views, aliasing through calls, packed bit boundaries, alignment, poisoned reused slots, partial overwrites, one outlier defeating narrowing, non-vector tails and unsupported CPU features |
| I/O and data | EOF mid-token, all split points, short reads and writes, broken pipes, flush before reads, malformed decimal and wrap, split UTF-8, duplicate JSON keys, escaped surrogate pairs, deep nesting, undersized destination and partial output |
| Builds and caches | Fresh vs reused output, changed body, signature, effects, constants, ABI, runtime, imports, flags, target, toolchain or spans. Same size and timestamp with changed contents, corrupt or missing cache, concurrent writers, interrupted publish, locked output, disk full and long Unicode paths |
| Agent protocol | Malformed JSON Lines, oversized requests, partial lines, duplicate IDs, stale revisions, invalid ranges splitting UTF-8, rejected edit followed by valid edit, unchanged callers with changed effects, document isolation, deterministic diagnostics and restart |
| UI, workers and services | Reentrancy, close during work, worker failure, cancellation, timer storms, sleep/resume, DPI changes, out-of-order results, missing permissions, offline errors, locked databases, timeouts, resource cleanup and a slow consumer |
| Defensive API behavior | Use supported platform providers and published test vectors for interoperability. Check invalid parameters, failed authentication, output handling on failure, redaction, resource cleanup and unavailable providers. Use synthetic data and isolated fixtures |
| Targets and distribution | Pointer width, alignment, ABI and calling convention, path separators, newline conventions, feature availability, process exit codes, clean-machine startup, missing runtime dependency and upgrade from the previous release |

Apply boundary values at zero, one, limit minus one, limit and limit plus one wherever meaningful. Test lengths around multiples of each vector width and I/O chunk size. Cross risky dimensions, such as a changed imported signature plus a warm cache, a nonzero slice offset plus a vector tail, or a rejected patch after multibyte text followed by a valid patch.

Keep these two anchors in the plan.

- `(print (+ (if false (u8 1) 255) 1))` must print `0` followed by LF. The unselected arm still determines the numeric width. Test automatic and forced C modes and require correct refusal or equivalence in forced direct mode.
- For the threshold program above, empty stdin and the decimal token `18446744073709551616` each produce zero. A leading plus in `+200` must raise `R_DECIMAL`. Also test the identical digits split across reads.

Plan exhaustive enumeration for finite small domains, property-based tests, grammar-aware fuzzing of valid and invalid programs, seeded differential execution, metamorphic checks, fault injection and shrinking. Compare fresh and incremental builds, scalar and vector paths, speed and size, and each eligible backend. Use an independent reference model for shared compiler logic. Include tests that deliberately seed a wrong transformation to verify the suite catches it. Save minimized failures as permanent regressions. Use isolated execution and external resource limits for generated programs. State what remains untested.

## Return a plan a team can execute

1. **Decision brief.** Lead with the three highest-value moves, the largest unknown and one attractive idea to defer. State why each matters to someone writing or running Larp.
2. **Evidence and scorecard.** Map current features, bottlenecks, versions, comparable competitors, unknowns, targets and falsifiable success criteria. Explain which workloads could credibly lead and which likely need architectural changes.
3. **Experiments.** Supply the exact benchmark and agent-task protocols, one complete sample task with evaluator, one proposed protocol exchange, and the risk-ranked test matrix. Distinguish existing commands from proposed tools. Identify tests that can be reused in `tools/test_direct.py`, `tools/test_streams.py`, `tools/test_release05.py`, `tools/test_targets.py` and the Rust suites.
4. **Roadmap.** Rank the top ten changes by impact, evidence, engineering effort, risk and dependencies. Include a first week, next release, following 90 days and 1.0 readiness. Use effort ranges with assumptions. Separate quick wins, experiments and major architecture decisions. Define promotion and rollback gates for each phase.
5. **First three implementation prompts.** Write three independently copyable work orders in dependency order. Each must name the goal, files and symbols, scope exclusions, minimal change, example input and expected output, negative test, exact verification commands, required measurements, acceptance threshold and rollback. Make the first useful even if every optimization hypothesis fails.

Keep the decision brief short and put detailed protocols in appendices. Avoid a generic feature list. End with the single smallest experiment that would most improve the next engineering decision.
