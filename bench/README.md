# Larp benchmarks

`python bench/codegen.py` compares Larp's own code generator with the C route through Clang on 21 programs. Each score is a ratio of CPU cycles, below 1 the own generator wins. Version 0.6 has a geometric mean of 1.52. [Kernels](kernels) cover floats, rotations, tables, branches and nested loops.

The [local native measurements](CURRENT.md) cover the built-in generator against Rust, Zig and Blood and describe the expanded agent benchmark.

`python bench/objects.py --old PATH` compares the current compiler with a saved compiler that supports shared fields. Each native program runs six million iterations. The harness checks every result, warms up each executable and alternates their order on one logical processor. The speedup is the median of 15 paired ratios of old to new process cycles. The cases cover borrowing a struct, a parent with a shared child, a local box and a handle that escapes its function.

## Editing existing programs

Run these commands from a Windows checkout with a release compiler at the root.

```powershell
python bench/agents/edits.py
python bench/agents/locate.py
python bench/agents/latency.py --rounds 100
python bench/agents/replay.py --fix
```

[edits.py](agents/edits.py) opens five examples and verifies that the original programs fail the requested change. Each fixed answer must pass public examples and separate cases withheld from the prompt. Request and reply bytes cover the edit and public checks. Both modes start with the same open document. Add `--tokens` to count the system text, task prompt and fenced fixed answer with the optional 0.6 tokenizer (`o200k_base`). Counts exclude chat framing and retries. They measure text length only.

For a paid run, `--execute MODEL --samples 2 --output target/edits.jsonl` sends prompts through the model CLI and records one answer per task, mode and sample. Use a new output file. Invalid edits and hidden failures count toward usage. Missing usage leaves the cost in tokens per accepted answer unknown. This experiment compares two editing methods within Larp. The [multi-language matrix](agents/matrix.py) covers whole-program tasks separately.

[latency.py](agents/latency.py) runs 20 warmups and measures round trips on 1,000 functions. It verifies every new revision on boundary inputs, inside the timed request for `cases` and separately for `put` and `replace`. Use `--baseline PATH` to alternate two builds supporting the same protocol. [replay.py](agents/replay.py) keeps the raw first-attempt result separate from the score after running `larp fix` without `--all` on every saved source before grading.

[locate.py](agents/locate.py) counts both directions of the JSON Lines exchange on the same five tasks. Each trace opens the document, retrieves context with `get` or `find`, applies a fixed answer with public examples and runs the separate verification cases. The `get` baseline requests just the named function for the edit in `feed`. The other four edits change the top-level script. Search uses one hand-picked query per task and verifies that the response shows every old string. The warm totals exclude just the open request and reply. With `--tokens`, each line is counted separately using `o200k_base`. These counts measure protocol traffic. A model may need more searches or make mistakes.

## Historical results

The [Larp 0.6 report](RELEASE06.md) compares 0.6 with Rust, Zig, Blood and 0.5, for programs, edits and a small agent pilot. It lists the missed goals.

The [0.5 report](RELEASE05.md) compares 0.5 with 0.4. See the [Larp 0.4 report](RELEASE04.md) for paired build, retained-cache, runtime and agent measurements against 0.3, plus Windows control and encryption checks.

Earlier reports cover [0.3 efficiency measurements](EFFICIENCY.md) and the [0.2 comparison with Rust and Blood](COMPARISON.md). The C measurements below describe the original 0.1 release. The original C sources and comparison script are available in the 0.6 history.

## Larp 0.1.0 and C on Windows x64

Measured on an AMD Ryzen 5 7500F running Windows 11 with Zig 0.16.0. [Raw samples](windows-x64.json) include wall clock, process CPU time, cycles and peak working set. Lower values are preferable for all metrics shown below.

| Task | Language | CPU ms | Peak working set KiB | Executable bytes | Million cycles |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 million Collatz starts | Larp | 93.750 | 3,312 | 3,072 | 345.56 |
| 1 million Collatz starts | C | 93.750 | 3,312 | 3,072 | 354.01 |
| Count LF in 256 MiB | Larp | 78.125 | 3,380 | 3,584 | 255.64 |
| Count LF in 256 MiB | C | 78.125 | 3,380 | 3,584 | 259.85 |

Each value is the median of 11 separate processes, after one warm-up per language. The order alternates each round. The harness checks every result and excludes compilation and file generation. Both implementations use the same small I/O layer, entry point and Zig C backend, with `-O3 -march=native -ffp-contract=off`. The comparison measures how much the Larp frontend costs for these kernels. It does not establish a general advantage over other languages, C libraries, compilers or hardware.

- [Steps in Larp](steps.larp) and [steps in C](https://github.com/menscho/larp/blob/83e63183f85c59440118d033c2d72bf782af8072/bench/steps.c) compute a total of 131,434,424 iterations for starting values 1 through 1,000,000.
- [Lines in Larp](../examples/lines.larp) and [lines in C](https://github.com/menscho/larp/blob/83e63183f85c59440118d033c2d72bf782af8072/bench/lines.c) scan the same temporary file containing repeated byte values 0 through 255. The OS may cache it. Each program uses a 65,536-byte buffer and counts 1,048,576 LF bytes.

The harness adds user and kernel times from `GetProcessTimes`. Windows CPU accounting on this machine has coarse increments, typically 15.625 ms. `QueryProcessCycleTime` supplies an additional counter. Scheduling and system load can vary between runs. Millisecond-scale differences here should be treated as noise. The peak process working set includes program code, runtime, static buffers, stack and resident system pages. It excludes the separate compiler process. Wall time includes launcher and polling overhead.

## Reproduce

The current checkout uses `compare.py` as a library. To run the [historical C comparison](https://github.com/menscho/larp/blob/83e63183f85c59440118d033c2d72bf782af8072/bench/compare.py), use a separate checkout of `83e6318` with its release compiler, Zig and Python 3. This reruns the workloads with 0.6 and will not reproduce the original 0.1 compiler.

```powershell
python bench/compare.py --rounds 11
```

The run writes `out/bench/results.json` and the four executables under `out/bench`. The temporary input file is deleted when the run finishes. The checked-in sample stays unchanged.
