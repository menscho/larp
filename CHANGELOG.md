# Changes

## Next

**Compiler**

- No part of Larp needs Zig, Clang or a linker any more. `build` uses the built-in generator for every program, including windows, encryption and services.
- `--opt`, `--backend cc`, `larp emit` and `LARP_ZIG` are gone, and so are the macOS targets, which only Zig could build.
- The build index is gone. A build leaves the output alone if it already has the right bytes.
- `storage_bytes` is exact: it includes alignment, the state of streams and one byte per `bool`. Buffers of any type can take over each other's bytes. The report no longer counts transformations of the C route.

**Language**

- `(extern "ws2_32.dll" (recv ((s i64) (to (rw u8)) (n (len to)) (flags i32)) i32))` calls a function of any Windows library. The compiler fills in lengths and the zero at the end of texts. The effect is `native`.
- `(import "std/time")` adds a module that comes with the compiler. Modules are written in Larp, and a program contains only what it uses. `std/file` opens, reads, writes and renames files of any size and lists folders. `std/net` has TCP connections. `std/http` is a web server for many connections in fixed memory on one or all cores, which refuses invalid, slow and oversized requests itself, and a client for HTTP and HTTPS. `std/sql` has SQLite databases with rows, values and transactions. `std/json` reads JSON into a flat list of nodes.
- `(parallel 6 f xs ...)` splits a buffer and runs a function on every part at the same time, with the same result as in order. Every thread has its own buffers, lists and dicts. `parallel_sum` accepts functions with buffers too, works on every target and reports the same trap each time.
- Functions can call themselves and each other, with their own buffers in every activation. 100,000 active calls are allowed, then `R_STACK`.
- `(fn most ((a T) (b T)) T ...)` works for every type. A single uppercase letter in a signature is enough.
- `(list xs T)` grows without moving, with `push`, `pop`, `append`, `resize` and `clear`. A `u8` list collects text. `(dict d)` without a size grows too.
- Lists and dicts can be parameters, as `(xs (list T))` and `(d dict)`.
- `(match k (num 1) ((add sub) 2))` selects by variant, number or character and reports missing variants.
- Variants need no prefix where their enum is expected, and print as their name.
- `(get ns i f)` and `(put ns i f v)` reach a field of an element.
- `(sort b x y (> (field x n) (field y n)))` sorts by any condition and is stable. `(text_lt a b)` orders texts.
- `if`, `cond` and `match` select texts: `(print (if ok "yes" "no"))`. `(let _ x)` drops a result.
- Buffers, lists and views hold structs, enums and results. Structs can contain other named types, and `(set (field (get ns i) f) v)` changes one field.
- `(import "std/text")` adds byte-view helpers: `text_starts`, `text_ends`, `text_find`, `text_has`, `text_lower`, `text_upper`, `text_trim`, `text_trim_start`, `text_trim_end`, `text_repeat`, `text_pad_left`, `text_pad_right`, `text_replace`, `text_count`, `text_equal_ignore_case`, `text_index_of_any` and `text_has_any`. It needs no effect and works on every target.
- `(import "std/list")` adds generic list helpers: `list_first`, `list_last`, `list_index`, `list_contains`, `list_sum`, `list_min`, `list_max`, `list_reverse` and `list_clear`.
- `(has b v)` tests a buffer for a value, `(swap b i j)` exchanges two elements, `(first b)` and `(last b)` read the ends with `R_BOUNDS` when empty, `(inc place)` and `(dec place)` update a number in place, and `(unwrap_or r d)` takes the success payload or the default.
- `(assert_eq a b)` and `(assert_ne a b)` compare two values with one form and trap with `R_ASSERT_EQ` or `R_ASSERT_NE`, like `(assert (== a b))` and `(assert (!= a b))`.
- `(zero b)` fills a writable buffer with zero in one call. `(clamp x lo hi)` is `(min (max x lo) hi)` and keeps the type of `x`. `(is_err r)` is the opposite of `(is_ok r)`.
- Small fold edges are now total: `(min a)` and `(max a)` return `a`, `(and)` is true, `(or)` is false, and `(and x)` and `(or x)` return the operand.
- A group of mutually recursive functions may now hold more than 128 names, as the runtime always allowed. The static limit of 128 still applies to a chain of distinct calls; the recursive analyzer's own stack bound is 2,048.
- `(let x u64 5)` and `(var n i64 0)` are written out as `(let x (u64 5))` and `(var n (i64 0))` before checking, like the other short forms. They save a pair of parentheses and make the type visible.

**Agents**

