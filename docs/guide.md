# Using Larp

The compiler keeps the existing prefix syntax. Type declarations come first, followed by functions, tests and an optional script. `larp doc NAME` prints a single entry from the [embedded contract](spec.json). Run `larp check examples/ratio.larp --json` for function signatures and resource estimates.

## Values and modules

```larp
(struct Reading (total u64) (samples u64))
(result Average u64)
(enum Status ready busy)

(fn average ((r Reading)) Average (!)
  (if (== (field r samples) 0)
    (err Average 1)
    (ok Average (/ (field r total) (field r samples)))))

(test ready (== (variant Status ready) (variant Status ready)))
(let r (average (new Reading 84 2)))
(if (is_ok r) (print (unwrap r)) (print (error r)))
```

Structs are immutable values with up to 64 scalar fields. `new` uses declaration order. Named values can be stored in local variables and passed into and returned from functions. Enum tags compare only within their declared type. Result types carry either a scalar or a `u64` error code. Using `unwrap` on failure or `error` on success traps with `R_RESULT`. Struct fields, result payloads and buffer elements currently take primitive scalars. Use read-only or writable parameters for bulk data.

A source file can begin with `(import "library.larp")`. Resolution is relative to each importing file. Canonical files stay under the entry directory, load once and share one namespace. There are limits of 32 levels including the entry file, 256 files and 4 MiB combined. Cycles, missing files and imported top-level actions fail. Use trusted source directories. Commands taking stdin and the JSON Lines server accept self-contained programs only. `larp compact examples/imports.larp` emits the combined program. A diagnostic inside an imported file names that file, its line and its column. Runtime positions after import expansion refer to the combined UTF-8 bytes.

## UTF-8, JSON and files

```larp
(let doc "{\"label\":\"Hello, \\u03bb\"}")
(buf raw u8 256)
(buf message u8 256)
(let end (json_get doc "label" raw))
(assert (<= end (len raw)))
(let n (json_unquote (slice raw 0 end) message))
(assert (<= n (len message)))
(write message n)
```

A string literal is usable wherever a read-only byte view is expected. `(let text "hello")` gives it a name. `len` measures bytes. `utf8_valid` checks encoding and `utf8_len` counts Unicode scalar values. `text_eq` compares bytes, including embedded zeroes, without normalization. `copy` takes source then destination, returns bytes copied and traps if space is insufficient. Use `write` to output a text view without a newline.

For the following counted operations, **check the returned count against the destination capacity before using any output**. The error value is `18446744073709551615`. Errors may leave a partially written prefix. Use separate input and destination buffers. `utf8_len` also returns this error on malformed input.

| Operation | Behavior |
| --- | --- |
| `(json_valid data)` | True for one complete UTF-8 JSON value within the nesting limit of 64 |
| `(json_get data key dst)` | Copy a raw JSON token for a unique key of the outer object. Missing or duplicate requested keys fail |
| `(json_quote data dst)` | Encode one UTF-8 string including surrounding quotes |
| `(json_unquote data dst)` | Decode one JSON string including escaped Unicode pairs |
| `(file_read path dst)` | Read a whole file into a fixed destination |
| `(file_write path data)` | Create or truncate the file, returning a Boolean. A write failure can leave a partial file |
| `(dir_create path)` | Create one directory, returning a Boolean |
| `(dir_list path dst)` | Write newline-terminated UTF-8 entry names in OS order |
| `(compress data dst)` and `(decompress data dst)` | Encode or decode a Windows XPRESS buffer |
| `(http_get "https://example.org/" dst)` | Read a successful 2xx response body. Redirects and cookies are disabled |

Files and directories use `fs` and bounded UTF-8 paths converted to at most 1,024 UTF-16 units. HTTP GET uses `net`. URLs are literals with an ASCII hostname, optional port and escaped path. The default HTTPS verification behavior is retained. The API has no custom headers, authentication or request bodies. Treat responses and files as untrusted input. The [WinHTTP request interface](https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpopenrequest) and [compression API](https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-compress) supply these services.

### SQLite and credential storage

```larp
(print (sql_i64 ":memory:" "select ? + 2" 40))
```

`sql_i64` uses the system copy of WinSQLite3 and the `fs` effect. Each call opens a database, prepares one SQL literal, optionally binds one `i64` parameter, steps the statement, then releases the handle. It returns the first integer column of the first row or the changed-row count when the statement finishes without rows. A failure traps with `R_SQLITE`. Use a file path for persistence across calls. No connection or transaction spans calls.

