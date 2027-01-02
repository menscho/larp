<img src="assets/larp.png" width="100" alt="Larp winged L">

# Larp 0.6.0

Larp is a small, experimental native language for agents that write programs, check them and repair them. It has two forms. The [plain form](docs/plain.md) is Python syntax with inferred types, and a model needs only a [two-line card](docs/card.md) for it. In the prefix form every operation is one form, and the whole language fits on [one page](docs/prefix.md).

```larp
(dict d 50000) (buf n u64 50000)
(for w (words) (+= (get n (slot d w)) 1))
(for i 0 (len d) (print (key d i) " " (get n i)))
```

This counts every word on standard input. The compiler reports the memory of a program before it runs, and the most it can grow to. Individual [heap objects](examples/objects.larp) use unique or shared ownership with automatic cleanup. A failed check stops the program with a code and a source position.

## Try it

The Windows x64 release archive includes `larp.exe`. From a fresh Git checkout, install Rust, the MSVC build tools and the Windows SDK, then build the compiler in PowerShell.

```powershell
cargo build --release --locked --jobs 4
Copy-Item target/release/larp.exe larp.exe
```

From the project root, try the following commands.

```powershell
"b a b c a b" | .\larp.exe run examples/words.larp
.\larp.exe check examples/ratio.larp --json
.\larp.exe test examples/range.larp
.\larp.exe build examples/words.larp --native -o out/words.exe
.\larp.exe doc slot
```

On Linux x64, build the compiler with Rust and run it from the checkout.

```sh
cargo build --release --locked
printf 'b a b c a b\n' | target/release/larp run examples/words.larp
target/release/larp build examples/lf.larp -o out/lf
printf 'one\ntwo\n' | out/lf
```

The compiler is one file and needs no other tool, neither a C compiler nor a linker. A finished program needs nothing but the operating system.

## Working with an agent

