# Working on Larp

Larp is a small native language for AI agents. The compiler is one Rust binary for Windows x64. It must stay small, fast and correct. `docs/card.md` is what a model reads about the plain form, `docs/plain.md` its reference. `docs/prefix.md` is the prefix form on one page, `docs/language.md` its reference, `bench/RELEASE06.md` the state of 0.6 with its losses.

## Map

| Path | Role |
| --- | --- |
| `src/start.rs`, `src/main.rs` | Entry point of larp.exe, library root with the commands |
| `src/syntax.rs` | Reader, spans, parenthesis hints |
| `src/plain.rs`, `src/ir/build/plain.rs`, `src/ir/build/plain/*` | The plain form: reader, inference and IR in one, library in `prelude.larp` |
| `src/types.rs`, `src/records.rs`, `src/program.rs` | Signatures, records, effects, reachability, limits |
| `src/lower.rs`, `src/lower/*` | The type checker. It also emits C for the old C route |
| `src/ir.rs` | The register program: `Op`, `Host`, `Module`, and the arithmetic in `bin`, `un`, `cast` |
| `src/ir/build.rs` | Checked syntax tree to IR |
| `src/ir/opt.rs`, `src/ir/opt/*` | Optimizer on the register program, only for generated code |
| `src/ir/eval.rs` | Evaluator for `eval`, `test`, `serve` |
| `src/ir/x64.rs`, `src/ir/asm.rs`, `src/ir/jit.rs` | Own code generator, encoder, in-process run |
| `src/ir/host.c`, `src/ir/host.obj` | Runtime services for the own generator, compiled ahead by `tools/host.py` and committed |
| `src/link.rs`, `src/pe.rs` | Linker and PE writer |
| `src/driver.rs`, `src/*.c` | The C route through Zig. It is frozen and will be removed |
| `src/agent.rs`, `src/observe.rs`, `src/diagnose.rs` | `serve`, `diff`, `gentests`, hints |
| `tools/reference.py`, `tools/fuzz.py` | Independent model and random programs |
| `tools/plain.py` | Random programs in the plain form against CPython |
| `bench/codegen.py` | Score of the own generator against Clang, lower is better |
| `bench/race.py`, `bench/release06.py`, `bench/agents/` | Peers, edit loop, pilot with a model |

## Rules

- The evaluator, the own generator and the model must agree: same output, same trap code, same byte position, earlier output kept. A wrong result is worse than any missing speed. Integer registers always hold canonical 64-bit values, see the top of `src/ir.rs`.
- New language features go into the checker, `ir/build.rs`, `ir/eval.rs`, `ir/x64.rs`, `tools/reference.py`, `tools/fuzz.py`, `docs/`. Not into the C route: there they end in `E_BACKEND`.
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
python tools/plain.py --count 2000 --seed N --jobs 4                         # the plain form against CPython
python bench/codegen.py steps chacha                                         # some programs, or all
python tools/host.py                                                         # after a change of the C runtime, needs zig
```

`larp eval` and `larp run` read standard input if the program does, so redirect it in scripts. Other agents use the same computer: compare cycle ratios, not times, and use at most four jobs.
