# Larp in one page

Prefix forms, `;` comments. Statements at the top level run in order, no `main` needed. Definitions (`fn`, `struct`, `enum`, `result`, `test`, `import`, `extern`) can stand anywhere around them, in any order. Functions do not see top-level variables: pass values as parameters.

```lisp
(struct P (x i64) (y i64))
(result Num i64)
(fn dist ((a P) (b P)) i64
  (+ (abs (- (field a x) (field b x))) (abs (- (field a y) (field b y)))))
(fn fill ((b (rw u8)) (v u8)) void (for i 0 (len b) (put b i v)))
(test near (== (dist (new P 1 2) (new P 4 6)) 7))
(print "distance " (dist (new P 1 2) (new P 4 6)))
```

**Types** `bool u8 u16 u32 u64 i8 i16 i32 i64 f32 f64`, `struct`, `enum`, `result`, `void`. Generic function parameters use a single uppercase letter (`T`). No implicit conversion: `(i64 x)`, `(f64 x)`. Untyped literals are `u64`, `-1` is `i64`, `1.5` is `f64`, `'a'` is `u8`. A leading literal can infer its type from a name, cast, get or lookup on its right. Write `(* 2 x)` or `(* x 2)`.

**Names** `(let k 5)` constant (`_` drops a value), `(var n 0)` variable, `(set n 7)`, `(+= n 1)` and `-= *= /= %= &= |= ^= <<= >>=`. No shadowing. `(var n (i64 0))` for a signed counter.

**Data** `(struct S (a i64) (b u8))`, `(new S 1 2)`, `(field s a)`, `(set (field s a) 3)`. `(enum E A B)`, `(variant E A)`. `(result R i64)`, `(ok R 5)`, `(err R 1)`, `(is_ok r)`, `(unwrap r)`, `(error r)`. `(match x (A 1) ((B C) 2) (else 0))` (without `else`, cases must cover an enum).

**Memory** `(buf b u32 1000)` is a zeroed fixed array, valid to the end of its block. `(list xs u64)` is a growing array (default 1 GiB limit, elements never move): `(push xs v)`, `(pop xs)`, `(append xs ...)`, `(resize xs n)`, `(clear xs)`. `(get b i)`, `(get b i field)`, `(put b i v)`, `(put b i field v)`, `(len b)`, `(slice b from to)`. Parameters are `(ro T)`, `(rw T)`, or `(list T)`. Indices are `u64` and checked. Update an element with `(+= (get b i) 1)`. Recursion is allowed (up to 100000 active calls). There are no closures or generic structs. Use `(release xs)` to zero the current elements and clear the list. Native Windows and Linux x64 can return whole pages.

**Objects** `(let a (shared (new P 1 2))) (let b a) (+= (field b x) 1)` changes `a` too. `(let c (box (unbox a)))` makes a separate object with one owner. Use `(shared P)` or `(box P)` in signatures. A function that only reads takes `(ro (box P))` and accepts both kinds. `(struct Holder (child (shared P)))` can refer to an earlier struct. Copies share the child. Use `(list xs (shared P) 100)` or `(list ys Holder 100)` with explicit limits. `push` keeps a reference and `pop` transfers it. Read them through `(ro (list (shared P)))`. Calls borrow named objects. Cleanup is automatic.

**Keys** `(dict d)` grows on demand; `(dict d 1000)` holds up to 1000 distinct keys (text or integers). `(slot d key)` returns the key's position and adds it if missing, `(find d key)` returns its position or `(len d)`, `(key d i)` is the key as a view. For typed values use `(dict scores i64)`, `(insert scores "a" -3)`, `(lookup scores "a" 0)` with a lazy default. Pass scores as `(dict i64)`.

```lisp
(dict d u64)
(for w (words) (insert d w (+ (lookup d w 0) 1)))
(for i 0 (len d) (let w (key d i)) (print w " " (lookup d w 0)))
```

**Control** `(if c a b)` is a value, `(if c a)` a statement, `(do ...)` groups, `(cond (c1 ...) (c2 ...) (else ...))`, `(while c ...)`, `(for i 0 n ...)` counts `u64` and excludes `n`, `(for x b ...)` visits a buffer/list, `(break)`, `(continue)`, `(return v)`, `(exit 2)`, `(assert c)`. A function returns its last form. Branches ending in `return`, `exit`, `break`, or `continue` fit any type.

**Input** `(for x (ints i64) ...)` checked integers, `(for w (words) ...)`, `(for line (lines) ...)`, `(for c (chunks) ...)` raw bytes. Words and lines are `u8` views of at most 1 MiB; `(lines 5000000)` allows more. `(word line 0)` is the first word, `(part line ',' 2)` the third piece between commas, both empty past the end. `(arg_count)`, `(arg i)`. One pass over stdin; copy with `(copy src dst)` or `(append list src)`.

**Text & Output** `(parse f64 view)` traps on bad text; `(parse Num view)` returns the declared `result`. `(text_eq view "add")`, `(text_lt a b)`. `(print a " " b)` joins items and ends the line: numbers, bools, enums, text, `u8` views, `(fixed x 2)`. `(write view)` prints raw bytes without a newline. `(eprint ...)` goes to stderr.

**Arithmetic** `+ - *` wrap; `+! -! *!` trap on integer overflow. Division by zero traps; `/` truncates toward zero. `& | ^ << >> not and or min max popcnt clz ctz abs sqrt bitnot neg`. `+ * and or min max` take several operands.

**Whole buffers (prefer these — they auto-vectorize)** `(sum b)`, `(sum x b (* x x))`, `(count x b (> x 9))`, `(count_eq b v)`, `(find_eq b v)`, `(map x b (+ x 1))`, `(filter x b (> x 0))`, `(sort b)`, `(sort b x y (< x y))`. Also work on ranges or streams: `(sum (ints))`, `(sum i 1 101 i)`, `(count x (ints) (>= x 200))`.

**Concurrency & Libraries** `(parallel n f view args...)` runs `n` (1..64) parts, concurrently on Windows, over disjoint parts of a `rw` view with no shared mutable state (effect `task`). Built-in modules via `(import "std/NAME")`: `std/time`, `std/file`, `std/net`, `std/http`, `std/sql`, `std/json`, `std/csv`, `std/process`, `std/text` and `std/collections`. JSON, CSV, text, collections and dates are portable. Files, clocks, TCP and HTTP servers support Windows and Linux x64. HTTPS clients, SQL and processes require Windows x64. Local files: `(import "helper.larp")`. OS calls: `(extern "lib.dll" ...)` (effect `native`).

**Failure** A trap prints `CODE@BYTE` to stderr and exits 101.

Commands: `larp run FILE`, `larp check FILE`, `larp test FILE`, `larp build FILE -o EXE [--native] [--target ...]`, `larp optimize FILE`, `larp compact FILE`, `larp diff OLD NEW`, `larp doc NAME`, `larp spec`.
