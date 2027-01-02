# Larp 0.3.0 measurements

The largest measured gains came from recognizing byte sums, reusing buffers whose lifetimes do not overlap, and shortening programs that process input. The [release samples](windows-efficiency.json) include every run and both compact versions of each short program. The [three-language samples](windows-peers-0.3.json) record the current Rust and Blood comparison.

## What changed for a program

These are median measurements over 36 rounds. The first two columns of results use identical Larp source, inputs, backend flags and expected outputs. Lower is better. The percentages compare the two medians.

| Workload and metric | 0.2.0 | 0.3.0 | Change |
| --- | ---: | ---: | ---: |
| Repeated byte sum, million cycles | 71.77 | 20.05 | −72.1% |
| Repeated byte sum, elapsed ms | 22.32 | 8.25 | −63.1% |
| Four sequential scopes, buffer storage | 16 MiB | 4 MiB | −75.0% |
| Four sequential scopes, peak working set | 19.24 MiB | 7.24 MiB | −62.4% |
| Four sequential scopes, million cycles | 33.08 | 19.26 | −41.8% |
| Decimal input, million cycles | 35.66 | 35.45 | −0.6% |
| Eight native executables, total file length | 31,744 B | 23,552 B | −25.8% |
| Compiler file length | 648,192 B | 638,976 B | −1.4% |

**Byte sum.** The program reads 64 KiB once, changes one byte on each of 8192 passes and sums the block again. This exercises 512 MiB of in-memory reads, not 512 MiB of disk I/O. Both the original loop and the new `(sum b)` took fewer cycles than the 0.2 loop in 36 of 36 rounds. The short form measured 19.53 million cycles. The working set stayed at 3384 KiB.

