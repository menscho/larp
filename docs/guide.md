# Using Larp

The compiler keeps the existing prefix syntax. Definitions and top-level statements may be interleaved. The statements run in source order. `larp doc NAME` prints a single entry from the [embedded contract](spec.json). Run `larp check examples/ratio.larp --json` for function signatures and resource estimates.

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

Structs are values with up to 64 fields, each a scalar or an earlier named type, and with up to 1024 scalars in all. `(set (field v x) 1)` changes a field of a `var` or of an element. `new` uses declaration order. Named values can be stored in local variables and passed into and returned from functions. Enum tags compare only within their declared type, and `match` selects by them. Result types carry either a value or a `u64` error code. Using `unwrap` on failure or `error` on success traps with `R_RESULT`. Fields and result payloads hold scalars and earlier named types. Use buffer, list and dict parameters for bulk data.

A source file can begin with `(import "library.larp")`. Resolution is relative to each importing file. A path such as `"std/time"` without an extension names a [module of the compiler](language.md#libraries) instead and works from stdin and in the server too. Canonical files stay under the entry directory, load once and share one namespace. There are limits of 32 levels including the entry file, 256 files and 4 MiB combined. Cycles, missing files and imported top-level actions fail. Use trusted source directories. Commands taking stdin and the JSON Lines server do not open source files. `larp compact examples/imports.larp` emits the combined program. A diagnostic inside an imported file names that file, its line and its column. Runtime positions after import expansion refer to the combined UTF-8 bytes.

### Locked single-file libraries

From the checkout, give `tools/deps.py` the directory containing the entry file. For example, with `lib/math.larp` inside the project, run

```powershell
python tools/deps.py --root myproject add math lib/math.larp
python tools/deps.py --root myproject check
python tools/deps.py --root myproject sync
```

The first command copies the library into `myproject/packages/math.larp`, records its source and SHA-256 digest in `myproject/larp.lock` and prints `(import "packages/math.larp")`. Check verifies the local copies. Sync restores missing files and refuses to replace modified ones. For a remote library use an HTTPS URL as the source and supply `--sha256` with the expected 64 lowercase hex digits. Review the source and lockfile before using them. Only explicit add and sync commands can fetch source. Normal builds stay offline. Each pin covers one file. Pin its imports separately.

### Editor support

In a trusted VS Code workspace, set `larp.compiler` to the compiler executable and reload the extension. The [extension](../editors/vscode) reports errors, completes forms, shows documentation on hover and finds definitions in the current document. Save to resolve file imports. For other editors run `node editors/vscode/server.js PATH_TO_LARP` as a language server over standard input and output. It uses full document updates and checks in-memory text, so only embedded imports resolve there.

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

`parallel_sum` splits a half-open range into parts, 4 by default and 16 at most, and adds the results modulo 2^64. `parallel` splits a buffer, see [Threads](language.md#threads). Both follow the rules there. The function of `start_job` takes and returns `u64`, has no external effects and no buffers.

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

- Use `(enable id false)` to disable a control until a later handler calls `(enable id true)`.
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

### Change text and check examples in one request

Use `replace` for a small change inside a large function or a top-level script. After the first request, substitute its returned `rev` for `REV`.

```json
{"op":"open","source":"(print (count x (ints) (> x 200)))","reply":"brief"}
{"op":"apply","base":"REV","edits":[{"replace":["(> x 200)","(>= x 200)"]}],"cases":[{"stdin":"199 200 201","stdout":"2\n"},{"stdin":"","stdout":"0\n"}]}
{"op":"run","cases":[{"stdin":"200 200","stdout":"2\n"}]}
```

Every old string must be nonempty. Without an offset it must occur exactly once, including matches in comments and literals. Add surrounding text to disambiguate or use `at` below. Up to 64 replacements refer to the same original document. Overlap or mixing replacements with other edit kinds fails the request. The changed names refer to the original forms touched by the edits.

Use `cases` instead of `run` on `open`, `apply` or a standalone `run`. One evaluator compilation serves 1 to 64 examples, each with fresh memory. Every case requires `stdout`. The defaults are empty `stdin`, empty `stderr`, no arguments and exit status zero. You can also set `args`, `encoding`, `fuel` and `max_output` per example. The entire batch has at most 10 billion steps. Output comparisons include final newlines and use exact bytes. For arbitrary bytes choose `"encoding":"latin-1"` and represent each byte by its corresponding Unicode code point.

The first mismatch produces `E_CASE` with a one-based case number and, for differing streams, a zero-based byte offset. A rejected request keeps the previous revision, source and limits. A normal `run` reports a trap or an output limit as an evaluation result, so use `cases` when the result should decide whether to accept the edit.

### Locate a repeated expression

When the function name is known, `get` with `name` returns the definition. Otherwise `find` searches the open document for literal text. For example, to change only the second number, open this program and read the matches.

```json
{"op":"open","source":"(print 12)\n(print 12)","reply":"brief"}
{"op":"find","text":"12"}
```

The two matches start at bytes 7 and 18. Use the second `start` as `at` and substitute the returned `rev` for `REV`. The server verifies both the revision and the old text before checking the examples.

```json
{"op":"apply","base":"REV","edits":[{"at":18,"replace":["12","345"]}],"cases":[{"stdout":"12\n345\n"}]}
```

The search includes comments, strings and overlapping occurrences. A query takes 1 to 256 UTF-8 bytes. Each match includes zero-based byte offsets `start` and `end` (exclusive), a one-based `line` and up to 80 bytes of surrounding text on each side within the line. The default page has eight matches. Set `limit` to 1 through 64. If a reply includes `next`, use it as `from` with the same query and the returned revision as `base`. On `E_STALE`, repeat the search on the current document before editing.

### A complete session

This program adds a fee of 5 to orders of at most 100. Orders of exactly 100 should be free. Each request is followed by its reply, as the server prints it. Open the program and find the limit.

```json
{"id":1,"op":"open","source":"(fn fee ((total u64)) u64 (if (> total 100) 0 5))\n(for total (ints) (print (+ total (fee total))))","reply":"brief"}
{"id":1,"ok":true,"result":{"functions":2,"rev":"b6cdd3a1492c0aa5"}}
{"id":2,"op":"find","text":"100"}
{"id":2,"ok":true,"result":{"matches":[{"end":42,"line":1,"start":39,"text":"(fn fee ((total u64)) u64 (if (> total 100) 0 5))"}],"rev":"b6cdd3a1492c0aa5"}}
```

The first try excludes the wrong number, and an example shows it. The second has a typo, and the diagnostic contains the repair. Both leave the document at its revision, so the next edit still uses the same `base`.

```json
{"id":3,"op":"apply","base":"b6cdd3a1492c0aa5","edits":[{"at":30,"replace":["(> total 100)","(> total 101)"]}],"cases":[{"stdin":"99 100","stdout":"104\n100\n"}]}
{"id":3,"ok":false,"diagnostics":[{"code":"E_CASE","column":1,"end":0,"line":1,"message":"case 1: stdout byte 6, expected \"0\\n\", got \"5\\n\"","offsets":"candidate","start":0,"text":"(fn fee ((total u64)) u64 (if (> total 101) 0 5))"}]}
{"id":4,"op":"apply","base":"b6cdd3a1492c0aa5","edits":[{"replace":["(> total 100)","(>= totl 100)"]}]}
{"id":4,"ok":false,"diagnostics":[{"code":"E_NAME","column":35,"end":38,"fix":{"end":38,"replacement":"total","start":34},"line":1,"message":"unknown binding 'totl'","offsets":"candidate","similar":"total","start":34,"text":"(fn fee ((total u64)) u64 (if (>= totl 100) 0 5))"}]}
```

The third is right and passes both examples, which gives a new revision. An edit that still names the old one is refused. Read the function again, then change it from there.

```json
{"id":5,"op":"apply","base":"b6cdd3a1492c0aa5","edits":[{"replace":["(> total 100)","(>= total 100)"]}],"cases":[{"stdin":"99 100","stdout":"104\n100\n"},{"stdin":"","stdout":""}]}
{"id":5,"ok":true,"result":{"cases":{"passed":2},"changed":["fee"],"rev":"82f0240da1650c1e"}}
{"id":6,"op":"apply","base":"b6cdd3a1492c0aa5","edits":[{"replace":["0 5","0 7"]}]}
{"id":6,"ok":false,"diagnostics":[{"code":"E_STALE","column":1,"end":0,"line":1,"message":"base is not current, the document is at 82f0240da1650c1e","start":0}]}
{"id":7,"op":"get","name":"fee"}
{"id":7,"ok":true,"result":{"rev":"82f0240da1650c1e","source":"(fn fee ((total u64)) u64 (if (>= total 100) 0 5))"}}
{"id":8,"op":"apply","base":"82f0240da1650c1e","edits":[{"replace":["0 5","0 7"]}],"cases":[{"stdin":"99 100","stdout":"106\n100\n"}]}
{"id":8,"ok":true,"result":{"cases":{"passed":1},"changed":["fee"],"rev":"ff424c14f535c48c"}}
```

Fetch the whole document at the end and write it to the file. The server never writes files itself.

```json
{"id":9,"op":"get"}
{"id":9,"ok":true,"result":{"rev":"ff424c14f535c48c","source":"(fn fee ((total u64)) u64 (if (>= total 100) 0 7))\n(for total (ints) (print (+ total (fee total))))"}}
```

### Repair a file

`larp fix FILE --json` returns the proposed source and a list of replacements. Read the offsets in order, each relative to the result of earlier replacements. With `--write` the compiler replaces the entry file only after it checks cleanly. Imported sources stay unchanged. If a diagnostic names an imported file, repair that file separately. Use `--all` only after reviewing conversions marked `requires_review`.

On the command line, `larp eval FILE` runs a program in the evaluator, and `larp diff OLD NEW` compares two files and exits with 1 if results differ. `larp gentests FILE` writes tests that record the results each pure function has now. Review them before you keep them, since they also record mistakes.

`larp optimize FILE --json` shows actual reuse and transformation counts plus compact source and shorter assignments. `tokens_saved` counts Larp lexical tokens, independent of model tokenization. A diagnostic may include a `fix` with validated replacement text and zero-based UTF-8 byte offsets. Review changes for intent. If `fix.requires_review` is true, check the sign, range and precision of the values before converting them. The compiler does not rewrite files.

## Compilation and resource controls

Larp makes machine code without any other tool. It has its own register allocation, instruction encoder and linker, and its executables carry only the parts of the runtime that they use. `run` and `build` generate the same code for every operation of the language. `run` executes it in the compiler's process and uses all instructions of the computer. `build --native` does that for a file, otherwise the result runs on every x64 processor. `larp test` uses the evaluator where it can.

A build can store the output and exit status of a program that reads nothing. The evaluator gets 200,000 steps, 1 MiB of storage and 64 KiB of output for that. Input, external services, stderr, traps or exceeded limits keep the ordinary code. `--backend fast` always generates code, so that tests reach the generator, and `--backend direct` fails if the output cannot be stored. The linker writes separate code and read-only sections with [PE metadata](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) and an [x64 unwind record](https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64) for the entry point.

A build leaves the output file alone if it already has the right bytes. `--fresh` writes it anyway.

```powershell
.\larp.exe optimize examples/ratio.larp --json
.\larp.exe run examples/parallel.larp --timeout-ms 2000 --max-output 1024
.\larp.exe build examples/json.larp --target wasm32-wasi -o out/json.wasm
.\larp.exe build examples/ratio.larp --target linux-x64 -o out/ratio-linux
```

Host, `linux-x64`, `linux-arm64`, `macos-x64`, `macos-arm64` and `wasm32-wasi` are build targets on every computer. The compiler writes static Linux ELF files, ad-hoc signed Mach-O executables and WASI modules. The portable core includes recursion, lists, growing dicts, numeric programs, text, JSON, named types and modules. Linux x64 also supports the file library, UTC clocks, sleep, TCP and HTTP servers. Use numeric IPv4 addresses or `::1`. DNS, the HTTPS client, SQLite, local time and process services require Windows. UI, CNG and concurrent workers require Windows. A platform mismatch returns `E_PLATFORM`.

On Linux x64, `run` loads the generated code into anonymous memory and makes code pages executable and read-only. The program inherits standard streams. Linux reports the low byte of a process exit status. The `serve` protocol keeps all 32 bits.

- `--max-bytes` limits reachable declarations before reuse. `--max-storage` limits planned buffer payload including optional stdout staging. Use `static_bytes` for this combined estimate. System-managed allocations, stack, thread resources, alignment, code and metadata are outside both limits.
- Repeated redirected output uses 8 KiB when the storage limit permits. Consoles stay immediate. Input, traps, normal termination and `(flush)` drain stdout. Use `flush` at interactive pipe boundaries. Desktop and worker programs use direct writes. `--max-output` limits stdout bytes and traps with `R_OUTPUT` before a write that exceeds the limit.
- `--timeout-ms` applies to the child execution of `run` or `test` after compilation. A timeout ends the child and reports `E_TIMEOUT`. These settings provide resource controls. Run untrusted programs in a separately isolated environment.

## Compatibility

This release remains experimental. The 0.4 and 0.5 test suites and the examples from 0.4 through 0.6 provide the compatibility baseline. New built-in names give way to user functions of the same name. Static layout, diagnostic suggestions, timing and native binary layout may change. The 1.0 compatibility contract, production readiness, full native incremental linking and runtime coverage on macOS remain open.

For a 0.6 client upgrade, read `spec.serve` at startup. Existing `put`, `drop`, `script` and `patch` requests keep their meanings. Use `cases` and `replace` only with a server that advertises them. Treat revisions as opaque and reopen the saved source with its limits after restarting the server. A brief check now rejects invalid recursive storage declarations that previously failed only on a full check.

Run `python tools/test_compat.py --archives PATH` on Windows with the original full 0.4.0, 0.5.0 and 0.6.0 archives. It checks every example, verifies the advertised operation names and compares five programs per version with expected output. Keep historical archives separate from the directory used for new packages.
