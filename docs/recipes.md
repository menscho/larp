# Larp recipes

Short, runnable patterns for common tasks. Each `larp` block is a complete program that
passes `larp check -`; blocks that read standard input say so. Run a file with
`larp run FILE`, check it with `larp check FILE`, or run its tests with `larp test FILE`.
`larp recipes` prints this page and `larp recipes NAME` prints the matching sections.

## Input: sum integers from stdin

`(sum (ints))` reads whitespace-separated decimal integers and adds them. See
`examples/add.larp`.

```larp
(print (sum (ints)))
```

## Input: signed integers

Give a type to `(ints T)` to range-check every value and accept a leading minus for
signed types. The loop binding is an `i64` here.

```larp
(for x (ints i64) (print x " -> " (* x x)))
```

## Input: read lines

`(lines)` yields each line as a read-only `u8` view without its line ending. The view is
valid for that iteration; copy what you need to keep.

```larp
(var n 0)
(for line (lines)
  (if (> (len line) 0) (+= n 1)))
(print n " lines")
```

## Input: read words

`(words)` yields runs of non-space bytes. The optional literal sets the longest word
allowed, one MiB by default.

```larp
(var best 0)
(for w (words)
  (set best (max best (len w))))
(print "longest word: " best " bytes")
```

## Input: copy raw chunks

`(chunks)` yields nonempty raw byte buffers. This copies standard input to standard
output without changing it; see `examples/pipe.larp` and `examples/copy.larp`.

```larp
(for c (chunks) (write c))
```

## Input: collect all stdin

Copy every chunk into one buffer when an algorithm needs the whole input at once. The
view `input` is valid to the end of the block; increase the buffer for larger input.

```larp
(buf all u8 1000000)
(var n 0)
(for c (chunks)
  (+= n (copy c (slice all n (+ n (len c))))))
(let input (slice all 0 n))
(print (len input) " bytes")
```

## Input: for_u64 with scratch

`for_u64` scans decimal `u64` tokens with your own scratch buffer. It avoids the stream
helper's private buffer and is handy inside an explicit `main`; see
`examples/numbers.larp`.

```larp
(fn main () i32 (! in out)
  (buf input u8 8192)
  (var total 0)
  (for_u64 x input (set total (+ total x)))
  (print total)
  0)
```

## Input: command-line arguments

`(arg_count)` is the number of arguments and `(arg i)` returns one as a read-only UTF-8
view. Arguments follow `--` on the command line.

```larp
(if (> (arg_count) 0)
  (print "first: " (arg 0))
  (print "no arguments"))
```

## Files: read a whole file

`file_read_all` in `std/file` appends the whole file to a `u8` list or returns false
without changing the list. It has the `fs` effect.

```larp
(import "std/file")
(list text u8)
(if (not (file_read_all "notes.txt" text))
  (do (eprint "cannot read notes.txt") (exit 1)))
(print (len text) " bytes")
(write text)
```

## Files: read into a fixed buffer

The built-in `file_read` reads a whole file into a fixed buffer and returns the byte
count, or `UINT64_MAX` on error. Check the count before using the bytes.

```larp
(buf data u8 4096)
(let n (file_read "notes.txt" data))
(if (== n 0xffffffffffffffff)
  (do (eprint "read failed") (exit 1)))
(write data n)
```

## Files: write and append

`file_open` returns an `i64` handle or `-1`. Mode `"w"` empties or creates, `"a"` appends
and `"rw"` reads and writes. `file_write` is the one-shot built-in alternative.

```larp
(import "std/file")
(let h (file_open "out.txt" "a"))
(if (== h -1) (exit 1))
(assert (file_write_all h "line\n"))
(assert (file_close h))
(assert (file_write "other.txt" "once\n"))
```

## Files: list a directory

`dir_read_all` appends one entry per line to a `u8` list; folders end with `/`. The
built-in `dir_list` writes newline-separated names into a fixed buffer and returns the
byte count or `UINT64_MAX`.

