# Larp 0.5.0 measurements

These are local results for 24 paired rounds in two runs of 12 on one Windows x64 machine. The baseline was extracted from the archived 0.4.0 CLI. Both versions ran identical programs on the same logical processor within each round, rotating through processors 0, 2, 4, 6, 8 and 10 and alternating order. A warmup pair precedes each case. Each program ran as a fresh process with redirected input and a captured output pipe. Every output was checked. Timings include process startup. See the [first run](windows-verify-0.5.json), [repeat](windows-repeat-0.5.json), [compiler profiles](windows-profiles-0.5.json) and [harness](https://github.com/menscho/larp/blob/83e63183f85c59440118d033c2d72bf782af8072/bench/release05.py).

## Observed medians

| Workload | 0.4 wall | 0.5 wall | 0.4 CPU cycles | 0.5 CPU cycles | 0.4 peak RAM | 0.5 peak RAM |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Print 50,000 numbers | 145.13 ms | 5.32 ms | 219.60 M | 8.46 M | 3.24 MiB | 3.25 MiB |
| Read two 4 MiB blocks with a live 16-byte buffer | 7.96 ms | 7.07 ms | 18.85 M | 15.34 M | 11.25 MiB | 7.25 MiB |
| Fill and sum 1,048,576 unsigned values | 7.61 ms | 4.78 ms | 17.29 M | 8.17 M | 11.24 MiB | 4.24 MiB |
| Count LF over 16 MiB | 7.73 ms | 7.62 ms | 16.82 M | 16.33 M | 3.30 MiB | 3.31 MiB |

Peak RAM is the Windows process peak working set. CPU cycles come from QueryProcessCycleTime. Wall times varied substantially. Printing ranged from 24.95 to 220.21 ms on 0.4 and 4.55 to 18.56 ms on 0.5. In an [earlier trial](windows-release-0.5.json) before the final branch-type fix, the unchanged 0.4 compiler produced a much faster printing baseline of 25.29 ms versus 4.64 ms on 0.5. That trial gave a 5.4-fold improvement. Treat the size of the gain as highly sensitive to pipe scheduling. The line counter ranged from 5.94 to 18.20 ms and 6.10 to 19.83 ms respectively. Its newer speed build took 1.4% less time at the median. These samples do not establish a general line-counting speedup.

| Workload | 0.4 executable | 0.5 executable | 0.4 buffer payload | 0.5 buffer payload |
| --- | ---: | ---: | ---: | ---: |
| Print | 1,536 B | 2,560 B | 0 | 8 KiB stdout |
| Interleaved buffers | 2,560 B | 3,072 B | 8 MiB + 16 B | 4 MiB + 16 B |
| Unsigned values | 1,536 B | 1,536 B | 8 MiB | 1 MiB |
| LF | 2,048 B | 3,072 B | 64 KiB | 64 KiB |

The printing result includes both batching and the cost of an extra output buffer. In the unsigned case every store was the literal 255. The compiler selected byte storage and preserved the original unsigned 64-bit load type. Larger or unproven stores retain wider storage. Dispatch and buffering can increase the generated file size. Compare `--opt size` when distributing to constrained systems.

## Builds and agent requests

| Operation | 0.4 median | 0.5 median |
| --- | ---: | ---: |
| Edit a constant input to a square function | 166.41 ms | 11.25 ms |
| Unchanged rebuild of that program | 11.61 ms | 11.36 ms |
| Change a threshold in a stdin counter | 194.78 ms | 188.62 ms |
| 2,046 validation requests on six examples | 21.80 ms | 22.95 ms |
| Validation cycles for the whole batch | 69.04 M | 68.29 M |

The constant program qualified for direct Windows emission. Edited-build times ranged from 147.66 to 236.72 ms on 0.4 and 9.44 to 15.26 ms on 0.5. Changing the stdin program still invokes Zig. Unchanged builds exceeded the proposed 5 ms median goal. A fresh server averaged 11.22 microseconds per validation using the median batch time. The agent editor can retain function bodies between requests, including when generating C. Native object linking remains a full operation.

The digest index finished at 1,024 bytes. No object files or compiler work directories remained under the harness directory. Zig's shared caches live separately and were outside this count.

| Compiler | Executable | Median CPU cycles for 2,046 validations in the profile trial |
| --- | ---: | ---: |
| 0.4 standard | 712 KiB | See baseline trial above |
| 0.5 standard | 927.5 KiB | 65.54 M |
| 0.5 compact | 808.5 KiB | 82.02 M |

The compact compiler saves 119 KiB and used about 25% more cycles in this separate paired profile trial before the final branch-type fix. Both exceed the proposed 600 KiB goal. The direct hello program remains 1,536 bytes. The counter remains 3,584 bytes. Advanced desktop examples load additional OS services. Dashboard measured 9,216 bytes and Studio 11,776 bytes in speed mode. Opening hidden windows used roughly 10 to 12 MiB of working set. A 500 ms idle sample can miss timer activity entirely.

## Reproduction and verification

These commands describe the 0.5 build. The comparison script is preserved in Git at `83e6318`. Use the original release compilers for a historical comparison.

```powershell
cargo test --release --locked
cargo build --release --locked
Copy-Item -LiteralPath target/release/larp.exe -Destination larp.exe
cargo build --profile small --locked
python -B bench/release05.py --original out/larp-0.4.0-cli-windows-x64.zip --output run1.json
python -B bench/release05.py --original out/larp-0.4.0-cli-windows-x64.zip --output run2.json
python -B tools/test_direct.py
python -B tools/test_release05.py
python -B tools/test_release04.py
python -B tools/test_streams.py --avx2
python -B tools/test_pe.py
python -B tools/test_ui.py
python -B tools/test_aes.py
python -B tools/test_targets.py
```

Supply an archived 0.4 compiler ZIP for the baseline and choose available processor numbers with `--cpus`. The AVX2 variant needs a compatible CPU. The credential round-trip is opt-in via `--vault` and creates and removes a random Windows test credential. AES interoperability requires Python's cryptography package. Target verification uses WSL Ubuntu and Node WASI. Intel and ARM macOS verification checks headers only. Windows integration checks cover loopback HTTP, compression, file I/O, SQLite, picker cancellation, bitmap loading, drop registration, timers, background computation and closing multiple windows. Real HTTPS servers, a physical file drop, notification icon interaction and hardware selection for Direct2D remain outside this run.
