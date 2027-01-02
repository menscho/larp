Larp uses prefix expressions. Top-level statements run in order. No main needed.
```larp
(fn twice ((x i64)) i64 (* x 2))
(list xs i64)
(for x (ints i64) (push xs (twice x)))
(var s (i64 0))
(for i 0 (len xs) (+= s (get xs i)))
(print s)
```
Types bool, i8..i64, u8..u64, f32, f64. Positive integers default to u64, negative to i64. Operands must match. Cast as (i64 x). (let a 1) immutable, (var b 0) mutable, (set b a). No shadowing.
(+ a b) (- a b) (* a b) (/ a b) (% a b) (== a b) (!= a b) (< a b) (and p q) (or p q) (not p).
(if p x y) returns a value. (if p action) (do actions...) (while p actions...) (break) (return x). Ranges exclude the end.
(buf b u8 256) zeroed. (put b i v) (slice b i end) (sort xs) (pop xs) (clear xs). Indices are u64. Parameters (ro u8) (rw u8) (list i64).
Read stdin once via (for w (words) ...) or (for line (lines) ...). These are temporary byte views. (word line 0) (parse i64 w) (text_eq w "hi"). ASCII 'a' is u8. (list out u8) (append out "x=" s) (write out) raw. (print a " " b) adds LF.
(dict d u64) (insert d w (+ (lookup d w 0) 1)) (key d i) in insertion order. Keys are bytes or integers.
