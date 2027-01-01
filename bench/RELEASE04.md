# Larp 0.4.0 on Windows x64

Unchanged builds took about 10.5 ms for all three examples. The [line counter](../examples/lf.larp) fell from 476.3 ms to 10.6 ms. With the destination removed, it took 230.0 ms. The same program counted line feeds in a 128 MiB file with 55% fewer process cycles. The smallest example, hello, showed no first-build speedup.

These results compare the workspace's 0.3.0 and 0.4.0 compilers on one Ryzen 5 7500F running Windows 11 build 26300 with Zig 0.16.0. All numbers are local observations. The [earlier Rust and Blood experiments](EFFICIENCY.md) use other workloads and builds. [Raw measurements](windows-release-0.4.json) include every timed sample.

## Builds and files left on disk

Each pair starts a new compiler process twice. The first call has no destination file. The second keeps the output and uses the same input and options. Both include process startup. One warm-up pair per program and version populates separate Zig cache directories. These are warm toolchain measurements. Rows show medians of ten subsequent pairs per version, alternating which version runs first. The harness checks the output and build report outside the timed interval.

| Program | First 0.3 | First 0.4 | Unchanged 0.3 | Unchanged 0.4 | EXE bytes 0.3 | EXE bytes 0.4 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Hello](../examples/hello.larp) | 207.2 ms | 209.7 ms | 208.9 ms | 10.5 ms | 2,048 | 1,536 |
| [Count LF](../examples/lf.larp) | 476.1 ms | 230.0 ms | 476.3 ms | 10.6 ms | 2,560 | 2,048 |
| [Add integers](../examples/add.larp), `--native` | 546.1 ms | 270.2 ms | 549.8 ms | 10.5 ms | 4,096 | 3,584 |

Each compiler received 66 build calls including warm-ups. Before any runtime benchmarks, the harness measured logical file sizes in the two isolated cache directories. This excludes the finished executables, source tree, toolchain installation, filesystem allocation overhead and temporary files removed during the run.

| Retained after the build sequence | 0.3 | 0.4 |
| --- | ---: | ---: |
| Files | 135 | 4 |
| Object files | 66 | 0 |
| Bytes including the Larp index | 1,159,747 | 375,321 |
| Larp index bytes | 0 | 96 |

