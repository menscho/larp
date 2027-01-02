# Working on Larp

Larp is a small native language for AI agents. The compiler is one Rust binary for Windows x64. It must stay small, fast and correct. `docs/card.md` is what a model reads about the plain form, `docs/plain.md` its reference. `docs/prefix.md` is the prefix form on one page, `docs/language.md` its reference, `bench/RELEASE06.md` the state of 0.6 with its losses.

## Map

| Path | Role |
| --- | --- |
| `src/start.rs`, `src/main.rs` | Entry point of larp.exe, library root with the commands |
| `src/syntax.rs` | Reader, spans, parenthesis hints |
| `src/plain.rs`, `src/ir/build/plain.rs`, `src/ir/build/plain/*` | The plain form: reader, inference and IR in one, library in `prelude.larp` and `maths.larp` with `tables.rs`, `re` in `regex.rs`, `itertools` in `iters.rs` |
| `src/types.rs`, `src/records.rs`, `src/program.rs` | Signatures, records, effects, reachability, limits |
| `src/check.rs`, `src/check/*` | The type checker: types, effects, limits |
| `src/ir.rs` | The register program: `Op`, `Host`, `Module`, and the arithmetic in `bin`, `un`, `cast` |
| `src/ir/build.rs` | Checked syntax tree to IR |
| `src/ir/opt.rs`, `src/ir/opt/*` | Optimizer on the register program, only for generated code |
| `src/ir/eval.rs` | Evaluator for `eval`, `test`, `serve` |
| `src/ir/x64.rs`, `src/ir/asm.rs`, `src/ir/jit.rs` | Own code generator, encoder, in-process run |
| `src/ir/host.c`, `src/ir/grow.c`, `src/ir/host.obj` | Runtime services for the own generator, `grow.c` for memory that grows, compiled ahead by `tools/host.py` and committed |
| `src/link.rs`, `src/elf.rs` | Linker, writers for PE and ELF files |
| `src/driver.rs`, `src/storage.rs` | Builds for every target, reuse of buffer bytes |
| `src/modules.rs`, `std/*.larp` | Imports and the library written in Larp. Every public function must be memory safe for every argument |
| `src/*.c` | C sources of the runtime, compiled ahead by `tools/host.py` |
| `src/agent.rs`, `src/observe.rs`, `src/diagnose.rs` | `serve`, `diff`, `gentests`, hints |
| `tools/reference.py`, `tools/fuzz.py`, `tools/mutate.py` | Independent model, random programs, random edits of real programs |
| `tools/plain.py` | Random programs in the plain form against CPython |
| `bench/codegen.py` | Score of the generator against Clang, lower is better |
| `bench/race.py`, `bench/release06.py`, `bench/agents/` | Peers, edit loop, pilot with a model |

## Rules

- The evaluator, the own generator and the model must agree: same output, same trap code, same byte position, earlier output kept. A wrong result is worse than any missing speed. Integer registers always hold canonical 64-bit values, see the top of `src/ir.rs`.
- New language features go into the checker, `ir/build.rs`, `ir/eval.rs`, `ir/x64.rs`, `tools/reference.py`, `tools/fuzz.py`, `docs/`.
- No new dependency. No generated or vendored code. Match the style around you: short names, few comments that say why, no dead code.
- Every fix and feature needs a test that fails without it, usually in `tests/forms.rs`.
- Never weaken a test, a check or a benchmark to make it pass. Report a loss as a loss.
- Put temporary files into `target/`. Never commit logs, binaries, personal paths, names or mail addresses. The repository is public.

## Commands

```powershell
cargo build --release --locked; Copy-Item target/release/larp.exe larp.exe   # all tools use .\larp.exe
cargo test --release --locked
cargo fmt; cargo clippy --release --all-targets --locked -- -D warnings
python tools/fuzz.py --backend eval fast --count 5000 --seed N --jobs 4      # use a new N each time
python tools/mutate.py --count 20000 --seed N --jobs 4
python tools/plain.py --count 2000 --seed N --jobs 4                         # the plain form against CPython
python bench/codegen.py steps chacha                                         # some programs, or all
python tools/host.py                                                         # after a change of the C runtime, needs zig
```

`larp eval` and `larp run` read standard input if the program does, so redirect it in scripts. Other agents use the same computer: compare cycle ratios, not times, and use at most four jobs.