**Buffer reuse.** The program reads four 4 MiB blocks in successive `do` scopes and counts LF bytes. Each old buffer must be fully touched. The new layout needs one slot. `buffer_bytes` stays at 16 MiB and `storage_bytes` drops to 4 MiB. Overlapping buffers stay separate. Reuse can require clearing memory on entry, so savings depend on access patterns. The [storage planner](../src/storage.rs) keeps a pool for each physical type and call depth. This uses the disjoint-lifetime principle described in [LLVM's stack coloring implementation](https://llvm.org/doxygen/StackColoring_8cpp_source.html) for Larp's static arrays.

**Decimal input.** The input contains 8 MiB of short whitespace-separated integers. The 0.3 shorthand took 35.75 million cycles, within 1% of both explicit loops. This is primarily a source-size improvement.

**File size.** Each unchanged program saved 1024 bytes with `--native`. The set includes `hello`, `copy`, `lines`, `scale`, `sieve`, `sum`, `numbers` and `steps_fast`. For example, `hello` shrank from 3072 to 2048 bytes. Actual allocation on a filesystem depends on its cluster size. The linker merges read-only records into `.rdata`. [Microsoft's section-merging reference](https://learn.microsoft.com/en-us/cpp/build/reference/merge-combine-sections?view=msvc-170) and [PE format](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) describe the mechanism. [The metadata test](../tools/test_pe.py) checked 36 images and 103 unwind ranges across baseline, native and size builds.

## Source cost for agents

Both compilers compacted their own programs. Each pair uses inferred effects, short names, identical input capacities and no tests in the measured text. Each compact program was built and run against an expected output. Counts exclude the CLI's trailing newline. Tokens use [tiktoken](https://github.com/openai/tiktoken) 0.14.0 with `o200k_base`. Different tokenizers and tasks will differ.

| Task | 0.2 bytes | 0.3 bytes | 0.2 tokens | 0.3 tokens |
| --- | ---: | ---: | ---: | ---: |
| Print a string | 29 | 14 | 12 | 5 |
| Sum decimal input | 75 | 18 | 35 | 5 |
| Copy raw input | 88 | 30 | 35 | 11 |
| Count LF bytes | 132 | 37 | 54 | 12 |
| Sum squares from 1 through 100 | 65 | 27 | 30 | 11 |
| **Total** | **389** | **126** | **166** | **44** |

The five programs used 67.6% fewer UTF-8 bytes and 73.5% fewer tokens in total. The shortest decimal sum is `(print(sum(ints)))`. An agent can also write `(print (sum (ints)))` and ask `larp compact` for the compact spelling.

The [stream implementation](https://github.com/menscho/larp/blob/83e63183f85c59440118d033c2d72bf782af8072/src/lower/streams.rs) generates ordinary loops with one bounded buffer, an approach informed by the [Rust discussion of loop and iterator costs](https://doc.rust-lang.org/book/ch13-04-performance.html). For unsigned bytes, [the vector implementation](../src/count.c) computes sums of absolute differences from zero in groups, then handles the tail without reading past the slice. See [Clang's intrinsic reference](https://clang.llvm.org/doxygen/emmintrin_8h.html) for `_mm_sad_epu8`.

## Agent checks

Each process checks 2046 requests cycling through six existing programs, or one synthetic program with 40,000 scalar bindings. Requests include numeric IDs. Median process cycles include request parsing, validation and writing replies. A new process starts each round. The harness verifies every ID and success status.

| Input and operation | Million cycles | Elapsed ms | Peak working set MiB | Reply bytes |
| --- | ---: | ---: | ---: | ---: |
| 2046 requests, 0.2 check | 136.72 | 46.39 | 4.59 | 1,276,276 |
| 2046 requests, 0.3 check | 120.14 | 41.84 | 4.52 | 1,388,806 |
| 2046 requests, 0.3 validate | 84.75 | 30.86 | 4.49 | 43,902 |
| 40,000 bindings, 0.2 check | 105.57 | 32.97 | 30.16 | 254 |
| 40,000 bindings, 0.3 check | 75.45 | 24.45 | 21.07 | 306 |
| 40,000 bindings, 0.3 validate | 74.14 | 24.48 | 21.06 | 19 |

The 0.3 compiler borrows local names, uses compact source offsets and keeps buffer metadata out of scalar bindings. It skips C names while checking. The full report uses 12.1% fewer cycles in the small-program batch but sends 8.8% more bytes because it includes new resource fields. Choose `validate` when the caller needs only success or diagnostics. On successful requests it omits function and budget reports. The batch then used 38.0% fewer cycles and sent 96.6% fewer bytes than 0.2 `check`. The same budgets and error checks still apply.

### Smaller compiler option

The [Cargo profiles](../Cargo.toml) use full link-time optimization. The default compiler is built at optimization level 2. In a separate [24-round profile comparison](windows-profiles.json), `cargo build --profile small --locked` reduced the compiler from 638,976 to 553,472 bytes, saving 13.4%. Median cycles for 2046 full checks rose from 114.72 to 139.05 million, an increase of 21.2%. Both release ZIPs use the faster compiler. The optional profile changes the compiler itself. The flag `--opt size` affects code generated for a Larp program. See [Cargo's profile reference](https://doc.rust-lang.org/cargo/reference/profiles.html) for the optimization settings.

To repeat the profile comparison, build both profiles, point `LARP_BASE` at `target/small/larp.exe` and run `python bench/agent_check.py --cpus 0 2 4 6 8 10 --rounds 24`. The harness labels the smaller compiler `base`.

## Current comparison with Rust and Blood

The same [five configurations and peer sources](COMPARISON.md#workloads) were rebuilt or obtained from the toolchain's build cache with Larp 0.3.0, Rust 1.98.1 and Blood 0.0.28. Larp used Zig 0.16.0 and Blood used Clang 23.1.7. Compilers targeted the local CPU. The implementations produce matching results and use different runtime libraries and optimizations. Each row orders its three values as **Larp / Rust / Blood**.

| Configuration | Million cycles | Peak working set KiB | Executable bytes |
| --- | ---: | ---: | ---: |
| Batched Collatz | 90.11 / 95.30 / 99.69 | 3316 / 4320 / 4300 | 2560 / 114688 / 112640 |
| Count LF, 64 KiB | 160.14 / 182.25 / 170.19 | 3384 / 4392 / 4652 | 3072 / 128512 / 121344 |
| Count LF, 512 KiB | 125.20 / 136.89 / 137.64 | 3832 / 4840 / 4824 | 3072 / 128512 / 121344 |
| Packed prime sieve | 16.35 / 20.59 / 20.15 | 4340 / 4840 / 4760 | 3072 / 116224 / 113664 |
| Decimal sum | 160.94 / 227.38 / 259.64 | 3328 / 4356 / 4664 | 4096 / 124928 / 121344 |

Larp had the lowest median cycles and working set and the smallest executable in each configuration here. It used fewer cycles than each peer in at least 31 of 36 paired rounds per configuration. The 64 KiB LF counter has been sensitive to load. Blood had the lower pooled median in the [previous release's runs](COMPARISON.md#matched-rounds). Two rows exercise the same task at different capacities. These measurements cover a small set of single-threaded numerical and streaming tasks on one machine.

## Method and reproduction

The commands below refer to an older checkout. The harness and stream generator are preserved in Git at `83e6318`. Reproducing the original numbers also requires the original compiler versions.

Windows 11 x64, Ryzen 5 7500F, one warmup per executable followed by 36 timed rounds. All variants in a round share one logical processor. The harness rotates processors and starting order. Inputs are temporary regular files for runtime cases and pipes for server requests. Native tests include process startup and exclude compilation. Disk results are exact file lengths. [Windows process cycle counts](https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-queryprocesscycletime) include user and kernel execution. The raw CPU-time counter can report zero for short jobs, so the tables use cycles and independently measured wall time. [Peak working set](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters) includes shared pages. Compilation time, power use, cold storage reads and performance on other CPUs remain unmeasured.

Use the [toolchain setup](COMPARISON.md#reproduce) and extract the original 0.2.0 compiler to `target/baseline/larp-0.2.0.exe` or supply `--old PATH`. The tokenizer is an optional benchmark dependency. Omit the pip command and `--tokens` to skip it. Select logical processors present on the test host. The scripts default to writing new samples under `out/compare`.

```powershell
.\tools\build.ps1 -Test
python tools/test_pe.py
python tools/test_streams.py --avx2
python -m pip install --target target/metrics-deps tiktoken==0.14.0
python bench/efficiency.py --cpus 0 2 4 6 8 10 --rounds 36 --tokens
python bench/race.py --langs larp rust blood --cases steps_batch lines lines_fast sieve_words sum_fast --cpus 0 2 4 6 8 10 --rounds 36
```

Use `--avx2` only on a compatible machine. See [the release harness](https://github.com/menscho/larp/blob/83e63183f85c59440118d033c2d72bf782af8072/bench/efficiency.py), [the three-language harness](race.py), [the Rust peer profile](peers/Cargo.toml) and [the compiler driver](../src/driver.rs) for inputs and flags.

## What to measure next

1. Test 4–512 KiB stream capacities with slow pipes and cached files. The 512 KiB LF counter used 448 KiB more peak RAM and fewer cycles than the 64 KiB version in this run. Keep an explicit capacity when the RAM budget is strict.
2. Measure repeated builds of small edits. A cache could save compilation time at a disk cost. Any cache key would need to include source, backend version, flags, target and compiler version.
3. Measure programs with many simultaneously live buffers. Reuse currently ends at scope boundaries. Releasing storage after the last proven read could help long functions, but would need to preserve outstanding borrows and zero initialization.