`key_save`, `key_load` and `key_remove` use the `vault` effect. The [Windows Credential Manager API](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew) stores generic credentials under `Larp/NAME` for the current Windows user with local-machine persistence. Saving an existing name replaces the credential. Use a distinct application-specific name, supply 1 to 512 bytes, check every Boolean return and wipe working buffers after use. A failed read or length mismatch clears the entire destination. Other processes running as the same user may have access. These bindings have no independent security audit.

## Tasks and desktop programs

```larp
(fn square ((x u64)) u64 (!) (* x x))
(print (parallel_sum square 1 101 4))
```

`parallel_sum` splits a half-open range into contiguous pieces and joins all workers. The optional worker count includes the caller and ranges from 1 to 16, default 4. Each worker function takes and returns `u64`. It must be free of external effects and declared scratch buffers throughout the call graph. The launch requires `task`. Results add modulo 2^64. The first failing worker to trap can terminate the program. Prefer ordinary `sum` for small ranges or deterministic trap order. Thread creation can cost more than a short loop.

[Dashboard](../examples/dashboard.larp) shows timers and system readings. [Studio](../examples/studio.larp) uses a native list, tree, table, a static vector drawing and a background calculation.

```larp
(app "Dashboard"
  (size 620 330)
  (theme dark)
  (column
    (text "Processor usage")
    (meter cpu (sys_cpu))
    (text "Memory usage")
    (meter ram (sys_ram))
    (button "Exit" (close)))
  (every 1000 (refresh)))
```

