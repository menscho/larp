# Held-out code generation

At fd56a21 the geometric mean on these 20 programs was **1.3073**.
[The original measurements](held.json) predate all tuning on this set.
Only `dice` and `runs` beat Clang. The programs were chosen by hand, so
this measures this mix of work and is no estimate for arbitrary programs.
After the first run the set is useful for regression checks only.

Run `python bench/codegen.py --held` for the separate score. The harness
generates deterministic input files, obtains one answer per program with
`eval`, and compares both executables to it in seven alternating paired
rounds. Ratios are own cycles divided by Clang cycles. Lower is better.
The shortest own median was 44 Mcycles on `levels`.

## Five largest losses before tuning

- **blur** (3.81). Each row does three `cmp 600000h / jae / movzx` sequences,
  then `add / cmp 3 / jb`. Propagate the nested index ranges and unroll the three rows.
- **bits** (3.01). `sub / cmp 40000h / jae / mov / xor` feeds scalar
  `shr / and / add / imul / shr 56`. Prove the lag bound and dispatch POPCNT on supported CPUs.
- **hex** (2.34). Each nibble gets `cmp 200000h / jae` and `cmp 10 / jae / add / movzx`.
  Bound twice the chunk length and select the digit offset without a branch.
- **utf8** (1.70). Ordered byte counts used scalar comparisons. Accept both
  direct and widened predicates and count comparison masks in blocks.
- **levels** (1.32). Each line called the scalar field scanner. Reuse a
  separator mask across the first fields of a line, including runs of whitespace.
