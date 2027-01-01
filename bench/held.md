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

## After merging the wider kernels and main

The middle column is the merge at 6cc55ac. The last column (966c32f) adds range
proofs for nested loops and population-count reductions. Each column
uses seven rounds. The first is the only held-out measurement.

| Program | Original | Merge | After |
| --- | ---: | ---: | ---: |
| blur | 3.808 | 3.251 | 2.974 |
| hex | 2.339 | 2.044 | 2.282 |
| reverse | 1.311 | 1.257 | 1.285 |
| ledger | 1.279 | 1.326 | 1.253 |
| moving | 1.253 | 1.360 | 1.211 |
| bank | 1.211 | 1.146 | 1.174 |
| csv | 1.302 | 1.102 | 1.137 |
| ranges | 1.105 | 1.185 | 1.114 |
| factors | 1.082 | 1.094 | 1.104 |
| levels | 1.316 | 1.008 | 1.091 |
| search | 1.071 | 1.123 | 1.088 |
| queens | 1.082 | 1.139 | 1.070 |
| energy | 1.075 | 1.183 | 1.044 |
| transpose | 1.044 | 1.049 | 1.028 |
| runs | 0.687 | 0.814 | 1.013 |
| percentile | 1.018 | 1.020 | 0.989 |
| knapsack | 1.083 | 0.983 | 0.961 |
| dice | 0.908 | 0.976 | 0.933 |
| bits | 3.009 | 3.045 | 0.534 |
| utf8 | 1.701 | 0.449 | 0.418 |
| Geometric mean | 1.3073 | 1.2069 | 1.0932 |

On the shared CPU, two changes held up in three direct comparisons.
Each run used seven alternating rounds with both native executables and
Clang on the same core. The table gives median after/merge cycle ratios.

| Program | Run 1 | Run 2 | Run 3 | Executable bytes changed |
| --- | ---: | ---: | ---: | --- |
| blur | 0.895 | 0.904 | 0.895 | yes |
| hex | 1.002 | 0.998 | 0.899 | no |
| bits | 0.162 | 0.161 | 0.164 | yes |

The blur still uses a scalar row loop. The compiler can now prove that
all nine reads are in bounds. It keeps checks when arithmetic might wrap
or a jump could enter the loop body. Bit counts over words or XORs of
two ranges use a read-only kernel with CPU dispatch. The unchanged hex
executable illustrates the noise in individual scores.

## Original suite

The 21 programs used during development scored **1.0617** in a separate
seven-round run at 966c32f. These cycle ratios use the same Clang reference.

| Program | Ratio | Program | Ratio | Program | Ratio |
| --- | ---: | --- | ---: | --- | ---: |
| words | 1.562 | steps | 1.138 | life | 1.005 |
| heapsort | 1.393 | tokens | 1.124 | crc | 0.998 |
| chacha | 1.303 | histogram | 1.116 | lines_fast | 0.993 |
| steps_fast | 1.290 | nbody | 1.075 | sieve_fast | 0.907 |
| sum | 1.255 | sort | 1.070 | matmul | 0.816 |
| distance | 1.218 | mandelbrot | 1.061 | sieve | 0.793 |
| fannkuch | 1.175 | lines | 1.015 | sum_fast | 0.518 |