```larp
(import "std/file")
(list names u8)
(assert (dir_read_all "." names))
(write names)
```

## JSON: validate and extract

`json_valid` checks one complete JSON value. `json_get` copies the raw token of a unique
top-level object key, and `json_unquote` decodes it. This is `examples/json.larp` with
the error checks written out.

```larp
(let doc "{\"label\":\"Hello, \\u03bb\"}")
(buf raw u8 256)
(buf message u8 256)
(assert (json_valid doc))
(let end (json_get doc "label" raw))
(if (== end 0xffffffffffffffff) (exit 1))
(let n (json_unquote (slice raw 0 end) message))
(if (== n 0xffffffffffffffff) (exit 1))
(write message n)
```

## JSON: parse with std/json

`json_parse` turns a JSON text into a flat list of `Json` nodes. Node 0 is the whole
value; `json_find` and `json_item` locate children, and `json_i64` returns a result
because the value may be missing or not a number.

```larp
(import "std/json")
(let text "{\"name\": \"Ada\", \"years\": [1815, 1852]}")
(list ns Json)
(assert (json_parse text ns))
(list name u8)
(assert (json_text text ns (json_find text ns 0 "name") name))
(let years (json_find text ns 0 "years"))
(let r (json_i64 text ns (json_item ns years 1)))
(if (is_ok r) (print name " " (unwrap r)) (print "bad number"))
```

## JSON: build JSON

`json_append` appends a properly quoted and escaped string. Everything else in a JSON
answer is ordinary `append` on a `u8` list.

```larp
(import "std/json")
(list out u8)
(append out "{\"name\": ")
(json_append out "Ada")
(append out ", \"ok\": true}")
(print out)
```

## HTTP: fetch with std/http

`http_fetch` sends a request to an `http` or `https` URL, appends the answer body to a
`u8` list and returns the status as `i64`, or `-1`. It has the `net` effect.

```larp
(import "std/http")
(list page u8)
(let status (http_fetch "GET" "https://example.com/" "" "" 10000 page))
(if (== status -1) (do (eprint "request failed") (exit 1)))
(print "status " status)
(write page)
```

## HTTP: one-shot GET

`http_get` is the built-in client for a successful 2xx response into a fixed buffer. It
returns the body length, or `UINT64_MAX` on error, and needs the `net` effect.

```larp
(buf page u8 65536)
(let n (http_get "https://example.org/" page))
(if (== n 0xffffffffffffffff)
  (do (eprint "GET failed") (exit 1)))
(write page n)
```

## HTTP: server

`http_listen` starts a one-thread server over many connections. `web` holds two server
entries and one entry per connection; `in` is divided equally among them. Answer each
request before the next `http_next`.

```larp
(import "std/http")
(buf web Http 66)
(buf in u8 1081344)
(assert (http_listen web "127.0.0.1" 8080))
(while true
  (let r (http_next web in))
  (let head (slice in (field r start) (field r body)))
  (if (text_eq (word head 1) "/")
    (do (let _ (http_reply web 200 "text/html" "<h1>Hello</h1>")))
    (do (let _ (http_reply web 404 "text/plain" "Nothing here\n")))))
```

## SQLite: one-shot query

`sql_i64` runs one SQL literal, optionally binds one `i64` to `?`, and returns the first
integer column or changed-row count. It uses `winsqlite3.dll` and the `fs` effect.

```larp
(print (sql_i64 ":memory:" "select ? + 2" 40))
```

## SQLite: query with std/sql

`std/sql` keeps a database and prepared statements open. Bind input to `?` with
`sql_put_*`, never into the SQL text. `sql_next` returns 1 for a row, 0 at the end and
-1 on failure.

