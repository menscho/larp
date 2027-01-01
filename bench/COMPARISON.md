# Larp 0.2.0, Rust 1.98.1 and Blood 0.0.28

On this Windows x64 machine Larp had the smallest executables and lowest median peak working set in every configuration below. It used the fewest median CPU cycles on the prime sieve, decimal sum, batched Collatz and 512 KiB line count. **The 64 KiB line count was close and sensitive to system load.** Larp's pooled median was 4.1% higher than Blood's.

For a concrete memory tradeoff, [the small line counter](../examples/lines.larp) and [the larger one](lines_fast.larp) both scan 256 MiB. Increasing scratch space by 448 KiB raised Larp's median peak working set by 448 KiB. Median elapsed time went from 54.96 to 38.01 ms in separate runs. Use the smaller program for a tighter memory budget. The buffer sizes may behave differently with pipes or slower storage.

## Main comparison

Lower is better for each metric. The middle 50% column gives the 25th to 75th percentiles of process cycles, in millions. The range shows how much timings varied. Peak RAM is the working set, including code and shared pages.

| Workload | Language | Million cycles | Middle 50% | Wall ms | Peak RAM KiB | EXE bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Collatz, five lanes | Larp | 91.3 | 89.0–170.9 | 28.57 | 3,316 | 3,584 |
|  | Rust | 96.8 | 94.3–257.1 | 30.30 | 4,320 | 114,688 |
|  | Blood | 100.6 | 98.3–235.9 | 32.16 | 4,300 | 112,640 |
| Count LF, 64 KiB | Larp | 186.8 | 153.4–219.7 | 54.96 | 3,384 | 4,096 |
|  | Rust | 219.7 | 173.1–254.8 | 63.88 | 4,392 | 128,512 |
|  | Blood | 179.4 | 162.2–231.0 | 53.36 | 4,652 | 121,344 |
| Count LF, 512 KiB | Larp | 124.2 | 120.0–168.4 | 38.01 | 3,832 | 4,096 |
|  | Rust | 137.3 | 131.4–181.0 | 41.65 | 4,840 | 128,512 |
|  | Blood | 138.5 | 132.9–175.2 | 42.65 | 4,824 | 121,344 |
| Prime sieve, packed | Larp | 16.1 | 15.9–17.0 | 7.59 | 4,340 | 4,096 |
|  | Rust | 19.9 | 19.6–21.2 | 8.60 | 4,840 | 116,224 |
|  | Blood | 19.7 | 19.4–20.9 | 8.94 | 4,760 | 113,664 |
| Decimal sum | Larp | 165.7 | 159.0–256.6 | 50.26 | 3,328 | 5,120 |
|  | Rust | 306.0 | 228.8–423.6 | 88.17 | 4,356 | 124,928 |
|  | Blood | 276.6 | 257.6–482.4 | 80.36 | 4,664 | 121,344 |

### Matched rounds

The main table pools individual samples from the first and repeat runs of each identical binary. For the larger buffer there was one 72-round run. The table below counts how often Larp used fewer cycles than each peer and reports the median of `100 × (Larp cycles / peer cycles − 1)` within each round. Negative values favor Larp. A median of ratios and a ratio of medians can differ under variable load.

| Workload | Lower than Rust | Median change | Lower than Blood | Median change |
| --- | ---: | ---: | ---: | ---: |
| Collatz, five lanes | 55/72 | -5.5% | 56/72 | -9.8% |
| Count LF, 64 KiB | 51/60 | -12.1% | 38/60 | -4.9% |
| Count LF, 512 KiB | 57/72 | -8.1% | 61/72 | -7.7% |
| Prime sieve, packed | 69/72 | -19.1% | 70/72 | -18.3% |
| Decimal sum | 67/72 | -30.9% | 70/72 | -38.4% |

For the 64 KiB line counter, Larp used fewer cycles than Blood in 38 of 60 paired rounds, while Blood had the lower pooled median. There is no reliable winner for that configuration here. The other results also depend on these inputs, compiler flags and hardware. No claim of statistical significance is implied.

### First run and repeat

Each cell gives the median number of millions of cycles in that run. The 64 KiB line test ran for 24 rounds in the original suite and 36 in the repeat. The other repeated workloads ran for 36 rounds in each suite.

| Workload | Larp first | Larp repeat | Rust first | Rust repeat | Blood first | Blood repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Collatz, five lanes | 90.0 | 107.0 | 95.5 | 124.2 | 101.2 | 100.6 |
| Count LF, 64 KiB | 201.0 | 177.6 | 237.3 | 211.2 | 185.9 | 175.9 |
| Prime sieve, packed | 16.1 | 16.1 | 19.9 | 20.0 | 19.7 | 19.9 |
| Decimal sum | 168.8 | 161.2 | 326.0 | 252.3 | 317.1 | 262.2 |