1. Give the model the [card](docs/card.md), or the [page](docs/prefix.md) about the prefix form, which the editing protocol needs. `larp doc NAME` explains one operation, `larp spec` prints the full [contract](docs/spec.json).
2. Keep one `larp serve` process. `open` takes the program, `apply` changes functions, runs the program and compares results in one request. See [the protocol](docs/guide.md#editing-with-an-agent).
3. Build the final program with `larp build`.

For small edits, [replace a unique substring and check multiple examples](docs/guide.md#change-text-and-check-examples-in-one-request). An example failure keeps the last working revision. The [release goals](docs/QUALITY.md) describe how to evaluate the agent workflow, performance and compatibility.

```json
{"id":2,"op":"apply","base":"1c4889a22e490e83","edits":[{"put":"(fn scale ((x u64)) u64 (* x 4))"}],"run":{"stdin":""},"diff":true}
```

The evaluator runs programs with limits on steps, output and storage, and only if they use standard input, output and arguments. Use a separately isolated environment to execute native code from sources that you do not trust.

## Measurements

These historical **0.6** measurements used the Clang backend. See the [current native comparison](bench/CURRENT.md) for the built-in generator and the new local model benchmark checks. The release ran on one Windows computer against Rust 1.101, Zig 0.17.1 and Blood 0.0.28. Lower is better, except for accepted stages.

| Task | Measure | Larp | Rust | Zig | Blood |
| --- | --- | ---: | ---: | ---: | ---: |
| Count the words in 34 MB | Million cycles | 258 | 487 | 273 | 507 |
| | Peak memory MiB | 4.9 | 71.1 | 39.0 | 71.7 |
| | Executable KB | 5.6 | 126.5 | 597.5 | 147.5 |
| Sort 4 million integers | Million cycles | 191 | 207 | 604 | 1,584 |
| One million Collatz runs | Million cycles | 94 | 152 | 148 | 153 |
| Count lines in 256 MB | Million cycles | 125 | 133 | 126 | 134 |
| 28 pilot stages by a small model | Accepted | 27 | 26 | 28 | 21 |
| | Tokens per accepted stage | 6,490 | 2,642 | 4,085 | 22,166 |

- Larp was ahead in 13 of 14 programs, in several by only a few percent. Rust was 8% faster at a digit parser written byte by byte. Zig took part in 6 programs.
- After an edit, `larp run` shows the output in about 8 ms and an open server in 0.05 ms. Version 0.5 needed over 200 ms. An optimized build takes 65 to 82 ms.
- Models know Rust and Zig from training, and they need fewer tokens there. The Larp result is from a second run, after changes that the first one suggested.
- The compiler is a single file of 1.48 MB.

The [report](bench/RELEASE06.md) has the method, all results, the missed goals and the limits of these numbers.

## Programs

| Source | Demonstrates |
| --- | --- |
| [words](examples/words.larp) | The most frequent words, with a dict and a sort |
| [calc](examples/calc.larp) | Expressions as trees, with recursion and a simplifier |
| [lisp](examples/lisp.larp) | A small interpreter with functions |
| [grep](examples/grep.larp) | Patterns that compile to a program, in linear time |
| [route](examples/route.larp) | The shortest route, with a generic priority queue |
| [maze](examples/maze.larp) | Breadth-first search on a grid of any size |
| [sudoku](examples/sudoku.larp) | Backtracking that finds more than one solution |
| [huffman](examples/huffman.larp) | Codes from a heap of trees, with a round trip |
| [bignum](examples/bignum.larp) | Exact numbers of any size |
| [index](examples/index.larp) | The words of a text with their lines |
| [report](examples/report.larp) | Quoted CSV fields, groups and a sort by a condition |
| [csv](examples/csv.larp) | Parse and rewrite CSV records including quoted newlines |
| [stats](examples/stats.larp) | Mean and deviation of decimal numbers with checked parsing |
| [dashboard](examples/dashboard.larp) | Timed CPU and RAM readings with native meters |
| [studio](examples/studio.larp) | Native views, vector drawing and background computation |
| [imports](examples/imports.larp) | Shared local functions and tests |
| [ratio](examples/ratio.larp) | Record arguments and checked results |
| [json](examples/json.larp) | Read and decode one JSON string |
| [parallel](examples/parallel.larp) | Threads over a range and over a buffer |
| [counter](examples/counter.larp) | Stateful native buttons and an output field |
| [fingerprint](examples/fingerprint.larp) | Unicode text, SHA-256 and random bytes in a native app |
| [sealed](examples/sealed.larp) | Authenticated encryption and decryption |
| [sha256](examples/sha256.larp) | One digest over an entire byte stream |
| [token](examples/token.larp) | Random bytes and hex output |
| [filter](examples/filter.larp) | In-place transformation of selected bytes |
| [slow](examples/slow.larp) | Tested request threshold |
| [add](examples/add.larp) | Streaming sum of decimal integers |
| [bytes](examples/bytes.larp) | Sum of raw byte values |
| [lf](examples/lf.larp) | Streaming LF count |
| [pipe](examples/pipe.larp) | Byte-for-byte copy with 16 KiB of scratch |
| [range](examples/range.larp) | Sum of squares with embedded tests |
| [hello](examples/hello.larp) | Functions, embedded test and output |
| [numbers](examples/numbers.larp) | The same sum with 8 KiB of scratch space |
| [sum](examples/sum.larp) | Implementing a decimal parser by hand |
| [lines](examples/lines.larp) | Zero-copy slices and an explicit memory budget |
| [large file counter](bench/lines_fast.larp) | The same count using `count_eq` and 512 KiB to reduce reads |
| [copy](examples/copy.larp) | Binary stdin and stdout including NULs |
| [scale](examples/scale.larp) | Exclusive writes, shared reads and floating-point reduction |
| [sieve](examples/sieve.larp) | Fixed storage, nested loops and counting primes |
| [odd-only sieve](bench/sieve_fast.larp) | Marks only odd numbers |
| [Collatz](bench/steps_fast.larp) | Skipping consecutive divisions using `ctz` |

## Limits

- Larp is experimental. Version 0.6 changes some results of 0.5, see the [changes](CHANGELOG.md).
- Functions can be generic. There are no closures or generic structs. [Single-file packages](docs/guide.md#locked-single-file-libraries) use a separate lockfile tool. `(release xs)` clears a list and can return pages on Windows and Linux x64. Its addresses stay reserved.
- A dict cannot shrink and has no secret hash seed.
- Native targets are Windows x64, Linux x64 and ARM64, and macOS x64 and ARM64. WASI programs share up to 4 GiB of linear memory for static data, buffers and recursive calls.
- Encryption uses Windows CNG. Larp's bindings have had no independent security review.
- Byte budgets cover buffers. Code, stacks, graphics objects and system libraries come on top.

The Rust frontend checks names, types, borrows and effects. From there a program goes to the evaluator or to the built-in generator for x64, ARM64 and WebAssembly. See the [language reference](docs/language.md), the [guide](docs/guide.md) and the [benchmarks](bench/README.md).

## Development

Rebuild and check everything with Rust, the MSVC build tools, the Windows SDK and Python.

```powershell
.\tools\build.ps1 -Test
cargo fmt --check
cargo clippy --release --all-targets --locked -- -D warnings
python tools/host.py --check
python tools/fuzz.py --backend eval fast --count 20000 --seed (Get-Random) --jobs 4
python tools/test_edits.py
python tools/test_diff.py
python tools/test_direct.py
python tools/test_streams.py
python tools/test_pe.py
python tools/test_ui.py
python tools/test_release04.py
python tools/test_release05.py
python tools/test_targets.py
python tools/agent.py
```

`tools/fuzz.py` compares random programs with [an independent model](tools/reference.py) of the language. `python tools/host.py` compiles the C sources of the runtime into the objects that the compiler links. Rebuilding or checking those files and running the Clang comparison in `bench/codegen.py` require [Zig](https://ziglang.org/download/) 0.16. `python tools/test_aes.py` needs the Python `cryptography` package, `tools/test_targets.py` uses WSL and Node. `tools/build.ps1 -Small` also makes a smaller and slower compiler.

The [VS Code extension](editors/vscode) has highlighting, snippets, diagnostics, completion, hover and local definitions. See [editor setup](docs/guide.md#editor-support). Install `out/larp-language.vsix` with “Extensions → Install from VSIX”. Repackage it from `editors/vscode` with `npx --yes @vscode/vsce@3 package --no-dependencies --skip-license --allow-missing-repository --out ../../out/larp-language.vsix`. Then run `python tools/package.py` and `python tools/test_package.py` for the release archives.

The [transparent mark](assets/larp.png) was made with an image generator using [this prompt](assets/prompt.txt). [tools/icon.ps1](tools/icon.ps1) packages the [Windows icon](assets/larp.ico) and editor PNG.