- `larp eval` and `larp test` name the file, line, column and source of a runtime trap after `CODE@BYTE`, with a one-line hint that says what the code means. `larp test --json` adds `code`, `start`, `line`, `column`, `text`, `hint` and, for a module or an imported file, `module` or `file` to each failure.
- `larp test -k TEXT` runs only the tests whose name contains the text, and `larp test --list` prints their names without running them. `serve` takes the same `filter` in `run` with `"tests":true`. Tests are independent, so up to four run at once; `--jobs N` sets that from 1 to 64, and the reply keeps source order.
- `larp test --backend fast` builds the tests and runs generated, optimized code. It stops at the first failure, but a test suite that does real work runs 2 to 4 times faster than in the evaluator, which does not optimize a closed test.
- `larp eval`, `larp test` and an explicit `serve run` run the safe optimizer before evaluating. Results and trap positions do not change, but a closed test folds and a loop keeps a shorter form, which makes many test suites 1.4 to 12 times faster without a build. The server keeps the fast path for `open` and `apply`.
- `serve` has `{"op":"list"}`, which returns every definition with its kind, name, position and, for a function or test, its parameters and result. It also has `ping` (pong and revision), `stats` (counts by kind, tests, statements, source bytes), `find` (definitions and tests whose name contains a text) and `snippet` (the usage of a form or operator, with a nearest-name suggestion).
- `larp doc NAME` and the `serve` `doc` op suggest the nearest contract topic for an unknown name. Diagnostics now carry an optional `hint` for common codes, and the alias table knows many more Rust, Zig, Python and C names.
- `larp recipes [NAME]` prints 46 copy-paste patterns from `docs/recipes.md`, and the VS Code extension has snippets and highlighting for the current forms.

**Editor**

- The VS Code extension has snippets for `assert_eq`, `assert_ne`, `clamp`, `zero`, `is_err`, typed `let`/`var`, `std/text` and `match`, with matching syntax highlighting.

## 0.6

The [report](bench/RELEASE06.md) has measurements against Rust, Zig, Blood and 0.5.

**Language**

- `(dict d 1000)` with `slot`, `find` and `key` gives every distinct text or integer a position, so counting and grouping by key take one line.
- `(+= (get b i) 1)` and the other updates change buffer elements in place.
- `lines` and `words` read text from stdin, up to 1 MiB per item by default. `(ints i64)` checks each value against a type. `for x b` visits a buffer.
- `(parse T view)` turns text into numbers, `arg` and `arg_count` read the command line.
- `print` joins several items. `(fixed x 2)` sets the decimals. `eprint` writes to stderr and `exit` ends with a status.
- `(word line 0)` and `(part line ',' 2)` cut a field out of a text without copying it.
- `+!`, `-!` and `*!` trap with `R_OVERFLOW` instead of wrapping.
- `cond`, `return`, `-=` and the other updates, `+ - * & | ^ and or min max` with more than two operands, `'a'`, `sort`, `abs`, `sqrt`, and `let` for views.
- Definitions may stand anywhere at the top level. A branch ending in `return`, `exit`, `break` or `continue` fits any type.
- Functions can take the name of any built-in operation except the core forms, for example `flush` or `window`.

**Changed results**

- Floats print the shortest text that reads back exactly. 0.5 printed 17 digits.
- `f32` literals round once. `(+ a 1.000000059604644775390625000001)` was wrong before.
- `min` and `max` ignore a NaN operand in both positions and order −0 below +0. In 0.5 the result depended on the order.
- `(f32 x)` accepts infinity. `0x-5` is an error.
- `gentests` records the results of a function. In 0.5 its tests could only notice traps.
- `(ints)` reserves 64 KiB instead of 8 KiB and reads files about 40% cheaper. `(ints 8192)` restores the old size for tight `--max-storage` limits.

**Agents**

- `open` and `apply` change several definitions at once, all or nothing, with short replies and revisions. Budgets persist.
- `run`, `larp eval` and `larp test` evaluate programs without a build. `larp diff` and `"diff":true` show a small input whose result changed.
- Diagnostics show the expected form, a likely name and up to one error per function. An error in an import names that file. A parenthesis error names the line whose layout disagrees.

**Compiler**

- `run` uses a built-in x64 generator on Windows and needs no Zig for the portable core. `build --backend fast` writes such an executable.
- The optimizing build calls Clang directly and links with Larp's own linker.
- An interrupted build leaves nothing behind after the next one.
- `tools/reference.py` models the language independently and `tools/fuzz.py` compares random programs with it.

## 0.5

See the [0.5 guide](docs/guide.md) for examples and the [benchmark report](bench/RELEASE05.md) for measurements and tradeoffs.