- `app` adds resizing, horizontal rows and vertical columns to the small `window` dialog. `size` takes initial outer dimensions in pixels. Widths and positions follow the client area. Keep enough room for the text and the configured display scaling. Themes accept `dark`, `light` or two RGB integers. Windows can retain system colors on individual controls.
- `meter` accepts 0 to 100 or a system reading. `refresh` updates meters. The first CPU sample is zero. `every` uses one periodic timer per window with a minimum interval of 10 ms. Without timers or pending work the event loop blocks.
- `list`, `tabs`, `tree` and `table` accept named controls and string items. Tabs select an index, tree items are children of the first item, and table rows use `|` between cells with headers first. Use `(on id ...)` and `(selection id)` to handle a selection. The missing index is `UINT64_MAX`.
- `(image id "path.bmp")` loads a bitmap with the `fs` effect. `canvas` accepts literal lines, rectangles and ellipses with RGB fills. [Direct2D](https://learn.microsoft.com/en-us/windows/win32/api/d2d1/nf-d2d1-d2d1createfactory) chooses the rendering device. Each canvas keeps its factory and target across paints and supplies a GDI backing image for capture and fallback.
- `(open_file dst)` and `(save_file dst)` return the length of a selected path in UTF-8 bytes. Zero means cancellation or a dialog error. The caller performs the actual file operation. `(on_drop path ...)` exposes the first dropped file path as a borrowed view. `(tray "Tooltip")` registers a notification icon. Minimize to hide and click the icon to restore.
- `(start_job square 144)` starts a scalar worker and returns false when busy or unavailable. Pair it with `(on_result value (show result value))`. The UI thread processes the result. Closing waits for pending work, so use terminating jobs. Long operations in regular handlers still block window interaction.
- `(windows (app "A" ...) (app "B" ...))` shares one event loop among up to 16 dialogs. The group ends when all close. Nested window creation in handlers is rejected.

## Editing with an agent

`larp serve` holds one document and answers one JSON line per request.

```json
{"id":1,"op":"open","source":"(fn scale ((x u64)) u64 (* x 3)) (fn total ((a u64) (b u64)) u64 (+ (scale a) (scale b))) (print (total 1 2))","reply":"brief"}
{"id":2,"op":"apply","base":"REV","edits":[{"put":"(fn scale ((x u64) (k u64)) u64 (* x k))"},{"put":"(fn total ((a u64) (b u64)) u64 (+ (scale a 3) (scale b 3)))"}],"run":{"stdin":""}}
{"id":3,"op":"apply","base":"REV","edits":[{"put":"(fn total ((a u64) (b u64)) u64 (+ (scale a 3) (scale b 4)))"}],"diff":true}
```

- `open` returns a revision `rev`. `apply` names the revision that it edits as `base`. An edit is `{"put": definitions}`, `{"drop": name}` or `{"script": statements}`. All edits of a request apply together or not at all, so a new signature and its callers can change at once. An old base gives `E_STALE` with the current revision. Repeating the last request is safe.
- The reply lists the changed names and only those effects and sizes that changed. Its length does not depend on the size of the program. Budgets given to `open` stay in force.
- `run` evaluates the edited program with the given `stdin` and `args` and returns its output, exit status and trap. With `"tests":true` it runs the tests. The evaluator covers programs with the effects `in`, `out` and `args`. It names the operation if it declines one, and it stops at limits on steps, output and storage.
- `diff` compares each changed pure function that takes scalars with its previous version on up to 512 inputs. It returns a small input with the old and the new result, or `same` with the number of inputs that agreed. Agreement on samples is no proof.
- A failed edit leaves the document intact. `patch` replaces a single function and keeps the reply format of 0.5.

On the command line, `larp eval FILE` runs a program in the evaluator, and `larp diff OLD NEW` compares two files and exits with 1 if results differ. `larp gentests FILE` writes tests that record the results each pure function has now. Review them before you keep them, since they also record mistakes.

`larp optimize FILE --json` shows actual reuse and transformation counts plus compact source and shorter assignments. `tokens_saved` counts Larp lexical tokens, independent of model tokenization. A diagnostic may include a `fix` with validated replacement text and zero-based UTF-8 byte offsets. Review changes for intent. The compiler does not rewrite files.

## Compilation and resource controls

Larp has three ways to produce machine code.

| Backend | Used by | Needs Zig |
| --- | --- | --- |
| Built-in x64 generator | `run` and `build --backend fast` on Windows and Linux x64, default `build` on Linux x64 | No |
| Optimizer, C11 through Clang | Optimized builds and programs that the generator does not cover | On Windows |
| Direct writer | Windows x64 `build` for closed programs with constant output | No |

The generator turns a typed program into x64 code in the compiler's process. It checks the same errors, prints the same bytes and traps at the same positions as the optimizer, and its code is slower. It covers the portable core. Windows services, UI, encryption and workers go to the optimizer. `larp test` uses the evaluator where it can.

On Windows x64, automatic builds can embed the output and exit status of a closed program. `--backend fast` always generates code, so that tests reach the generator. After type and effect checking the evaluator gets 200,000 steps, 1 MiB of storage and 64 KiB of output. Input, external services, stderr, traps or exceeded limits keep the ordinary code path. `--backend direct` requires eligibility. `--backend cc` forces the optimizer. The built-in linker writes separate code and read-only sections with [PE metadata](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) and an [x64 unwind record](https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64) for the entry point. The general Windows backend needs a full Zig distribution, including its Windows headers.

```powershell
.\larp.exe optimize examples/ratio.larp --json
.\larp.exe run examples/parallel.larp --timeout-ms 2000 --max-output 1024
.\larp.exe build examples/json.larp --target wasm32-wasi -o out/json.wasm
.\larp.exe build examples/ratio.larp --target linux-x64 -o out/ratio-linux
```

Host, `linux-x64`, `linux-arm64`, `macos-x64`, `macos-arm64` and `wasm32-wasi` are build targets. The compiler writes static Linux ELF files, ad-hoc signed Apple silicon executables and WASI modules directly. On Linux ARM64, `run` executes in anonymous memory. On Apple silicon it runs a temporary signed file. The `macos-x64` target uses Zig. The portable core includes numeric programs, text, JSON, named types and modules. OS services, UI, CNG and workers currently require Windows. A platform mismatch returns `E_PLATFORM`.

On Linux x64, `run` loads the generated code into anonymous memory and makes code pages executable and read-only. The program inherits standard streams. Linux reports the low byte of a process exit status. The `serve` protocol keeps all 32 bits. For `--backend cc`, `--native`, `--opt` and the full test suite, set `CC=clang`. GCC can reject the AVX-512 decimal scanner with `--native`.

- `--max-bytes` limits reachable declarations before reuse and narrowing. `--max-storage` limits planned buffer payload including optional stdout staging. Use `static_bytes` for this combined estimate. System-managed allocations, stack, thread resources, alignment, code and metadata are outside both limits.
- Consecutive safe element-wise maps can share a pass. Literal stores can narrow unsigned storage. A complete constant overwrite can avoid zeroing. A private copy immediately written to stdout can use the original bytes. All transformations have conservative eligibility rules.
- Repeated redirected output uses 8 KiB when the storage limit permits. Consoles stay immediate. Input, traps, normal termination and `(flush)` drain stdout. Use `flush` at interactive pipe boundaries. Desktop and worker programs use direct writes. `--max-output` limits stdout bytes and traps with `R_OUTPUT` before a write that exceeds the limit.
- `--timeout-ms` applies to the child execution of `run` or `test` after compilation. A timeout ends the child and reports `E_TIMEOUT`. These settings provide resource controls. Run untrusted programs in a separately isolated environment.

## Compatibility

This release remains experimental. The 0.4 and 0.5 test suites and bundled programs provide the compatibility baseline. New built-in names give way to user functions of the same name. Static layout, diagnostic suggestions, timing and native binary layout may change. The 1.0 compatibility contract, production readiness, full native incremental linking and runtime coverage on macOS remain open.