```larp
(import "std/sql")
(let db (sql_open ":memory:"))
(assert (sql_is_open db))
(assert (sql_run db "create table item (name text, price real)"))
(let add (sql_query db "insert into item values (?, ?)"))
(assert (and (sql_put_text add 1 "tea") (sql_put_f64 add 2 2.5) (== (sql_next add) 0)))
(assert (sql_end add))
(let all (sql_query db "select name, price from item"))
(list name u8)
(while (== (sql_next all) 1)
  (clear name)
  (sql_get_text all 0 name)
  (print name " " (sql_get_f64 all 1)))
(assert (sql_end all))
(assert (sql_close db))
```

## Crypto: SHA-256

`sha256` writes 32 bytes to a separate destination buffer. Data can be a byte buffer or
`(chunks [CAPACITY])`, which reads standard input to EOF. `print_hex` writes lowercase
hex. See `examples/sha256.larp`.

```larp
(buf digest u8 32)
(sha256 (chunks) digest)
(print_hex digest)
```

## Crypto: HMAC-SHA256

`hmac_sha256` takes a byte key, data and a separate 32-byte destination. The key and
output must not share storage with any input.

```larp
(buf key u8 32)
(buf msg u8 5)
(copy "hello" msg)
(buf mac u8 32)
(hmac_sha256 key msg mac)
(print_hex mac)
```

## Crypto: AES-256-GCM

`aes_seal` writes `nonce || ciphertext || tag`, which is 28 bytes longer than the
plaintext. `aes_open` returns false and clears the destination on a tag mismatch. Each
seal uses a fresh random nonce; never reuse a nonce under one key and inspect the return
value. See `examples/sealed.larp`.

```larp
(buf key u8 32)
(random_bytes key)
(buf message u8 3)
(put message 0 97)
(put message 1 98)
(put message 2 99)
(buf packet u8 31)
(aes_seal key message packet)
(buf decoded u8 3)
(assert (aes_open key packet decoded))
(write decoded)
(wipe message)
(wipe decoded)
(wipe key)
```

## Results: parse with errors

`parse NAME view` with a declared result type returns `ok` or `err` instead of trapping.
`is_ok` and `is_err` inspect it, `unwrap` takes the value and `error` takes the code.
Error 1 is malformed text and 2 is out of range.

```larp
(result Num i64)
(let r (parse Num "42"))
(if (is_ok r)
  (print "ok " (unwrap r))
  (print "err " (error r)))
(let bad (parse Num "x"))
(assert (is_err bad))
(assert (== (error bad) 1))
```

## Results: function result

A result type carries a success value or a `u64` error code. Returning `err` lets callers
choose what to do instead of trapping. See `examples/ratio.larp`.

```larp
(result Average u64)
(fn average ((total u64) (samples u64)) Average (!)
  (if (== samples 0)
    (err Average 1)
    (ok Average (/ total samples))))
(let r (average 84 2))
(if (is_err r)
  (print "bad " (error r))
  (print (unwrap r)))
```

## Asserts: assert_eq and assert_ne

`assert_eq` traps with `R_ASSERT_EQ` when two values differ and `assert_ne` traps with
`R_ASSERT_NE` when they are equal. Both compare with the same rules as `==` and `!=`.

```larp
(assert_eq (len "abc") 3)
(assert_ne (+ 2 2) 5)
(let x 5)
(assert_eq x 5)
(assert_ne x 6)
```

## Tests: write and run

Tests have no parameters, allow no external effects and return `bool`. `larp test FILE`
runs them in the evaluator and reports every failure; `larp test FILE --backend fast`
generates code and stops at the first failure.

```larp
(test add (assert_eq (+ 2 3) 5) true)
(test not_equal (assert_ne (+ 2 3) 6) true)
(test word_len (== (len (word "one two" 1)) 3))
```

```powershell
larp test tests.larp
larp test tests.larp --backend fast
```

## Tests: filter, list and parallel

`-k TEXT` keeps only tests whose name contains the text, `--list` prints names without
running them, and `--jobs N` runs 1 to 64 tests at once (four by default; `--jobs 1`
keeps source order for a deterministic trace).