- The compiler can reuse gaps between live buffers, narrow proven integer stores, combine adjacent maps, skip a complete overwrite's initial clear and remove a single-use output copy. Repeated redirected writes get optional buffering. Windows selects AVX2 for eligible large byte scans.
- Closed constant programs have a direct Windows x64 path. The general Zig backend can also produce Linux, macOS and WASI executables for the portable language core.
- Use named records, enums, typed results, UTF-8 byte views, local libraries and bounded JSON operations. Windows builds also provide file and directory operations, GET requests, scalar SQLite statements, credential storage, XPRESS compression and scalar workers.
- Native desktop programs can add responsive layouts, themes, lists, trees, tables, tabs, meters, timers, multiple windows, file pickers, a tray icon, dropped files, bitmaps, Direct2D drawings and background calculations.
- The agent server accepts function edits. Check diagnostics for validated repairs. Use the advisor for optimization counts and suggested shorter expressions.

```powershell
.\larp.exe run examples/dashboard.larp
.\larp.exe run examples/ratio.larp --timeout-ms 2000 --max-output 64
.\larp.exe optimize examples/parallel.larp --json
.\larp.exe doc json_get
.\larp.exe gentests examples/slow.larp
.\larp.exe build examples/json.larp --target wasm32-wasi -o out/json.wasm
```

## 0.4

Build a standalone Windows app with native controls. The button handler can update ordinary Larp variables. Windows waits for input between events.

```larp
(var n 0)
(window "Larp Counter"
  (label title "Completed tasks")
  (output total "0")
  (row (button add "&Add one") (button reset "&Reset"))
  (on add (+= n 1) (show total n))
  (on reset (set n 0) (show total n)))
```

```powershell
.\larp.exe run examples/counter.larp
.\larp.exe build examples/fingerprint.larp -o out/fingerprint.exe
.\larp.exe build examples/fingerprint.larp --opt size -o out/fingerprint-small.exe
```

The [fingerprint app](examples/fingerprint.larp) computes SHA-256 over UTF-8 input or displays 32 random bytes. The [sealed message example](examples/sealed.larp) uses Windows CNG for authenticated AES-256-GCM encryption and decryption with a fresh demo key. See the [API limits and key handling notes](docs/language.md#cryptography) before using these primitives in applications.

- Build the same file to the same output again to reuse matching native code. `up_to_date` in the build report indicates a hit. `--fresh` bypasses the index. Run and test always build into temporary directories.
- Zig's intermediate C objects now live inside the temporary build directory. Shared import libraries remain reusable. The compiler can remove an unused 512-byte block from compatible Windows executable headers.
- Reuse fixed storage after the last statement that references a buffer. Use `check --json` to see the reduction and `--max-storage` to enforce it.
- Count matches in a stream or range with `count`. Search using `find_eq`. Transform and compact writable slices in place with `map` and `filter`. For example, `(print (count ms (ints) (>= ms 200)))` counts requests taking at least 200 ms.
- The [0.4 measurements](bench/RELEASE04.md) cover build latency, retained files, process memory, CPU cycles, program sizes and compiler costs on one Windows machine.

## 0.3

- Write statements directly after functions and tests. The compiler supplies a zero exit status. Explicit `main` still works.
- Sum a range, stream or buffer with `sum`. Use `(+= total x)` to update a variable and `(write b)` to write all of a byte slice.
- Stream input with `(ints)` or `(chunks)`. Their default capacities are 8 KiB and 64 KiB. No intermediate collection is built.
- Buffer storage can be reused across disjoint scopes and functions. `--max-bytes` limits declarations and `--max-storage` limits storage after reuse. See both counts with `check --json`.
- `serve` accepts the new `validate` operation for short success replies. Failures still include the full diagnostic.
- Windows executables share alignment space across read-only sections. Byte sums can use vector instructions, including in existing loops.

See the [0.3 measurements and tradeoffs](bench/EFFICIENCY.md) for executable sizes, peak RAM, cycles, token counts and the 0.3 Rust and Blood comparison.

## 0.2

- Boolean buffers use one bit per element. A 16,777,216-element sieve now needs 2 MiB of flags. The compiler can mark or skip multiple flags at once.
- `count_eq` and simple counting loops can scan bytes with SIMD. `for_u64` parses unsigned decimal input directly from a reusable buffer.
- `popcnt`, `clz` and `ctz` work at the operand's bit width. In speed builds the compiler can interleave independent scalar loops on one core.
- The checker borrows tokens from the source and skips C generation for diagnostics and compact source. The JSON report includes `packed_bool_elements`, `byte_count_ops` and `batch_ops`.

The [0.2 comparison with Rust and Blood](bench/COMPARISON.md) records the previous release.
