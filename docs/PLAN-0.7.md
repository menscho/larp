# Plan for Larp 0.7: whole programs

Goal: servers, clients, databases, files, threads and packages, without a larger runtime and without cost for programs that do not use them. Work in the order below. Every step is useful by itself.

## The idea

Do not add services one by one in C and Rust. Add **one** way to call the operating system, and write everything else in Larp as a library that the compiler carries. The linker already removes what a program does not reach.

A trial on 1 January 2027 on top of `df20c4c` supports this. It is a shortcut without type checks, for Windows only, in `target/extern-trial/` (local, not committed: `extern.patch`, three programs, a Rust server and a load test).

| Question | Measured |
| --- | --- |
| Size of the change | 51 added lines, compiler + 2,048 bytes |
| Cost for programs that do not use it | None, all 44 programs of `examples/` and `bench/` that build are byte-identical |
| Clock | 2,048 bytes, agrees with the system |
| Text and number rows from SQLite | 3,584 bytes, works |
| JSON web server for many connections, 43 lines of Larp | 5,120 bytes, a small Rust server with `std` has 140,288 |
| CPU per request at 8 and 64 connections | 46 to 57 thousand cycles, Rust 63 to 72 |
| CPU per request at 1 connection | 65 to 77 thousand cycles, Rust 52 to 63. **Larp loses** |
| Requests per second at 64 connections | 62,000 to 76,000, Rust 145,000 to 196,000. **Larp loses**, it has one thread and Rust one per connection |
| Peak memory | 4.3 MiB, Rust 4.5 to 7.1 |

Three short runs on a shared computer, so these are directions and no benchmark. They show that the way works and that threads are the next limit.

## 0. Secure what runs now

- Merge the open branches in this order: targets (splits `x64.rs`), optimizer, vector, compact, windows, agents.
- No program may be slower than 0.6. On `df20c4c` these clearly are, as 0.6 cycles divided by current cycles: `steps_batch` 0.60, `steps_fast` 0.66, `words_fast` 0.75, `sum` 0.77, `steps` 0.78, `words` 0.80. `sort` has 0.96.
- Fix the wrong `2.0` of the plain form before it reaches `main`.
- Measure the peers again. README and `RELEASE06.md` describe 0.6 with Clang, not the current generator.

## 1. `extern`

```lisp
(extern "ws2_32.dll"
  (recv ((s i64) (to (rw u8)) (n (len to)) (flags i32)) i32)
  (open "CreateFileW" ((name (text u16)) (access u32)) i64))
```

- A declaration like a function without a body. Calls use the normal checks for types, effects and aliases. `(ro T)` and `(rw T)` pass the address, `(len to)` the length, which the call does not write. `(text u16)` ends with a zero. Struct layout already follows C.
- New effect `native`. Only the library of the compiler may name a milder one such as `net` or `fs`. `check` lists the libraries. This is the only place where a wrong declaration can break memory safety, and the documentation must say so.
- Still missing in the trial: declared types, `f32` and `f64` arguments in XMM registers, narrow results, null, a good error for a missing library or function, names in `link.rs` without leaks.
- Linux: `(syscall number value...)` with the same rules. Shared libraries follow in step 5.
- The evaluator stops there and names the function, as it does for services today.
- Done when: the three trial programs work with declarations, wrong types are compile errors with tests, all other programs stay byte-identical, compiler + 8 KB at most.

The original trial used Windows x64. Linux x64 now has a private syscall bridge for embedded modules. There is no public `(syscall ...)` form.

- Done: the three programs are in `examples/extern/`. 64 other programs are byte-identical.
- Missed: the compiler grew by 31 KB (1,525,760 to 1,556,992 bytes), not by 8 KB at most.
- What a module declares with `extern` or names with a leading `_` is internal to it. Without this rule a program could reach the system without the effect `native`.
- The fuzzer and `tools/reference.py` do not cover `extern`, because the evaluator and the model cannot call libraries. `tests/forms.rs` covers it with libraries of Windows.

## 2. The library `std`

`(import "std/net")` loads a module that is embedded in the compiler. Definitions that nobody reaches cost nothing.