```larp
(test alpha (== (+ 1 1) 2))
(test beta (== (+ 2 2) 4))
(test gamma (== (+ 3 3) 6))
```

```powershell
larp test tests.larp --list
larp test tests.larp -k beta
larp test tests.larp --jobs 8
larp test tests.larp --json
```

## Traps: hints and diagnostics

A trap prints `CODE@BYTE` to standard error and exits 101. `larp eval` and `larp test`
also name the file, line, column, source line and a short hint. `larp check FILE --json`
gives diagnostics with byte offsets, `usage`, `similar` and a checked `fix` when one is
available.

```larp
(print (/ 1 0))
```

```powershell
larp eval trap.larp
larp check trap.larp --json
```

## Text: std/text helpers

`std/text` adds byte-based checks, searching, ASCII case folding and trimming. The
functions that produce text append to a `u8` list.

```larp
(import "std/text")
(assert (text_starts "hello" "he"))
(assert (text_ends "hello" "lo"))
(assert (text_has "hello world" "world"))
(assert (== (text_find "banana" "na") 2))
(list out u8)
(text_lower "HeLLo" out)
(assert (text_eq (slice out 0 (len out)) "hello"))
(clear out)
(text_trim "  spaced  " out)
(assert (text_eq (slice out 0 (len out)) "spaced"))
(write out)
(print "")
```

## Text: words and parts

`word` and `part` split a text without copying it. Both count from zero and return an
empty view past the end. `part` takes a single separator byte.

```larp
(let line "one two three")
(print (word line 0) " / " (word line 2) " / " (len (word line 9)))
(let csv "a,bb,ccc")
(print (part csv ',' 1) " / " (len (part csv ',' 9)))
```

## Text: UTF-8 checks

`len` measures bytes, `utf8_valid` checks encoding and `utf8_len` counts Unicode scalar
values. `utf8_len` returns `UINT64_MAX` on malformed input.

```larp
(let text "λ😀")
(assert (utf8_valid text))
(print (len text) " bytes, " (utf8_len text) " scalars")
```

## Lists: push, pop and resize

A list is a growing buffer. `push` appends and returns the new position, `pop` removes
the last element, `resize` changes the length (new elements are zero) and `clear` makes
it empty. Everywhere else a list works like a buffer of its current length.

```larp
(list xs u64)
(for i 0 5 (push xs (* i i)))
(print (len xs) " " (sum xs) " " (pop xs))
(resize xs 3)
(assert (== (get xs 2) 4))
(clear xs)
(assert (== (len xs) 0))
```

## Dicts: count words

`(slot d key)` returns the position of a key and adds it when missing. Keep values in
ordinary buffers indexed by that position. See `examples/words.larp` for a sorted top-ten
version.

```larp
(dict d 1000)
(buf n u64 1000)
(for w (words) (+= (get n (slot d w)) 1))
(for i 0 (len d) (print (key d i) " " (get n i)))
```

## Dicts: lookup and missing keys

`find` returns the position or `(len d)` when the key is absent. `key` returns the key at
a position as a read-only `u8` view, in insertion order.

```larp
(dict d 100)
(buf n u64 100)
(let at (slot d "tea"))
(put n at 3)
(print (get n (find d "tea")) " " (== (find d "coffee") (len d)))
```

## Types: structs

Structs hold scalar or earlier named-type fields. `field` reads one, and `set` or `+=`
updates a field of a `var`. `new` takes values in declaration order.

```larp
(struct Point (x i64) (y i64))
(var p (new Point 3 4))
(print (+ (field p x) (field p y)))
(set (field p x) 10)
(+= (field p y) 5)
(print (field p x) "," (field p y))
```

## Types: enums and match

Enum tags compare with `==` and `!=`. Where an enum type is expected, the variant name
alone is enough. `match` selects by tag; without `else`, cases must cover every variant.

```larp
(enum Kind num add mul)
(fn apply ((k Kind) (a i64) (b i64)) i64
  (match k
    (num a)
    (add (+ a b))
    (mul (* a b))))
(print (apply add 2 3) " " (apply mul 2 3))
```

