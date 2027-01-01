# Larp benchmarks

`python bench/codegen.py` compares Larp's own code generator with the C route through Clang on 21 programs. Each score is a ratio of CPU cycles, below 1 the own generator wins. Version 0.6 has a geometric mean of 1.52. [Kernels](kernels) cover floats, rotations, tables, branches and nested loops.

The [Larp 0.6 report](RELEASE06.md) compares the current version with Rust, Zig, Blood and 0.5, for programs, edits and a small agent pilot. It lists the missed goals.

The [0.5 report](RELEASE05.md) compares 0.5 with 0.4. See the [Larp 0.4 report](RELEASE04.md) for paired build, retained-cache, runtime and agent measurements against 0.3, plus Windows control and encryption checks.

Earlier reports cover [0.3 efficiency measurements](EFFICIENCY.md) and the [0.2 comparison with Rust and Blood](COMPARISON.md). The C measurements below describe the original 0.1 release. Running the harness again uses the current compiler.

## Larp 0.1.0 and C on Windows x64

Measured on an AMD Ryzen 5 7500F running Windows 11 with Zig 0.16.0. [Raw samples](windows-x64.json) include wall clock, process CPU time, cycles and peak working set. Lower values are preferable for all metrics shown below.

| Task | Language | CPU ms | Peak working set KiB | Executable bytes | Million cycles |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 million Collatz starts | Larp | 93.750 | 3,312 | 3,072 | 345.56 |
| 1 million Collatz starts | C | 93.750 | 3,312 | 3,072 | 354.01 |
| Count LF in 256 MiB | Larp | 78.125 | 3,380 | 3,584 | 255.64 |
| Count LF in 256 MiB | C | 78.125 | 3,380 | 3,584 | 259.85 |

Each value is the median of 11 separate processes, after one warm-up per language. The order alternates each round. The harness checks every result and excludes compilation and file generation. Both implementations use the same small I/O layer, entry point and Zig C backend, with `-O3 -march=native -ffp-contract=off`. The comparison measures how much the Larp frontend costs for these kernels. It does not establish a general advantage over other languages, C libraries, compilers or hardware.

- [Steps in Larp](steps.larp) and [steps in C](steps.c) compute a total of 131,434,424 iterations for starting values 1 through 1,000,000.
- [Lines in Larp](../examples/lines.larp) and [lines in C](lines.c) scan the same temporary file containing repeated byte values 0 through 255. The OS may cache it. Each program uses a 65,536-byte buffer and counts 1,048,576 LF bytes.

The harness adds user and kernel times from `GetProcessTimes`. Windows CPU accounting on this machine has coarse increments, typically 15.625 ms. `QueryProcessCycleTime` supplies an additional counter. Scheduling and system load can vary between runs. Millisecond-scale differences here should be treated as noise. The peak process working set includes program code, runtime, static buffers, stack and resident system pages. It excludes the separate compiler process. Wall time includes launcher and polling overhead.

## Reproduce

From the repository root in PowerShell with a release compiler, Zig and Python 3 installed, run the following command.

```powershell
python bench/compare.py --rounds 11
```

The run writes `out/bench/results.json` and the four executables under `out/bench`. The temporary input file is deleted when the run finishes. The checked-in sample stays unchanged.