0.4 discards intermediate objects with each build directory. Zig can keep reusable platform libraries. The Larp index has room for 32 SHA-256 digests, up to 1,024 bytes. Existing global caches remain untouched. Reuse verifies the previously built output and still runs frontend checks. Code changes that invalidate a match require a complete backend build. See [the reuse conditions](../README.md#build-reuse).

Smaller generated C for vector operations reduces work for the native compiler. The linker output pass removes 512 bytes of unused header space when the [PE layout](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) permits it. The four-buffer executable below remained 3,584 bytes with both compilers.

## Native programs and agent requests

Each version runs once per pair on the same logical processor. After warm-up, 24 pairs rotate through processors 0, 2, 4, 6, 8 and 10, switching order on successive visits. Programs read the same temporary file, potentially served by the OS page cache. The harness checks each answer. Runtime programs use the default speed profile without `--native`. Process cycles include startup. Peak working set includes resident shared pages. One MiB is 1,048,576 bytes.

| Workload | Million cycles 0.3 | Million cycles 0.4 | Change | Peak MiB 0.3 | Peak MiB 0.4 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Count LF, 128 MiB | 165.10 | 74.14 | −55.1% | 3.30 | 3.30 |
| Find last byte of each 64 KiB chunk, 128 MiB | 80.14 | 77.62 | −3.2% | 3.30 | 3.30 |
| Four sequential 4 MiB buffers | 40.25 | 18.41 | −54.3% | 19.24 | 7.24 |
| Validate one program with 40,000 bindings | 63.00 | 54.42 | −13.6% | 21.07 | 18.71 |
| Validate 2,046 requests | 80.72 | 64.48 | −20.1% | 4.50 | 4.74 |
| Check 2,046 requests | 112.87 | 105.16 | −6.8% | 4.55 | 4.78 |

Each entry is a median. Cycles measure CPU work and have no direct conversion to utilization or power consumption. The small change in search time may vary with scheduling. In the four-buffer case, the compiler proves the earlier contents are dead before the next buffer starts. The declarations still total 16 MiB and the generated program reserves 4 MiB. The cycle change also includes the faster counting operation.

Each `serve` batch starts a fresh process. The harness rotates through six examples with different request comments, verifies every reply and excludes Python's own cycles. Both small-request workloads used about 0.2 MiB more resident memory in 0.4. The full `check` reply includes a new `byte_find_ops` metric, increasing batch output from 1,388,806 to 1,425,634 bytes. `validate` kept the same 43,902-byte output.

## Compiler size

The default compiler grew from 638,976 to 729,088 bytes. A separate [12-pair trial](windows-profiles-0.4.json) compares the two 0.4 compilers on the same batch workloads.

| Compiler profile | EXE bytes | Million cycles per 2,046 checks | Million cycles per 2,046 validations |
| --- | ---: | ---: | ---: |
| Default | 729,088 | 104.01 | 62.83 |
| Small | 636,416 | 136.21 | 75.30 |

The optional compiler saves 92,672 bytes and uses 31% more cycles for checks and 20% more for validations. Both compilers accept `--opt size` for programs.

## Native UI and cryptography

The [native UI test](../tools/test_ui.py) starts each app in a hidden window, drives the actual controls and checks the results. It increments and resets the counter, verifies UTF-8 hashing for empty, ASCII, Unicode and long inputs, requests random bytes and closes the window. [One observation per app and mode](windows-ui-0.4.json) follows. The idle sample spans half a second after the last interaction. A visible, active application can use more resources.

| App | EXE bytes | Peak working set MiB | Peak commit MiB | Idle cycles in 500 ms |
| --- | ---: | ---: | ---: | ---: |
| Counter, styled | 3,584 | 10.82 | 1.60 | 124,320 |
| Counter, size | 3,072 | 10.57 | 1.53 | 112,110 |
| Fingerprint, styled | 5,632 | 11.17 | 1.61 | 122,840 |
| Fingerprint, size | 4,096 | 10.82 | 1.59 | 175,010 |

Windows supplies the controls, [blocking message loop](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmessage) and [CNG cryptographic providers](https://learn.microsoft.com/en-us/windows/win32/seccng/cng-algorithm-pseudo-handles). Small executables still use OS memory and system libraries. The UI currently runs one active window and synchronous event handlers.

The [hash tests](../tools/test_release04.py) compare stream output with Python. The [AES-GCM test](../tools/test_aes.py) checks interoperability with [Python cryptography](https://cryptography.io/en/latest/hazmat/primitives/aead/#cryptography.hazmat.primitives.ciphers.aead.AESGCM) in both directions for seven message lengths from 0 to 4,000 bytes in both modes. Tag and associated-data mismatches must return false and clear the output. The experimental bindings have no independent security audit or persistent key manager. See [cryptography and key handling](../docs/language.md#cryptography).

## Reproduce

Run from the root with Windows x64, Zig, Rust and Python. Supply a separate 0.3.0 compiler via `--old` if it is elsewhere. Adjust the logical processor list for the machine. The optional AES test requires the Python `cryptography` package. The default benchmark output paths are under `out/compare`.

```powershell
.\tools\build.ps1 -Test
cargo build --profile small --locked
python -B bench/release04.py --old target/baseline/larp-0.3.0.exe --rounds 24 --build-rounds 10 --cpus 0 2 4 6 8 10
python -B bench/profiles04.py --rounds 12 --cpus 0 2 4 6 8 10
python -B tools/test_ui.py
python -B tools/test_release04.py
python -B tools/test_aes.py
python -B tools/test_pe.py
python -B tools/test_streams.py --avx2
```

Use `--avx2` only on processors that support it. The scripts use temporary directories for generated test programs.