## Numbers: typed let and var

`(let x u64 5)` and `(var n i64 0)` are short forms of `(let x (u64 5))` and
`(var n (i64 0))`. Use them to pin a width or to start a signed counter.

```larp
(let x u64 5)
(var n i64 0)
(set n (- (i64 x) 8))
(print x " " n)
(print (clamp n 0 10))
```

## Numbers: clamp

`clamp` keeps the type of its first operand and returns the nearest value between the
low and high bounds.

```larp
(print (clamp 15 0 10))
(print (clamp (i32 -3) 0 10))
(print (clamp 2.5 0.0 1.0))
```

## Memory: zero a buffer

`zero` fills a writable buffer with zero in one call. It is faster than a manual
`for`/`put` loop and still runs bounds checks on the buffer operand.

```larp
(buf b u8 4)
(put b 0 7)
(put b 3 9)
(zero b)
(assert (== (sum b) 0))
```

## Parallel: parallel_sum

`parallel_sum` splits a half-open range into parts (4 by default, 16 at most) and adds
the results of a pure `u64` to `u64` function. See `examples/parallel.larp`.

```larp
(fn square ((x u64)) u64 (!) (* x x))
(print (parallel_sum square 1 101 4))
```

## Parallel: parallel buffer parts

`parallel n f xs args...` calls `f` once per part with the writable part, the extra
arguments and the starting index `at`. Parts cannot read input, print or use windows.
See `examples/parallel.larp` for the original version.

```larp
(fn squares ((part (rw u64)) (add u64) (at u64)) void
  (for i 0 (len part)
    (put part i (+ add (* (+ at i) (+ at i))))))
(buf xs u64 1000)
(parallel 6 squares xs 1)
(print (sum xs))
```

## Time: measure and sleep

`std/time` supplies wall-clock milliseconds, a monotonic nanosecond clock and a sleep.
Only differences of two `time_ns` readings mean something. The `time` effect is
inferred.

```larp
(import "std/time")
(let start (time_ns))
(time_sleep 20)
(let ms (/ (- (time_ns) start) 1000000))
(print (>= ms 15) " elapsed ms")
(print (time_ms))
```

## Time: format and parse timestamps

`time_read` parses an ISO-like date or timestamp into a result `TimeMs`. `time_text`
formats milliseconds back to `2027-01-31T18:05:09.042Z`. `time_local` shifts a moment
for display in the local zone.

```larp
(import "std/time")
(let r (time_read "2027-01-31T18:05:09Z"))
(assert (is_ok r))
(list out u8)
(assert (time_text (unwrap r) out))
(print out)
```

## Desktop: timers and background jobs

`examples/dashboard.larp` shows a resizable app with `meter`, `sys_cpu`, `sys_ram`,
`refresh` and the `(every 1000 ...)` timer. `examples/studio.larp` shows `canvas`,
`table`, `tree`, `list` and a background `start_job` with `on_result`. UI programs use
the `ui` effect and run on Windows.

## Serve: edit loop

`larp serve` holds one document and answers one JSON request per line. `open` returns a
`rev`; an `apply` with `"base"` set to that revision fails with `E_STALE` if the
document changed. `edits` apply together or not at all; `run` evaluates the edited
program and `diff: true` compares changed pure functions on sample inputs.

```json
{"id":1,"op":"open","source":"(fn double ((x u64)) u64 (!) (* x 2)) (fn total ((a u64) (b u64)) u64 (+ (double a) (double b))) (print (total 1 2))","reply":"brief"}
{"id":2,"op":"list"}
{"id":3,"op":"apply","edits":[{"put":"(fn double ((x u64)) u64 (!) (* x 3))"}],"run":{"stdin":""}}
{"id":4,"op":"apply","edits":[{"put":"(fn double ((x u64)) u64 (!) (* x 4))"}],"diff":true,"run":{"stdin":""}}
```