| Module | First version |
| --- | --- |
| `std/time` | wall clock, monotonic clock, sleep, date as text |
| `std/file` | open, read, write, append, seek, size, remove, rename, walk a folder, whole file into a list |
| `std/process` | environment, start a program, collect its output and status |
| `std/net` | TCP listen, accept, connect, send, receive, poll |
| `std/http` | server on `std/net` with keep-alive and limits, client with methods, headers and bodies |
| `std/sql` | open, prepare, bind numbers and text, step, columns, transactions |
| `std/json` | read into a flat list of nodes, write |

- Order: time, file, net, http, sql, process, json.
- Then rebuild `file_*`, `dir_*`, `http_get`, `sql_i64`, `compress` and `key_*` on it and delete their C code and their special cases in `check/system.rs` and `build/system.rs`. The old names keep working.
- HTTPS for clients comes from WinHTTP. Write no TLS of our own. Servers stand behind a proxy.
- Done when: 64 connections that send broken, slow and oversized requests neither stop nor grow the server, every module has tests against the real system, a server builds in 30 ms and has 10 KB at most, `std` adds 60 KB at most.

Windows x64 has all the modules in the table, including `std/process`. The older built-ins still have separate implementations. See the [library reference](language.md#text-and-collections) for current platform coverage. The measurements below are from the Windows trial.

- 64 hostile connections (random bytes, one byte at a time, no reading, half requests, oversized bodies, resets) for 40 seconds: none of 1,902 honest requests was lost, the slowest took 6 ms, and the peak of the working set stayed at 6.2 MiB. With 150 silent clients on 64 places a new one waited 6 seconds.
- A server builds in 28 ms (median of 15).
- `std/json` reads 80,000 random and damaged texts like Python (`tools/test_json.py`), and 64,185 dates agree too. On a file of 39 MB it needs 7.6 cycles per byte and 169 MiB, and `serde_json` of Rust 31 and 303 MiB. Rust copies all texts into a tree meanwhile, and Larp only notes where they are.
- `std` adds 49 KB of source to the compiler.
- Missed: the smallest server has 13.8 KB, not 10 KB. 2.6 KB of it check the head of a request.
- Missed: each access to a row in `std/sql` costs about 49 cycles more than the bare library, 24 % in the worst case, because it checks that the database is still open.
- `http_fetch` keeps its time limit only to about four seconds, because Windows does.

The server of `std/http` against a small one in Rust with a thread per connection that checks nothing, both on this computer, middle of three runs:

| Connections | Larp cycles per request | Rust | Larp requests per second | Rust |
| --- | --- | --- | --- | --- |
| 1 | 69,500 | 59,000 | 34,600 | 36,600 |
| 8 | 47,300 | 61,900 | 77,600 | 248,100 |
| 64 | 47,000 | 61,800 | 78,300 | 251,400 |

Larp loses with one connection, and in requests per second with many, because this server uses one thread. Step 3 changes that. The programs have 17,408 and 143,872 bytes.

## 3. Threads that share nothing

- `(spawn f value...)` starts a function with its own storage, lists and output buffer, and `(join t)` returns its scalar result. Scalars such as a socket go in by value. There is nothing to lock and no data race.
- `(parallel xs n f)` splits a writable view into disjoint parts, one call per part. Read-only views can be shared, since nobody else can write during the call.
- The generator takes the address of storage in one place (`Op::Addr` in `x64.rs`). In a program with threads it adds a base that each thread has for itself. Programs without threads keep today's code.
- The global results in `host_more`, the output buffer and the commit handler for growing memory need one instance per thread. Variants for workers exist for two of the services.
- This replaces `parallel_sum` and its limits.
- Done when: the server with one poll loop per core reaches the requests per second of the Rust server at 64 connections, 6 cores give at least 4.5 times the speed for a sum over a view, and random programs give the same output with 1 and 8 threads.

State, Windows x64 only: done as `(parallel n f view arg ...)`, which splits a view, gives the function its part and returns when all are done. `parallel_sum` uses the same way and lost its limits. There is no `spawn`, because nothing in the target programs needs it yet. Linux has no threads, so the parts run in order there, as in the evaluator.

- A search over numbers (Collatz) is 5.6 times as fast with 6 parts and 7.9 times with 12. A sum over 160 MB is 2.2 times as fast, because memory limits it. A call costs about 10 microseconds after the first.
- Random programs give the same output in the evaluator, which runs the parts in order, and with threads.
- The server with `http_serve` and six parts against the same server in Rust as above. The client is written in Larp too and needs less time than the one in Python used above, so compare within this table only. Middle of three runs:

| Connections | Larp cycles per request | Rust | Larp requests per second | Rust | Larp memory | Rust |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 48,900 | 41,800 | 45,800 | 49,400 | 11.1 MiB | 5.0 MiB |
| 8 | 64,000 | 60,200 | 245,000 | 229,200 | 11.2 MiB | 5.6 MiB |
| 64 | 51,100 | 57,800 | 370,600 | 288,800 | 10.8 MiB | 9.7 MiB |
| 512 | 53,800 | 63,600 | 262,200 | 181,600 | 11.3 MiB | 46.5 MiB |

Larp still loses with one connection, and needs more cycles with 8. Each part keeps 1 MiB for its requests.

## 4. All of it in the plain form

Models need fewer tokens and make fewer errors in the Python form, so new comfort goes there. The prefix form stays the typed language for the library and for exact control. It gets no closures and no generic structs for now.

In the order of measured failures on the held-out tasks:

1. Lists of mixed types (11 of 26 failed first submissions).
2. Modules (7). Add `json`, `time`, `random`, `os`, `open` with `with`, `itertools`, then `sqlite3`, `socket`, `urllib.request` and `re`.
3. Integers from 2^63 without a visible limit (3), and the `2.0` from step 0 (3).
4. Classes with fields and methods, `@dataclass`, functions as values, generator functions.

One rule connects it to `std`: `str` and `bytes` pass as `(ro u8)`, numbers by value, and a last parameter `(list u8)` becomes the result. Try this with `time` and `open` first. If it does not carry, write the modules in the plain prelude on top of `extern`.

Done when: new held-out tasks, never used before, give at least as many accepted stages as Rust with fewer tokens. The pilot costs money, so ask before a run.

## 5. Linux on the same level

The static Linux x64 target now has file operations, clocks, sleep, TCP and an HTTP server. DNS, time zone conversion, the HTTP client, SQLite, child processes and concurrent workers remain open. Linux x64 tests exercise both native builds and the in-process runner.

- Linux versions of `std` on `syscall`, chosen when the module is loaded.
- A dynamic ELF with an interpreter and `DT_NEEDED`, written only if a program declares a shared library. That brings SQLite and OpenSSL, and with it HTTPS. All other programs stay static.
- Then recursion and growing memory on ARM64, then on WebAssembly.

## 6. Packages

The [lockfile tool](guide.md#locked-single-file-libraries) handles local files and pinned HTTPS downloads today. The following compiler integration is still a proposal.

`(import "https://.../lib.larp" "sha256-...")` plus `larp add`, which downloads once, writes the hash and keeps a copy in the project. Builds never use the network. No registry, no version solver, no build scripts.

## Target programs

Write these five first, before the features. They decide whether a step is done, and each has a Rust version with the same behavior. Compare cycles, memory, size, source tokens and build time.

1. A notes service: HTTP, JSON, SQLite, one worker per core.
2. A tool that mirrors a folder, with hashes, threads and a log.
3. A client that reads a paged HTTPS service and writes CSV.
4. A chat server with many open connections.
5. A statistics report over a file of several GB, in parallel.

## Not now

- Own TLS, a package registry, macOS on Intel.
- Windows and controls for Linux and macOS. A local web server with a page in the browser works everywhere after step 2.
- The compiler in Larp. It would not make any program faster.

## Order and owners

Steps 1 and 3 change the checker and the generator, so one owner each and no overlap. Step 1 comes after the split of `x64.rs`. Steps 2 and 3 can run side by side after step 1, one owner per `std` module. Step 4 can start with its points 1 and 3 right away. Step 5 belongs to the owner of the targets, step 6 is last.

Every step follows `AGENTS.md`: a test that fails without it, evaluator, generator and model agree where they can, losses are reported.
