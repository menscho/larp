# Larp in one page

Prefix forms, `;` comments. Statements at the top level run in order, no main needed. Functions and types can stand anywhere around them but do not see their variables: pass values as parameters.

```lisp
(struct P (x i64) (y i64))
(result Num i64)
(fn dist ((a P) (b P)) i64
  (+ (abs (- (field a x) (field b x))) (abs (- (field a y) (field b y)))))
(fn fill ((b (rw u8)) (v u8)) void (for i 0 (len b) (put b i v)))
(test near (== (dist (new P 1 2) (new P 4 6)) 7))
(print "distance " (dist (new P 1 2) (new P 4 6)))
```

**Types** `bool u8 u16 u32 u64 i8 i16 i32 i64 f32 f64`, `struct`, `enum`, `result`, `void`. No implicit conversion: `(i64 x)`, `(f64 x)`. Untyped literals are u64, `-1` is i64, `1.5` is f64, `'a'` is u8. A literal takes the type of the value to its left: write `(* x 2)`, or `(* (i64 2) x)`.

**Names** `(let k 5)` constant, `(var n 0)` variable, `(let k u64 5)` typed constant, `(set n 7)`, `(+= n 1)` and `-= *= /= %= &= |= ^= <<= >>=`. No shadowing. `(var n (i64 0))` for a signed counter.

**Memory** `(buf b u32 1000)` is a zeroed array with a literal size, valid to the end of its block. `(get b i)`, `(put b i v)`, `(len b)`, `(zero b)`, `(has b v)`, `(first b)`, `(last b)`, `(swap b i j)`, `(slice b from to)`. Parameters are `(ro u8)` or `(rw u8)`. Indices are u64 and checked. Update an element with `(+= (get b i) 1)`. There is no heap, string type or closure, and no recursion: use a buffer as a stack.

**Keys** `(dict d 1000)` holds up to 1000 distinct keys, text or integers. `(slot d key)` is the position of a key and adds it if missing, `(find d key)` is its position or `(len d)`, `(key d i)` is the key as a view. Values go in ordinary buffers:

```lisp
(dict d 50000) (buf n u64 50000)
(for w (words) (+= (get n (slot d w)) 1))
(for i 0 (len d) (print (key d i) " " (get n i)))
```

**Control** `(if c a b)` is a value, `(if c a)` a statement, `(do ...)` groups, `(cond (c1 ...) (c2 ...) (else ...))`, `(while c ...)`, `(for i 0 n ...)` counts u64 and excludes n, `(for x b ...)` visits a buffer, `(break)`, `(continue)`, `(return v)`, `(exit 2)`, `(assert c)`, `(assert_eq a b)`, `(assert_ne a b)`. A function returns its last form. `(if (is_ok r) (unwrap r) (exit 1))` is fine: a branch that leaves fits any type.

**Input** `(for x (ints i64) ...)` checked integers, `(for w (words) ...)`, `(for line (lines) ...)`, `(for c (chunks) ...)` raw bytes. Words and lines are u8 views of at most 1 MiB, `(lines 5000000)` allows more. `(word line 0)` is the first word of a text, `(part line ',' 2)` the third piece between commas, both empty past the end. `(arg_count)`, `(arg i)`. There is one pass over stdin. To keep all of it, copy:

```lisp
(buf all u8 1000000) (var n 0)
(for c (chunks) (+= n (copy c (slice all n (+ n (len c))))))
(let input (slice all 0 n))
```

**Text** `(parse f64 view)` traps on bad text, `(parse Num view)` returns the declared `result`: `(is_ok r)`, `(is_err r)`, `(unwrap r)`, `(unwrap_or r d)`, `(error r)`. `(text_eq view "add")`. Use `(let r (parse Num w))`.

**Output** `(print a " " b)` joins items and ends the line. Items: numbers, bools, text, u8 views, `(fixed x 2)`. `(write view)` prints raw bytes without a newline. `(eprint ...)` goes to stderr.

**Arithmetic** `+ - *` wrap. `+! -! *!` trap when an integer result does not fit: `(set total (+! total x))`. Division by zero traps, `/` truncates toward zero. `& | ^ << >> not and or min max clamp popcnt clz ctz abs sqrt`. `+ * and or min max` take several operands; `and` with none is true, `or` with none is false.

**Whole buffers** `(sum b)`, `(sum x b (* x x))`, `(count x b (> x 9))`, `(find_eq b v)`, `(map x b (+ x 1))`, `(sort b)`. Each also works on ranges or streams where that makes sense: `(sum i 1 101 i)`, `(count x (ints) (>= x 200))`.

**Failure** A trap prints `CODE@BYTE` to stderr and exits 101. `larp eval` and `larp test` also name the file, line, column and source of the trap.

Commands: `larp run FILE`, `larp check FILE`, `larp test FILE`, `larp build FILE -o EXE`, `larp diff OLD NEW` for changed results of pure functions, `larp doc NAME` for one operation.