## Compiler improvements

The [original suite](windows-original.json) ran unchanged Larp source through both compiler versions. Each cell below is the median of 24 process measurements, in millions of cycles. These programs also have corresponding Rust and Blood implementations.

| Workload | Larp 0.1 | Larp 0.2 | Rust | Blood |
| --- | ---: | ---: | ---: | ---: |
| [Collatz, one step at a time](steps.larp) | 307.8 | 223.7 | 314.1 | 313.3 |
| [Count LF, 64 KiB](../examples/lines.larp) | 227.1 | 201.0 | 237.3 | 185.9 |
| [Prime sieve, all integers](sieve.larp) | 128.3 | 46.6 | 99.6 | 122.4 |
| [Manual decimal parser](../examples/sum.larp) | 318.8 | 340.6 | 365.3 | 347.8 |

The unchanged sieve went from 16 MiB to 2 MiB of declared storage. Its peak working set fell from 19,700 to 5,362 KiB. Speed optimizations increased its executable from 3,072 to 4,608 bytes. The manual parser produced **byte-identical** 0.1 and 0.2 executables, despite a 6.8% difference in measured median cycles. To use the faster parser, switch to [the new input loop](../examples/numbers.larp).

The [tuned suite](windows-tuned.json) also tested the straightforward trailing-zero Collatz loop and a packed odd-only sieve. With these versions the cycle medians were 97.2, 151.9 and 151.0 million for Collatz and 16.4, 34.1 and 33.7 million for the sieve, in Larp, Rust and Blood order. The main table uses the stronger competitors with hand-interleaved Collatz and bulk word marking. The Larp binaries were byte-identical across those pairs of cases.

## Agent checking

[The check benchmark](agent_check.py) starts one fresh `larp serve` process per sample and sends 2,046 requests, cycling through six programs. It checks every reply, including the ID and the presence of function reports. Both versions consume the same 1,083,270-byte JSON Lines payload. This measures Larp's compile-time checking interface, independently of native program execution.

| Compiler | Million cycles | Middle 50% | Wall ms | Peak RAM KiB |
| --- | ---: | ---: | ---: | ---: |
| Larp 0.1 | 535.2 | 354.8–695.4 | 158.38 | 4,752 |
| Larp 0.2 | 140.2 | 134.2–259.9 | 49.02 | 4,688 |

Larp 0.2 used fewer cycles in all 24 paired rounds, with a median reduction of 63.3%. The checker borrows atom text, skips C generation, avoids copying entire JSON reports and reuses a serialization buffer. The benchmark includes startup and transport. It does not measure AI token consumption, large multi-file projects or checking speed against the Rust and Blood compilers.

## What the languages offer

Larp currently targets small single-file stream processors and numeric kernels. Agents can query [the language contract](../docs/spec.json), submit checks over JSON Lines and constrain declared storage. Fixed buffers, checked slices, inferred stdin and stdout effects, and the lack of recursion make memory accounting simple. There is no general heap, package manager, network library or multithreading.

Rust supports [ownership and borrowing](https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html), [threads](https://doc.rust-lang.org/book/ch16-01-threads.html) and [package management through Cargo](https://doc.rust-lang.org/cargo/guide/). The Rust examples use the standard library, including standard I/O. A minimal runtime could change the size comparison.

[Blood 0.0.28](https://github.com/anomalyco/blood/blob/v0.0.28/README.md) includes structured concurrency, service dependencies, incremental checks, property testing, model checking and a WebAssembly target. The measured Blood programs use its standard library and runtime. These capabilities are outside the scope of the timing tests.

## How to read the measurements

All runs used Windows 11 x64 on an AMD Ryzen 5 7500F. Each sample starts a new single-threaded process. Compilation, test input generation and code verification are outside the timing window. The process must return the expected output, empty stderr and exit code 0. Each suite warms up each build once per case. File inputs can be cached. The harness also tests randomized streams, empty input, short reads and buffer boundaries against Python before timing.

The launcher pins each round to one logical processor and all child processes inherit that choice. It rotates through 0, 2, 4, 6, 8 and 10. The starting language moves by one on each visit to a processor. No samples are removed. Load on the machine varied, and different processes could share a physical core with other applications.

- Cycles come from `QueryProcessCycleTime`. They include startup, I/O and other work charged to the child. CPU frequency, scheduling and other activity affect them. Elapsed time includes process startup and waiting for exit.
- Peak RAM is the median of each process's peak working set. That includes shared pages, runtime, stack and resident buffers. The raw samples also include peak commit. Larp's `--max-bytes` limits reachable buffer declarations only.
- Executable size measures the file on disk. Dynamic system libraries, source, the compiler and debug artifacts are excluded. The freestanding Larp entry point and narrower runtime account for part of its advantage.
- The raw `cpu_ms` values use Windows process accounting. Its coarse 15.625 ms increments can give a short sieve a zero reading. Use cycles and elapsed time to compare these runs.

### Workloads

| Kernel | Exact work | Implementations |
| --- | --- | --- |
| Collatz | Sum the stopping times of 1 through 1,000,000. Expected 131,434,424. | [Larp](steps_fast.larp), [Rust](peers/steps_batch.rs), [Blood](peers/steps_batch.blood). All skip divisions using trailing zero counts and interleave five independent inputs. Larp recognizes the outer sum automatically. |
| Count LF | Scan 256 MiB of repeated byte values 0 through 255. Expected 1,048,576 newline bytes. | [Larp](../examples/lines.larp) with a recognized byte-count loop, [Rust](peers/lines.rs) with memchr 2.8.4 and [Blood](peers/lines.blood) with `std.bytes.count_byte`. Each uses 64 KiB. A separate [512 KiB version](lines_fast.larp) uses `count_eq` in Larp and the same libraries in [Rust](peers/lines_fast.rs) and [Blood](peers/lines_fast.blood). |
| Prime sieve | Count primes below 16,777,216. Expected 1,077,871. | [Larp](sieve_fast.larp), [Rust](peers/sieve_words.rs), [Blood](peers/sieve_words.blood). Each uses 1 MiB of odd-only flags, repeating masks for small strides and population counts. Larp generates the masks from a loop and groups larger strides into sets of eight stores. |
| Decimal sum | Parse 8,388,609 unsigned numbers in 53,670,018 bytes. Expected 4,722,353,221,771,795. | [Larp](../examples/numbers.larp) uses `for_u64` with SIMD separator detection and conversion of up to 16 digits. [Rust](peers/sum_fast.rs) and [Blood](peers/sum_fast.blood) use word-at-a-time parsers. All use 8 KiB, validate separators and wrap at 64 bits. |

The programs produce the same answers using different implementations. The measurements compare these builds and input distributions. They do not measure an upper limit on performance in any language.

## Reproduce

From the repository root, use 64-bit Windows, Python 3.10 or later, Rust 1.98.1 with MSVC build tools, Zig 0.16.0 and Blood 0.0.28 with Clang 23.1.7. Set `BLOOD_EXE` to the desired Blood executable, `BLOOD_CC` to Clang and `LARP_ZIG` to Zig if needed. The scripts use the workspace's local Blood 0.0.28 if present, then fall back to PATH. For the historical comparisons, set `LARP_BASE` to the extracted Larp 0.1.0 executable or put it in `target/baseline/larp-0.1.0.exe`. The current three-language suite can run independently.

Larp uses `--native` and the default speed optimization through Zig CC at `-O3`. Rust uses `target-cpu=native`, optimization level 3, fat LTO, a single codegen unit, panic abort and stripping. Blood uses `BLOOD_CPU=native`, release, optimization level 3, full LTO and wrapping arithmetic for the kernels. The source of truth is [race.py](race.py), [the Cargo profile](peers/Cargo.toml) and [the Larp driver](../src/driver.rs).

Choose valid logical processor numbers for the machine. The following commands write fresh results under `out/compare`. The repeat uses the same executables as the first two runs.

```powershell
.\tools\build.ps1 -Test
python bench/race.py --langs base larp rust blood --cases steps lines sieve sum --cpus 0 2 4 6 8 10 --rounds 24 --output out/compare/windows-original.json
python bench/race.py --langs larp rust blood --cases steps_fast sieve_fast sum_fast steps_batch sieve_words --cpus 0 2 4 6 8 10 --rounds 36 --output out/compare/windows-tuned.json
python bench/agent_check.py --cpus 0 2 4 6 8 10 --rounds 24 --output out/compare/windows-agent.json
python bench/race.py --langs larp rust blood --cases lines steps_batch sieve_words sum_fast --cpus 0 2 4 6 8 10 --rounds 36 --reuse --output out/compare/windows-repeat.json
python bench/race.py --langs larp rust blood --cases lines_fast --cpus 0 2 4 6 8 10 --rounds 72 --output out/compare/windows-buffer.json
python bench/summarize.py --directory out/compare --binaries out/compare
```

With only the 0.2 compiler, run the three-language comparison directly.

```powershell
python bench/race.py --langs larp rust blood --cases steps_batch lines lines_fast sieve_words sum_fast --cpus 0 2 4 6 8 10 --rounds 18
```

Run `python bench/summarize.py` to verify the recorded medians, confirm matching executable hashes between runs and emit the pooled results as JSON. Run `python tools/test_streams.py` for the separate scanner checks. Add `--avx2` on x86-64-v3 hosts to exercise that fallback explicitly.

The raw records are [original programs](windows-original.json), [tuned versions](windows-tuned.json), [repeat](windows-repeat.json), [larger buffer](windows-buffer.json) and [agent checks](windows-agent.json).
