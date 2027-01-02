# Larp language reference

Start with the [one-page card](card.md). Read [Using Larp](guide.md) for modules, named types, UTF-8, JSON, application services, workers, advanced UI, agent editing and cross-compilation.

The compiler reads UTF-8 with an optional BOM. Every form is an atom, a JSON string or a parenthesized sequence. A semicolon starts a line comment. Whitespace separates adjacent atoms. Names use ASCII letters, digits and underscore, start with a letter or underscore, and occupy at most 128 bytes. Names are case sensitive. `true` and `false` are reserved. Functions have their own namespace. Types and the words `struct`, `enum`, `result`, `import`, `extern`, `fn`, `test`, `let`, `var`, `set`, `buf`, `get`, `put`, `len`, `if`, `do`, `for`, `while`, `break`, `continue`, `assert`, `read`, `write`, `print`, `and`, `or`, `not`, `min`, `max` and `slice` are reserved. A function of the program wins over any other built-in name.

## Short programs

```larp
(fn sq ((x u64)) u64 (!) (* x x))
(test nine (== (sq 3) 9))
(print (sum x (ints) (sq x)))
```

Types, functions and tests may stand anywhere at the top level. The remaining statements run in order as the body of an implicit `main` with inferred effects and exit status zero. Their variables are not visible in functions. Each statement must return `void`, or be a `copy`, `slot`, `push` or `pop` whose result is not needed. `(let _ x)` drops any other result. Use an explicit `main` instead when you need a custom exit status or effect limit. A file may use only one entry style.

## Functions and effects

```larp
(fn twice ((x u64)) u64 (!) (* x 2))
(fn show ((n u64)) void (! out) (print n))
(fn main () i32 (show (twice 21)) 0)
(test answer (== (twice 21) 42))
```

A parameter is a pair of name and type. Each body evaluates in order and returns its last form. All earlier forms must produce `void` or, like `copy` and `slot`, have a purpose besides their result. A call may refer to a function declared later. The entry point is `main` with no parameters and an `i32` result. Libraries can be checked or tested without an entry point. The entry point cannot be called.

Functions can call themselves and each other. Every activation has its own variables and buffers, which start at zero.

```larp
(fn fact ((n u64)) u64 (if (< n 2) 1 (* n (fact (- n 1)))))
```

At most 100,000 calls of one group of mutually recursive functions can be active at a time. The next call traps with `R_STACK` at its position. The compiler sizes the stack for this depth, so a deep recursion never crashes. Buffers of a recursive function may take 64 MiB per activation. Native executables reserve addresses for all levels and the system supplies memory for those that the program touches. `growing_bytes` in the report is the most this can become. `storage_bytes` does not contain it, `--max-storage` counts both. If the system has no memory left, the program traps with `R_MEMORY`. Recursive programs run in the evaluator and with the fast backend.

One uppercase letter that is no declared type stands for a scalar or named value type in a signature.

```larp
(fn most ((a T) (b T)) T (if (> a b) a b))
(fn insert ((xs (list T)) (i u64) (x T)) void
  (var k (len xs))
  (push xs x)
  (while (> k i) (put xs k (get xs (- k 1))) (-= k 1))
  (put xs i x))
(print (most 3 4) " " (most 2.5 1.5))
```

Each call decides the types from its arguments, in order. Bare numbers come last, so `(most 3 x)` uses the type of `x`. If all are bare, the first one counts as `u64`, `i64` or `f64` as usual. Inside the function the letter is a type name like any other, as in `(T 0)`, `(buf b T 9)` or `(list xs T)`. The result can only use a letter that a parameter uses too. The compiler makes and checks one copy for every combination of types in use, reports it as `most:f64` and adds the types to its errors. It does not check a generic function that nothing calls. A program can have 1,024 copies. Worker functions cannot be generic.

The compiler infers the `in`, `out`, `args`, `random`, `ui`, `fs`, `net`, `vault`, `task`, `time` and `native` effects across calls. An optional effect list after the result type sets an upper bound, such as `(! in out)`. `(!)` forbids all external effects. Buffer mutation is tracked separately through writable parameters. Assertions and runtime traps can still terminate a function with `(!)`. Unreachable branches participate in checking.

A test has no parameters, permits no external effects and returns `bool`. Tests are compiled into a separate executable in source order. False, a trap or an abnormal exit stops the run. The normal executable excludes tests and definitions reachable only through tests.

## Values and evaluation

```larp
(let x 7)
(var total (i32 0))
(for i 0 x (set total (+ total (i32 i))))
(print total)
```

`let` binds an immutable scalar, a text or a view such as `(slice b 2 5)`. `var` permits `set` of the same type. For numeric variables, `(+= n x)` is equivalent to `(set n (+ n x))` and reads the old value before evaluating `x`. The same holds for `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `<<=` and `>>=`. Parameters and loop indices are immutable. Bindings cannot shadow active names. The name `_` binds nothing and can repeat, as in `(for _ 0 3 ...)`. Put declarations directly in function, test, loop, `do` or top-level bodies. A `do` expression introduces a scope and can return a scalar. Each operand is evaluated once from left to right. `if`, `and` and `or` evaluate only selected operands.

| Form | Rule |
| --- | --- |
| `(if condition yes no)` | Condition is bool. Branches have the same type. A branch that ends with `return`, `exit`, `break` or `continue` fits any type, and a literal beside a statement does nothing |
| `(if condition action)` | Action returns void |
| `(cond (c1 body...) (c2 body...) (else body...))` | The first true clause. Without `else` it returns void |
| `(match x (case body...) ((case case) body...) (else body...))` | Compare `x`, evaluated once, with variants, integers, characters or bools. Without `else`, the cases must cover every variant |
| `(for i start end body...)` | Evaluate u64 bounds once and visit start up to but excluding end |
| `(for x b body...)` | Visit the elements of a buffer or view in order |
| `(for x (ints i64) body...)` | Visit decimal values from stdin |
| `(for line (lines) body...)` and `(for w (words) body...)` | Visit read-only views of text from stdin |
| `(for b (chunks) body...)` | Visit read-only byte buffers from stdin |
| `(for_u64 x scratch body...)` | Bind one unsigned decimal value per iteration until EOF |
| `(while condition body...)` | Reevaluate before each iteration |
| `(break)` and `(continue)` | Target nearest active loop |
| `(return value)` | Leave the function. Without a value in a void function |
| `(exit status)` | End the program with an `i32` status after writing pending output |
| `(assert condition)` | False triggers `R_ASSERT` |
| `(do body...)` | Last value or void for an empty block |

### Sums

| Expression | Result |
| --- | --- |
| `(sum i 1 101 (* i i))` | Sum the squares of 1 through 100 |
| `(sum (ints))` | Sum unsigned decimal values from stdin |
| `(sum x (ints 1024) (* x x))` | Sum squared input values with 1 KiB of scratch |
| `(sum (chunks))` | Sum raw byte values, including separators |
| `(sum b (chunks) (count_eq b 10))` | Count LF bytes |
| `(sum (slice b lo hi))` | Sum elements at indices from `lo` up to but excluding `hi` |

Ranges evaluate both bounds once. A mapped sum binds its item exactly as `for` does and adds one number per iteration. Unsigned results add modulo 2⁶⁴ in `u64`, signed ones in `i64` and floats in `f64`. Use `do` for multiple steps. `continue` skips the current contribution and `break` returns the accumulated value. Empty sums return zero.

Buffer sums take a name or slice. Unsigned elements and Boolean true counts produce `u64`. Signed sums wrap at `i64` width. Floating-point inputs accumulate in order in `f64`.

## Numbers

The integer types are `u8`, `u16`, `u32`, `u64` and their signed `i` counterparts. The float types are `f32` and `f64`. Literals default to `u64` for nonnegative integers, `i64` for negative integers, and `f64` for decimals with a point or exponent. Hexadecimal integers use `0x` and have no sign. `'a'` is the ASCII code of a character, a `u8` by default. An expected numeric type can determine a literal's type, for example in a function argument or assignment. A binary operation checks its right operand against its left operand. If there is no expected numeric type, a literal on the left can take its type from a named scalar, numeric cast, element read from a named buffer or list, or typed dictionary lookup on the right. This preserves operand order. Out-of-range literals are errors. Use `(i32 x)` or another type name for an explicit conversion.

| Operands | Forms |
| --- | --- |
| Same numeric type | `+` `-` `*` `/` `min` `max`, unary `neg` |
| Same integer type | `%` `&` `\|` `^` `<<` `>>`, unary `bitnot` |
| Same numeric type or bool | `==` `!=` |
| Same numeric type | `<` `>` `<=` `>=` |
| Booleans | `and` `or`, unary `not` |
| Two or more operands | `+` `-` `*` `&` `\|` `^` `min` `max` `and` `or` |
| Any integer | `popcnt`, `clz` and `ctz` return a `u64` count |

Where a value of an enum is expected, the name of a variant is enough: `add` instead of `(variant Kind add)`. This holds on the right of `==`, for arguments, fields, elements and cases. A binding of that name wins. `print` and `append` show a variant by its name.

```larp
(enum Kind num add mul)
(fn apply ((k Kind) (a i64) (b i64)) i64
  (match k
    (num a)
    (add (+ a b))
    (mul (* a b))))
(print (apply add 2 3) " " (if (> (arg_count) 0) "some" "no") " arguments")
```

`if`, `cond` and `match` can select a text or view wherever one is read. Each choice is then a single form, and at most one of them can be a buffer instead of a text, a list or a view of one.

`popcnt` counts set bits. `clz` and `ctz` count leading and trailing zero bits. All three use the exact width of the argument, including for signed values. On zero both zero-count operations return that width. For example, `(clz (u8 1))` returns 7 and `(popcnt (i8 -1))` returns 8.

Integer addition, subtraction, multiplication and negation wrap at the operand width. Integer casts keep the low bits with two's-complement interpretation. Integer division truncates toward zero. Remainder follows the dividend's sign. Both trap on zero divisors and signed minimum with −1. Shift counts outside the bit width trap. Signed right shift is arithmetic on the supported backend.

`(+! a b)`, `(-! a b)` and `(*! a b)` are the checked versions for integers. If a result does not fit the type, the program traps with `R_OVERFLOW` at the right operand. They take several operands like `+`, and `(set total (+! total x))` is a checked update.

Casts to bool compare with zero. A float converted to an integer must fall within the half-open interval from the destination minimum to one past the maximum before truncation. NaN and infinity trap on conversion to integer. Narrowing a finite `f64` outside the `f32` range also traps, infinity and NaN pass. Floats use host operations with contraction disabled. A literal is rounded once, to the type it takes.

`(abs x)` takes a signed integer or a float. The minimum of a signed type stays itself, as with `neg`. `(sqrt x)` takes a float and is correctly rounded. A negative operand gives NaN.

`min` and `max` return the other operand if one is NaN and order −0 below +0, so their result does not depend on the order of the operands. A printed float is the shortest text that reads back as the same value. NaN prints as `nan`. `(fixed x 2)` as a print item shows 0 to 17 decimals, rounded half to even from the exact value.

## Fixed memory and slices

```larp
(fn mark ((bytes (rw u8))) void (!)
  (for i 0 (len bytes) (put bytes i 1)))
(test alias
  (buf bytes u8 4)
  (mark (slice bytes 1 3))
  (and (== (get bytes 1) 1) (== (get bytes 3) 0)))
```

`(buf name T count)` declares a zero-initialized, fixed-size array of scalars or named values. Its count must be a positive integer literal. The compiler reserves space for each live buffer. Repeated entries zero the contents again. A Boolean buffer uses one byte per element. Lengths and indices count elements.

`(len b)` yields a `u64` length. `(get b i)` reads a scalar. `(put b i x)` writes one, after checking the index and then evaluating `x`. `(+= (get b i) x)` and the other updates change an element in place. They evaluate `b` and `i` once, check the index, read the old value and then evaluate `x`. The index is `u64` and must be less than the length. A slice `(slice b start end)` borrows the half-open range satisfying `0 <= start <= end <= len`. Checks known to fail for literal indices on fixed buffers are diagnosed during checking. Other accesses are guarded at runtime. Zero-length slices are valid.

A `(ro T)` parameter can read a buffer. A `(rw T)` parameter also permits mutation. A writable argument must be the sole reference to its underlying buffer for that call. This conservative rule applies even to disjoint slices of one buffer. Borrowed buffers cannot be stored, copied as scalar values or returned. Use a name or an inline slice wherever a buffer operand is required.

`(count_eq b value)` returns the number of elements equal to `value` as a `u64`. It accepts a buffer or slice of any scalar type. Empty ranges return zero.

`--max-bytes` limits growing memory and the sum of declared buffers reachable from the selected roots, counting each declaration once, even inside branches. Roots are main for executable builds, all tests for test builds, and all non-test functions for libraries checked without main. This sum excludes stack, code, compiler, static text, I/O and OS allocations. Resource limits include 4 MiB of source, 250,000 syntax nodes, a maximum node depth of 64 from root depth zero, 64 parameters per function, a call depth of 128 between functions that are not recursive and 2,147,483,647 bytes of declared buffers.

`buffer_bytes` includes private stream scratch. `storage_bytes` is what the program reserves after reuse. Every buffer starts at a multiple of 16 bytes, and a `bool` takes one byte. Use `--max-storage N` to cap this payload. The compiler reserves separate space for simultaneously live buffers. Within a sequence the compiler releases a buffer after the last statement mentioning it. A loop, branch or window counts as a whole statement. Later buffers can occupy freed intervals between live allocations. It can also reuse space across disjoint lexical scopes and functions with equal maximum remaining call depth, which cannot call each other. Fresh `buf` values always start at zero. The compiler may clear reused storage, which costs time. These sizes exclude other process memory.

```larp
(buf b u8 1024) (put b 0 7)
(buf a u8 1024) (assert (== (get a 0) 0))
```

This program passes `--max-storage 1024`. The same program fails `--max-bytes 1024` because the declarations total 2048 bytes.

## Typed dictionaries

```larp
(dict counts u64)
(for w (words) (insert counts w (+ (lookup counts w 0) 1)))
(for i 0 (len counts)
  (let w (key counts i))
  (print w " " (lookup counts w 0)))
```

A declaration `(dict d T)` creates a growing table with values of a stored type T, including records. A function takes it as `(d (dict T))`. The key rules and insertion order are the same as for a growing dict. `(insert d k v)` evaluates the key view or integer and the value before adding or replacing the entry. A view is read at insertion time. `(lookup d k fallback)` evaluates the fallback only for missing keys and does not add them. Use `len`, `find` and `key` as usual. A typed table rejects `slot`, which would add a key without a value. The reported growth budget includes space for up to 2^26 values.

For a fixed table use `(dict scores i64 100 2000)`. It stores up to 100 keys using up to 2000 key bytes, plus 100 values. Omitting the last number reserves 16 key bytes per key. A fixed table counts against the buffer budget and can be local to a recursive function. Inserting a new key beyond either limit traps with `R_DICT`. Replacing a value still works at capacity.

## Growing memory

```larp
(fn squares ((xs (list u64)) (n u64)) void (for i 0 n (push xs (* i i))))
(list xs u64)
(squares xs 1000)
(print (len xs) " " (sum xs) " " (pop xs))
(list out u8)
(append out "x = " (get xs 3) ", half " (fixed 0.5 2))
(print out)
```

`(list name T)` declares an empty list. Its elements never move, because the program reserves the addresses at the start and the system supplies memory for the parts in use. The address range stays reserved. `(clear xs)` drops the length and keeps the bytes. `(release xs)` zeroes the current elements and drops the length. Existing slices still refer to the same addresses and see the zeros. Previously removed elements beyond the current length are unaffected. Windows x64 decommits whole pages and Linux x64 requests that the kernel discard them. Other targets and the evaluator zero the bytes. Release does not lower the declared storage budget.

| Form | Meaning |
| --- | --- |
| `(push xs v)` | Evaluate `v`, add it at the end and return its position. The position can be ignored |
| `(pop xs)` | Remove and return the last element, which can be ignored. `R_BOUNDS` if the list is empty |
| `(append xs item...)` | Add all items, after evaluating them. A `u8` list takes everything that `print` takes, without a line feed. Other lists take buffers and views of their type. A list with shared objects takes other lists of its type |
| `(resize xs n)` | Set the length. New elements are zero |
| `(clear xs)` | Set the length to zero |
| `(release xs)` | Zero the current elements, discard whole pages where supported and set the length to zero |

A list without shared objects can also be used as a buffer of its current length. `get`, `put`, `+=`, `len`, `for`, `slice`, `sort`, `sum`, `count`, `map`, `filter`, `print`, `write`, `parse` and parameters `(ro T)` and `(rw T)` accept it. Such a view keeps the length that it started with. In `(f xs (push xs 1))` the view for `f` is made before the push, so push first. It stays valid when the list grows, and after `pop` or `clear` it still shows the old elements until new ones replace them. A list cannot be appended to itself. `(append xs 'a')` adds the text `97`, so use `push` for one byte.

A list holds at most 1 GiB, or 32 MiB in a function that calls itself, where every activation has its own. `(list name T limit)` sets the largest number of elements instead, up to 1 TiB. Exceeding the limit traps with `R_LIST` at the whole form.

A parameter `(xs (list T))` takes the list itself, so the function can change its length. A parameter `(d dict)` takes a dict. Both count as writable, so no other argument of the call can refer to the same one.

Lists, buffers and views can hold structs without shared fields, enums and results. `(get ns i)` copies the whole value, `(field (get ns i) f)` reads only the field, and `(set (field (get ns i) f) v)`, `+=` and the other updates change a field in place. Shorter, `(get ns i f)` and `(put ns i f v)` name the field directly, also through several levels and as a place for `set` and `+=`. Use lists of positions for recursive trees and cyclic graphs.

Recursion, lists and dicts without a size work on all console targets. Native programs reserve virtual addresses. On `wasm32-wasi`, the runtime grows linear memory as needed and saves recursive calls there. The 4 GiB address space includes static data, buffers, saved registers and earlier allocations retained for views. A program can trap with `R_MEMORY` before reaching its declared limits.

```larp
(struct Node (value i64) (left u64) (right u64))
(fn insert ((t (list Node)) (v i64)) void
  (let new (push t (new Node v 0 0)))
  (if (== new 0) (return))
  (var i 0)
  (while true
    (let less (< v (get t i value)))
    (let next (if less (get t i left) (get t i right)))
    (if (!= next 0) (do (set i next) (continue)))
    (if less (put t i left new) (put t i right new))
    (return)))
```

`growing_bytes` in the report is the most that lists, growing dicts, heap objects and recursive calls can add to `storage_bytes`. `--max-storage` counts both. `--max-bytes` counts it too. Programs with these features run in the evaluator and with the fast backend.

## Individual heap objects

`(new S ...)` constructs a struct value. Assigning that value copies it. Wrap a struct value in `box` or `shared` to allocate a single mutable object. Both support ordinary field reads and updates, including nested fields. A `let` fixes the binding and still allows field updates.

```larp
(struct Counter (value u64))
(fn make ((n u64)) (shared Counter) (shared (new Counter n)))
(fn inc ((p (shared Counter))) void (+= (field p value) 1))
(let a (make 41))
(let b a)
(let c (box (unbox a)))
(inc b)
(print (field a value) " " (field b value) " " (field c value))
```

This prints `42 42 41`. `(unbox a)` copies the current struct value from either kind of object and leaves the object alive.

- A `(shared S)` binding can be copied, returned or reassigned with `set` on a `var`. Each copy refers to the same object. Replacing a binding leaves other copies intact. The last owner releases the block. The compiler skips reference counting for short borrows and aliases of fixed bindings.
- A `(box S)` has one owner. Pass its name to a function to borrow it for the call, at most once in that call unless every borrow is `ro`. The callee can change fields. It cannot keep or return a borrowed box. Return a fresh box, use a local box as the final value of its declaring block, or use `(return name)` to transfer a local box to the caller. A box binding cannot be reassigned or copied.
- A `(ro (box S))` parameter is for a function that only reads an object. It accepts a box and a shared object, because a reader does not care who owns it, and gets the address of the fields without a copy or a change of the count. `(ro (shared S))` means the same. One box can be passed several times in a call if all of these parameters are `ro`.
- Everything that a read-only object refers to is read-only as well. `(let c (field p child))`, `(let q p)` and `(let all (unbox p))` give a part a name that is read-only too and keeps it alive. A write, and any use that could permit one later, fails with `E_READONLY`: a `var`, a result, an element, a field of a new struct or a parameter without `ro`. Another `(shared S)` name can still change the object during the call, and the function sees that change.
- Arguments and updates evaluate left to right. An update selects the object and reads the old field before running its right operand. If that operand replaces a shared variable, the write still goes to the original object. Field reads produce values. There are no persistent borrows of fields.
- A struct field can own a `(shared S)` reference to an earlier struct. Every field must be initialized. A field cannot own a box. Because each link points to an earlier type, cycles are impossible.

```larp
(struct Counter (value u64))
(struct Pair (left (shared Counter)) (right (shared Counter)))
(let c (shared (new Counter 41)))
(let pair (box (new Pair c c)))
(let saved (unbox pair))
(+= (field (field pair left) value) 1)
(set (field pair right) (shared (new Counter 7)))
(print (field (field saved right) value) " " (field (field pair right) value))
```

This prints `42 7`. Copying a struct, including with `unbox`, copies each shared handle. Both copies refer to the same children until a field is replaced. A fixed struct value allows updates to a child's fields but keeps the same child. A `var` or heap object also allows replacement. When a parent is released, it drops its reference to each child. A child lives as long as any owner remains.

Handles and structs with shared fields, including nested fields, can be local bindings, explicitly typed parameters and function results. They cannot be elements of buffers or dictionaries, payloads of result types, generic arguments, integers, arguments to external functions or values sent to a parallel worker.

Blocks are reused by size on normal scope exit, return, break and continue. A local object used only through its fields can keep those fields in registers. For other locals that cannot escape a nonrecursive function, the compiler can assign a fixed offset in the heap arena and skip allocation and release inside a loop. Reassigning a `(shared Counter)` still allows a local `(box Counter)` to use a fixed offset.

A box uses the struct size rounded up to eight bytes. A shared object adds one eight-byte reference count. Each shared field occupies eight bytes. The compiler includes a conservative bound for live blocks and temporaries in `growing_bytes`, `--max-bytes` and `--max-storage`. It counts each child and its descendants as potentially distinct, even if several fields refer to the same object. Recursive functions count each possible activation. The arena grows on demand. Its address takes eight bytes of `storage_bytes`. Dynamic allocation also needs an eight-byte cursor and one eight-byte free list head per block size.

### Lists with shared objects

Use an explicit element limit for a list of shared handles or structs with shared fields. Pass the list as `(list (shared S))` or `(list RecordName)`. Boxes have one owner and cannot be list elements.

```larp
(struct Counter (n u64))
(fn inc_all ((xs (list (shared Counter)))) void
  (for x xs (+= (field x n) 1)))
(list counters (shared Counter) 8)
(let c (shared (new Counter 40)))
(push counters c)
(push counters c)
(inc_all counters)
(let saved (pop counters))
(clear counters)
(print (field saved n))
```

This prints `42`. Each occupied slot owns one reference per handle. `get` copies an element, `put` and `set` replace it, and `pop` transfers it to the caller. Ignoring a pop drops the element. `clear`, `release` and leaving the scope drop all remaining elements. The memory budget includes the slots and a separate object tree for each possible element, even when elements share objects.

Use `len`, `for`, `(sum x xs expression)` and `(count x xs predicate)` to inspect these lists. A loop borrows each element. It can change a shared object's fields through the loop variable. Replacing entries, changing the length or passing the list to a function that can change it during iteration gives `E_ALIAS`. The same rule protects an index during evaluation and a selected slot until its assignment completes. `(append xs ys)` adds the elements of other lists of the same type, and each new slot owns a reference. These lists provide no raw buffer views, slices, `resize`, `map`, `filter` or `sort`.

A `(ro (list (shared S)))` or `(ro (list RecordName))` parameter is for a function that only reads the list. It supports `len`, `get`, `for`, `sum` and `count`. The elements are read-only in the same way as a `(ro (box S))` object, so they cannot be changed, stored or given to a parameter without `ro`. One list can be passed to several such parameters, also while a loop visits it.

## Keys

```larp
(dict d 50000)
(buf n u64 50000)
(for w (words) (+= (get n (slot d w)) 1))
(for i 0 (len d) (print (key d i) " " (get n i)))
```

`(dict name keys bytes)` declares an empty table of at most `keys` distinct keys with at most `bytes` in total. Both are positive integer literals. The byte count defaults to 16 per key. A dict follows the scope, lifetime and budget rules of a buffer. `(dict name)` without sizes grows up to 67 million keys with 1 GiB in total. Functions that call themselves need a size or a dict as a parameter.

Each key gets the next position, beginning at 0. Values live in ordinary buffers at the same position, so one dict can serve any number of columns of any type, and a loop over positions visits keys in the order of their first use.

| Form | Result |
| --- | --- |
| `(slot d key)` | The position of a key. A new key is added. A full table traps with `R_DICT` |
| `(find d key)` | The position, or `(len d)` if the key is missing |
| `(key d i)` | A read-only byte view of the key at a position |
| `(len d)` | The number of keys |

A key is a text, a `u8` view or an integer. An integer counts as its 64-bit value in eight little-endian bytes, so `(i8 -1)` and `-1` are the same key and `1` differs from `"1"`. Keys cannot be removed. The hash has no secret seed. An attacker who controls the keys can make lookups slow, never wrong.

To list keys by value, sort a list of positions: `(sort order x y (> (get n x) (get n y)))`.

## Counting, searching and transforming

```larp
(print (count ms (ints) (>= ms 200)))
```

`count` accepts a buffer, a stream, or a start and exclusive end, followed by a Boolean predicate. The binding is the current element, number, chunk or range index. The result is a `u64` count of true results. Empty inputs produce zero. A chunk counts as one item. For a count of individual bytes in a stream, use `(sum b (chunks) (count_eq b 10))`.

`(find_eq b value)` evaluates the buffer and value once. It returns the first matching zero-based index as `u64`, or `(len b)` if the value is absent. Indices are relative to the selected slice. Floating-point comparisons use ordinary equality. For byte buffers, speed builds can use SSE2 on x64 and wider instructions with `--native`. A recognized first-match loop also uses this search and leaves its existing destination unchanged on a miss.

```larp
(buf bytes u8 256)
(let n (read bytes))
(let end (find_eq (slice bytes 0 n) 10))
(let kept (filter c (slice bytes 0 end) (!= c 13)))
(map c (slice bytes 0 kept) (if (and (>= c 97) (<= c 122)) (- c 32) c))
(write bytes kept)
```

`map` replaces each element of a writable buffer or slice with an expression of the same type. `filter` moves selected values to the beginning in order and returns the length of the compacted prefix. Use that prefix, since the tail can still contain old data. The original buffer length stays fixed. Both visit in index order, snapshot the current element and evaluate the expression once per visited item. Explicit mutations inside an expression can affect later iterations. `continue` skips a contribution or write. `break` stops the operation and retains the partial result. The [streaming filter](../examples/filter.larp) illustrates processing more than one read.

`(sort b)` orders a buffer or slice of any scalar type in place, ascending. NaN comes last and −0 before +0.

`(sort b x y condition)` orders any elements so that `x` goes before `y` if the condition is true, as in `(sort ps x y (> (field x cost) (field y cost)))`. Elements that go neither before nor after each other keep their order. It needs memory of the same size for the time of the sort. For a buffer of fixed length that counts as storage, otherwise as 1 GiB of `growing_bytes`, and more elements trap with `R_LIST`. `(text_lt a b)` compares two texts by their bytes, so `(sort order x y (text_lt (key d x) (key d y)))` sorts the positions of a dict by key.

## Parsing text

```larp
(result Num i64)
(for w (words)
  (let r (parse Num w))
  (if (is_ok r) (print (unwrap r)) (eprint w " failed with " (error r))))
```

`(parse T view)` reads the whole view as a number of type `T` and traps with `R_PARSE` if it cannot. `(parse Name view)` with a declared result type returns error 1 for malformed text and 2 for a value outside the type. Integers are decimal digits with an optional minus sign for signed types. Floats also take a fraction and an exponent and round once.

Two forms take a text apart without copying it. Both count from 0, return a read-only view and give an empty view past the end.

| Form | Result |
| --- | --- |
| `(word text i)` | The i-th word. Words are separated by runs of spaces, tabs, CRs and LFs |
| `(part text ',' i)` | The i-th piece between single separator bytes. Pieces can be empty. There is no quoting |

```larp
(dict d 1000) (buf sum i64 1000)
(for line (lines)
  (assert (and (> (len (word line 1)) 0) (== (len (word line 2)) 0)))
  (+= (get sum (slot d (word line 0))) (parse i64 (word line 1))))
(for i 0 (len d) (print (key d i) " " (get sum i)))
```

Each call searches from the start of the text, so a loop over very many pieces of one text is slow. Use `(words)` or `(ints)` for long input.

`(arg_count)` and `(arg i)` give the program arguments as read-only UTF-8 views. They have the `args` effect.

## Cryptography

Windows 10 and later provide the [CNG algorithm handles](https://learn.microsoft.com/en-us/windows/win32/seccng/cng-algorithm-pseudo-handles) used here. Every operand marked as bytes accepts a `u8` buffer or slice. No input is implicitly decoded from hex. Provider errors trap with `R_CRYPTO`. API-internal memory belongs to Windows and is outside the static buffer report.

```larp
(buf digest u8 32)
(sha256 (chunks 8192) digest)
(print_hex digest)
```

- `(sha256 data dst)` and `(hmac_sha256 key data dst)` write exactly 32 bytes to a separate writable buffer. Data can be bytes, a JSON string encoded as UTF-8 without a terminator, or `(chunks [capacity])`. The latter consumes stdin to EOF for one digest and requires `in`. HMAC keys are byte buffers. An output cannot share a root with any input, even via disjoint slices. [BCryptHash](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcrypthash) handles one-shot inputs. [BCryptHashData](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcrypthashdata) accepts consecutive chunks.
- `(random_bytes dst)` fills a writable byte view using the [Windows system RNG](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptgenrandom). It requires `random`. `(print_hex bytes)` writes lowercase hexadecimal and LF with the `out` effect.
- `(wipe bytes)` overwrites the selected writable bytes with zeros using volatile writes. Other copies, registers, UI text, OS buffers and previously printed output are outside its scope.

### Authenticated messages

```larp
(buf key u8 32)
(random_bytes key)
(buf msg u8 3)
(put msg 0 97) (put msg 1 98) (put msg 2 99)
(buf packet u8 31)
(aes_seal key msg packet)
(wipe msg)
(buf decoded u8 3)
(if (aes_open key packet decoded) (write decoded))
(wipe decoded)
(wipe key)
```

`(aes_seal key plaintext [aad] packet)` uses Windows AES-256-GCM and requires `random`. Each call obtains a fresh 12-byte random nonce. The exact output format is `nonce || ciphertext || 16-byte authentication tag`. The optional associated-data buffer is authenticated separately and must be supplied again when opening. It is absent from the packet. This is a one-message API. The destination length is exactly the plaintext length plus 28 bytes.

`(aes_open key packet [aad] plaintext)` returns `true` only on successful authentication. On an authentication mismatch it clears the output and returns `false`. Check the result before using the plaintext. Length errors are separate and cause `E_LENGTH` or `R_BOUNDS`. The key must be 32 bytes. Both the key and the writable destination must have roots separate from each other and the other operands. Slices of length zero are valid for empty payloads. Encryption and decryption call [BCryptEncrypt](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptencrypt) and [BCryptDecrypt](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptdecrypt).

The example key is temporary. Real applications need independent key storage, rotation and a per-key usage limit appropriate to randomly generated nonces. Never reuse a nonce under a key. See [Microsoft's guidance](https://learn.microsoft.com/en-us/windows/win32/secbp/best-practices-for-the-security-apis). Larp supplies no password derivation, replay protection or transport protocol. The new bindings are experimental and have had interoperability testing only.

## Threads

```larp
(fn squares ((part (rw u64)) (add u64) (at u64)) void
  (for i 0 (len part)
    (let x (+ at i))
    (put part i (+ (* x x) add))))
(buf xs u64 1000000)
(parallel 6 squares xs 1)
```

`(parallel n f xs arg ...)` splits a buffer, list or slice into `n` parts of nearly equal size, from 1 to 64, and calls `f` once for each part at the same time. The function gets the part, the other arguments and last the place of the first element of the part. It returns nothing. The other arguments are values or `(ro T)` views, so no part can see what another one writes. For a result, split a small buffer with one element for each part, and choose the work by its place:

```larp
(fn total ((out (rw u64)) (xs (ro u64)) (at u64)) void
  (let n (/ (+ (len xs) 5) 6))
  (let from (min (* at n) (len xs)))
  (put out 0 (sum (slice xs from (min (+ from n) (len xs))))))
(buf sums u64 6)
(parallel 6 total sums xs)
(print (sum sums))
```

The result is the same as with one call after the other, also if parts trap: the program reports the first part that does. Every part has its own buffers, lists and dicts, so the function can use them freely. `storage_bytes` counts them once. Parts cannot read input, print, use arguments or windows, or start parts (`E_EFFECT`). A call with parts has the effect `task`.

Threads start with the first call and wait for the next one, which then costs about 10 microseconds. They exist on Windows. On other targets and in the evaluator the parts run in order.

## Native windows

A `window` runs one Windows dialog until closed. The compiler generates a static UTF-16 dialog template and the OS creates the controls. The `ui` effect is inferred through calls. A program with UI and no `in` or `out` effects uses the Windows GUI subsystem. Standard stream effects keep a console. UI builds use Windows 10 version 1703 or later for [per-monitor DPI awareness](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setprocessdpiawarenesscontext). Default speed builds include a [visual styles manifest](https://learn.microsoft.com/en-us/windows/win32/controls/cookbook-overview). Size builds use classic controls.

```larp
(var done 0)
(window "Tasks"
  (label title "Completed tasks")
  (output total "0")
  (row (button add "&Add one") (button reset "&Reset"))
  (on add (+= done 1) (show total done))
  (on reset (set done 0) (show total done)))
```

A window needs a literal title and one or more controls. Each control takes a unique local identifier and a literal caption. `label` displays text, `input` is a single-line text edit, `output` is a selectable read-only field and `button` triggers a handler. Put one to four controls in a `row` to split the width evenly. Other controls occupy their own row. The fixed layout supports at most 64 controls and 65,534 bytes of template data. Choose a number of rows and caption lengths that fit the target display.

- Each button needs one `(on button actions...)` handler. An optional `(on start actions...)` runs when the window opens. `start` is reserved as a control name. Handlers return void. They can mutate surrounding variables. A local buffer starts zeroed on every event. `(close)` requests closure after the current action. Escape and the title-bar close button also close the window.
- `(enable id bool)` enables or disables a control in an event handler. Disabled controls ignore user input. See [counter](../examples/counter.larp).
- `(show id value)` accepts a text literal, integer or Boolean. `(show_hex id bytes)` displays up to 128 bytes. Both target a label, output or button. `(read_text input dst)` writes UTF-8 to a writable byte buffer without a terminator, and returns the byte count as `u64`. Use `(slice dst 0 n)`. Empty input yields zero. Insufficient capacity traps with `R_BOUNDS`.
- Text literals for controls are limited to 1,024 UTF-16 code units, with no NUL or leading U+FFFF. Input is limited to 1,024 UTF-16 units. A 3,072-byte buffer accommodates any valid text of that size. The [fingerprint example](../examples/fingerprint.larp) handles Unicode. The edit control retains its own copy.
- The [event loop](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmessage) blocks when idle and uses [dialog keyboard navigation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-isdialogmessagew). All actions run on the same thread. Long computations can block input. A basic window runs alone. Use the 0.5 windows group for multiple simultaneous dialogs. `break` and `continue` cannot target loops outside the handler. GUI failures trap with `R_UI`. A GUI-only process can lack a standard error handle.

## Libraries

A program can use modules that come with the compiler. They are written in Larp, and only the functions that a program reaches become part of it. The JSON, text and collection modules and UTC date functions are portable. Linux x64 also supports `std/file`, the clock and sleep functions of `std/time`, TCP in `std/net` and the server in `std/http`. Local time zone conversion, the HTTP client, `std/sql` and `std/process` require Windows x64.

### CSV

`(import "std/csv")` provides a portable byte-oriented reader and writer. See [the complete example](../examples/csv.larp).

```larp
(import "std/csv")
(list text u8)
(list fields CsvField)
(let row (csv_read "one,\"two,three\"" 0 text fields))
(if (is_ok row)
  (print (slice text (get fields 1 start) (get fields 1 end))))
```

`(csv_read src at text fields)` reads one row beginning at byte `at` in a read-only byte view. It replaces the output lists with decoded bytes and half-open byte ranges in those bytes. The result `CsvRow` holds the next offset on success. At the end of the input it returns the same offset and zero fields. On malformed input or an offset past the end, both lists are empty and the error is the offending offset. An unclosed quote points at the end of the input.

The separator is a comma. LF and CRLF end records outside quotes. The final newline is optional. A blank line contains one empty field. Quoted fields allow commas, CR and LF and encode a literal quote with two quotes. Spaces are data. A bare CR outside quotes, a quote inside an unquoted field or extra bytes after the closing quote fail the row.

`(csv_write_field src out)` appends one field to a byte list. It quotes empty fields and fields containing a comma, CR, LF or quote. Supply separators and record endings separately. The functions do no character conversion. List growth is subject to the normal list limits.

### Text and collections

~~~larp
(import "std/text")
(import "std/collections")
(list out u8)
(trim "  abc  " out)
(append out " ")
(hex_u64 255 out)
(print out)
(reverse out)
(print out)
~~~

The text helpers operate on byte views. starts_with, ends_with and contains return bool. text_find gives the first byte offset or the input length when absent. An empty needle matches at zero. trim, lower, upper, replace_all, pad_left and hex_u64 append to a separate u8 list. Trimming and case changes are ASCII only. Empty search text in replace_all copies the source unchanged. pad_left measures width in bytes.

Generic swap_at, reverse and fill_all mutate a writable view. first_or and last_or read a view, pop_or removes the last element of a list, and each takes an eagerly evaluated fallback. swap_remove replaces the indexed item with the last one and returns the removed item. Invalid indices trap. Run larp doc with a function name for its arguments.

Use two distinct lists of the same element type for a FIFO queue. Push onto the back list. When the front list is empty, the next dequeue moves the back list into it in reverse order. Each item moves at most once, so insertion and removal take constant amortized time. For bounded lists give the front at least as much capacity as the back. Both operations below evaluate the default even when the queue has items.

~~~larp
(import "std/collections")
(list front i64)(list back i64)
(push back 10)(push back 20)
(print (queue_front front back -1))
(print (dequeue_or front back -1))
(push back 30)
(print (dequeue_or front back -1))
~~~

A trap inside a module names it, as in `R_BOUNDS@std/time:120`. The names of a module join those of the program, so the program cannot define them again. What a module declares with `extern`, and its functions and fields that start with an underscore, are internal. Using them from a program is an error (`E_FN`, `E_FIELD`), so no program can reach the system through a module without the effect `native`.

### Time

```larp
(import "std/time")
(let start (time_ns))
(time_sleep 20)
(print (> (- (time_ns) start) 10000000))
```

- `(time_ms)` is the number of milliseconds since 1970 in UTC, as `i64`.
- `(time_ns)` reads a clock in nanoseconds that never goes back, as `i64`. Only the difference of two readings means something.
- `(time_sleep ms)` waits for at least so many milliseconds, given as `u32`.
- `(time_text ms xs)` appends a moment to a `u8` list, as `2027-01-31T18:05:09.042Z`. `false` outside the years 1 to 9999.
- `(time_read text)` reads such a text as the result `TimeMs`, also only a date, without seconds or with an offset such as `+01:00`.
- `(time_local ms)` is the moment for `time_text` as the clocks on the wall show it. The `Z` at the end means nothing then.

All but `time_text` and `time_read` have the effect `time`.

### Files

```larp
(import "std/file")
(let log (file_open "log.txt" "a"))
(if (== log -1) (exit 1))
(assert (file_write_all log "started\n"))
(assert (file_close log))
(list text u8)
(assert (file_read_all "log.txt" text))
(write text)
```

| Form | Meaning |
| --- | --- |
| `(file_open path mode)` | A handle as `i64`, or -1. The mode `"r"` reads, `"w"` writes an empty or emptied file, `"a"` adds to the end, `"rw"` reads and writes. All but `"r"` create the file |
| `(file_read_into h dst)` | Read the next bytes. Returns how many as `i64`, 0 at the end, -1 on failure |
| `(file_write_all h data)` | Write everything, or return `false` |
| `(file_seek h at)` | Continue at this byte, counted from the start as `i64` |
| `(file_size h)` | The length in bytes as `i64`, or -1 |
| `(file_close h)` | Close the handle. Its number can then stand for another file |
| `(file_read_all path xs)` | Append a whole file to a `u8` list. On failure the list keeps its length |
| `(file_remove path)` | Remove a file |
| `(file_rename from to)` | Rename a file and replace an existing one in one step |
| `(dir_read_all path xs)` | Append the names in a folder to a `u8` list, one per line, those of folders with a `/` at the end |

Without a stated result they return `bool`. All have the effect `fs`. Paths are UTF-8. Linux x64 accepts up to 4095 bytes excluding the terminator. Windows paths have at most 1,024 UTF-16 units, of which Windows accepts 259 by default. Every write is one call of the system, so collect small pieces in a list first. Other programs can read, write, rename and remove an open file. A file that does not fit into the list traps with `R_LIST`.

### Connections

On Linux x64 use a numeric IPv4 address or `::1`. Connect also accepts `localhost` for `127.0.0.1`, and an empty listen address binds all IPv4 interfaces. The DNS example below requires Windows.

```larp
(import "std/net")
(let s (net_connect "example.com" 80 5000))
(assert (!= s -1))
(assert (net_write_all s "GET / HTTP/1.0\r\nHost: example.com\r\n\r\n" 5000))
(buf b u8 4096)
(while true
  (let n (net_read s b 5000))
  (if (<= n 0) (break))
  (write (slice b 0 (u64 n))))
(assert (net_close s))
```

| Form | Meaning |
| --- | --- |
| `(net_connect host port ms)` | A TCP socket as `i64`, or -1. Looks up the name and tries its addresses |
| `(net_listen host port)` | A socket for new connections, or -1. The host is an address such as `"127.0.0.1"` or `"::1"`, or `""` for all. Port 0 takes a free one |
| `(net_port s)` | The port of a socket as `i64` |
| `(net_accept s ms)` | The next connection, or -1 |
| `(net_read s dst ms)` | The number of bytes read as `i64`, 0 at the end, -1 on failure, -2 if nothing came |
| `(net_write_all s data ms)` | Write everything, or return `false` |
| `(net_write s data)` | Write what there is room for. Returns the number of bytes as `i64`, -1 on failure, -2 without room |
| `(net_finish s)` | Tell the other side that nothing more follows. Reading goes on |
| `(net_close s)` | Close the socket. Its number can then stand for another one |
| `(net_wait polls ms)` | Wait until a socket in a buffer of `NetPoll` is ready. Returns how many are as `i64`, or -1 |

Without a stated result they return `bool`. All have the effect `net`. Ports are `u16`. Nothing waits longer than `ms` milliseconds, a `u32`, and 0 does not wait. `net_write_all` counts them anew when something moves. `(new NetPoll s 256 0)` waits for data, a connection or the end, 16 instead of 256 for room to write. The field `ready` then tells what happened, where 1, 2 and 4 are an error, a lost connection and an invalid socket.

### Web servers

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

One thread serves many connections. The program provides the memory: two entries of `web` are for the server and each other one is a connection, and `in` is divided equally among the entries. Here 64 connections have 16 KiB each, which is the limit for a request with its body.

| Form | Meaning |
| --- | --- |
| `(http_listen web host port)` | Start, with host and port as for `net_listen`. `web` has 3 to 32,767 entries |
| `(http_serve web s)` | Start at a socket of `net_listen`, which several threads can share |
| `(http_port web)` | The port as `i64` |
| `(http_next web in)` | Wait for the next whole request. The head is `(slice in start body)` of the result and the body `(slice in body end)`. Both are valid until the next call |
| `(http_reply web status type data)` | Answer the last request, once. The type is that of the data, or `""` |
| `(http_reply_with web status headers data)` | The same with any header lines, each ending with `\r\n` |
| `(http_header head name dst)` | Copy the value of a header. The name is in lower case. Returns the length as `i64`, or -1 if it is missing or too long |
| `(http_field text name dst)` | Copy and decode a field of a form, or of the part of a target after `?`. Returns the length as `i64`, or -1 if it is missing, invalid or too long |

Connections stay open for further requests. Both replies return `false` if the client does not take the answer or there is nothing to answer, which a server can ignore. A request without an answer closes its connection. The module refuses invalid requests itself with 400, 411 for a chunked body, 413 and 431 for too many bytes, and 505. A request has 60 seconds to arrive. When every entry is in use, connections that have waited for more than two seconds make room for new ones. Data from a client never belongs into a type or a header line, because it could contain line breaks. There is no TLS, so put a proxy in front of a public server.

To use several cores, give each part of a `parallel` its own entries and bytes:

```larp
(import "std/http")
(import "std/net")
(fn serve ((web (rw Http)) (door i64) (at u64)) void
  (buf in u8 1081344)
  (assert (http_serve web door))
  (while true
    (let r (http_next web in))
    (let _ (http_reply web 200 "text/plain" (word (slice in (field r start) (field r body)) 1)))))
(buf web Http 396)
(parallel 6 serve web (net_listen "127.0.0.1" 8080))
```

`(http_fetch method url headers data ms xs)` is the other side. It sends a request to an `http` or `https` address, appends the body of the answer to a `u8` list and returns the status as `i64`, or -1 without a valid answer.

```larp
(import "std/http")
(list page u8)
(print (http_fetch "GET" "https://example.com/" "" "" 10000 page))
(write page)
```

The headers are lines as above. Windows checks the certificate and unpacks compressed answers. It follows redirects only for a request without headers and data, which could hold secrets, and never sends cookies or logs on by itself. `ms` limits each step, but Windows looks at it only every four seconds. An answer of more than about 1 GiB fails.

### Databases

```larp
(import "std/sql")
(let db (sql_open "shop.db"))
(assert (sql_run db "create table if not exists item (name text, price real)"))
(let add (sql_query db "insert into item values (?, ?)"))
(assert (and (sql_put_text add 1 "tea") (sql_put_f64 add 2 2.5) (== (sql_next add) 0)))
(let all (sql_query db "select name, price from item"))
(list name u8)
(while (== (sql_next all) 1)
  (clear name)
  (sql_get_text all 0 name)
  (print name " " (sql_get_f64 all 1)))
(assert (sql_close db))
```

| Form | Meaning |
| --- | --- |
| `(sql_open path)` | Open or create a SQLite file as an `Sql`. `":memory:"` needs no file |
| `(sql_is_open db)` | Whether that worked and the database is still open |
| `(sql_run db text)` | Run statements without values and rows |
| `(sql_query db text)` | Prepare one statement as an `SqlQuery` |
| `(sql_put_i64 q i v)`, `_f64`, `_text`, `_blob` | Set the value of the `i`-th `?`, counted from 1 |
| `(sql_next q)` | 1 for the next row, 0 at the end, -1 on failure, as `i64`. Runs statements without rows too |
| `(sql_get_i64 q i)`, `(sql_get_f64 q i)` | A column of the row, counted from 0. 0 if it is missing |
| `(sql_get_text q i xs)` | Append a text or blob to a `u8` list |
| `(sql_null q i)` | Whether a column has no value |
| `(sql_again q)` | Start again, with the same values until others replace them |
| `(sql_end q)` | Free the statement |
| `(sql_changes db)`, `(sql_last_row db)` | Rows changed by the last statement, and the number of the last new row, as `i64` |
| `(sql_error db xs)` | Append what went wrong last to a `u8` list |
| `(sql_close db)` | Close the database and end its queries |

Without a stated result they return `bool` or nothing. All have the effect `fs`. Put text from outside into a `?`, never into the statement. A closed database and an ended query stay safe to use: calls fail. A database waits up to five seconds for another program that is writing. Many statements are much faster between `(sql_run db "begin")` and `(sql_run db "commit")`.

### JSON

```larp
(import "std/json")
(let text "{\"name\": \"Ada\", \"years\": [1815, 1852]}")
(list ns Json)
(assert (json_parse text ns))
(list name u8)
(assert (json_text text ns (json_find text ns 0 "name") name))
(let years (json_find text ns 0 "years"))
(print name " " (unwrap (json_i64 text ns (json_item ns years 1))))
```

`json_parse` turns a text into a flat list of `Json` nodes, and node 0 is the whole value. The `kind` of a node is the first byte of its text, `'{' '[' '"' 't' 'f' 'n'`, or `'0'` for every number. The fields `start` and `end` are its place in the text. The content follows its node, in an object each name before its value, and `next` is the first node after all of it.

| Form | Meaning |
| --- | --- |
| `(json_parse text nodes)` | Fill the list. `false` if the text is not valid JSON in UTF-8 |
| `(json_find text nodes i name)` | The node of a value in object `i`, or `(len nodes)`. The last one counts if a name occurs twice |
| `(json_item nodes i k)` | The node of value `k` in array `i`, or `(len nodes)` |
| `(json_count nodes i)` | The number of values in an object or array |
| `(json_i64 text nodes i)`, `(json_f64 text nodes i)` | A number, as the results `JsonI64` and `JsonF64`. An error if it does not fit or the node is none |
| `(json_text text nodes i xs)` | Append a decoded text to a `u8` list. `false` if the node is none |
| `(json_append xs text)` | Append a text in quotes as JSON. Everything else in an answer is ordinary `append` |

Every function accepts `(len nodes)` as a node that does not exist, so calls can be nested and checked once. This module has no effects and works on every target.

### Functions of the system

`extern` declares functions of a library that the system loads with the program. Each declaration has the shape of `fn` without a body. This works on Windows only so far.

```larp
(extern "kernel32.dll"
  (GetTickCount64 () u64)
  (beep "MessageBeep" ((kind u32)) bool))
(extern "winsqlite3.dll"
  (sqlite3_open ((path (text u8)) (db (rw i64))) i32)
  (sqlite3_prepare_v2
    ((db i64) (sql (ro u8)) (n (len sql)) (query (rw i64)) (rest (rw i64))) i32))
(buf db i64 1)
(buf query i64 1)
(assert (== (sqlite3_open ":memory:" db) 0))
(assert (== (sqlite3_prepare_v2 (get db 0) "select 1" query null) 0))
```

A text after the name is the name in the library, if it differs. The name of a library is a plain file name.

| Parameter | What the library gets |
| --- | --- |
| a number or `bool` | the value, in the registers and stack slots of the Windows x64 convention |
| `(ro T)`, `(rw T)` | the address of the first element, for a buffer, list, slice, or text as `(ro u8)` |
| `(text u8)`, `(text u16)` | the address of a text that ends with a zero |
| `(len PARAM)` | the number of elements of another parameter. The caller does not write it, so it is always right |

A literal for `(text u16)` becomes UTF-16, and the compiler adds the zero to every literal for `(text T)`. A buffer must have a zero as its last element, or the call traps with `R_BOUNDS`. `null` stands for no buffer and has the length 0. Handles and addresses from a library are `i64`. Structs have the layout of C, so `(rw T)` accepts a declared struct of numbers. A library cannot write to `bool` and enum values, because it could store something that they do not have.

The result is a number, `bool` or `void`. `bool` means the 32-bit `BOOL` of Windows, any value but zero is true. Declare `u8` for a function that returns a single byte. Declare `void` to ignore a result.

**A wrong declaration breaks the safety of the program.** The compiler cannot see what a library does with an address. Check the number, the order and the width of the parameters against its documentation. A library must not keep an address after the call unless the buffer stays in use later in the source, since buffers share storage. Functions with a variable number of arguments only work with integers and addresses. Callbacks are not possible.

Every call has the effect `native`, so a function with `(! in out)` cannot reach one. A program without `native` in its report uses only checked code and the modules of the compiler. `check --json` lists each reachable library with its functions under `libraries`.

`check`, `build` and `run` report `E_LIBRARY` if a library of the system lacks a declared function. `run` also looks beside the source file for a library and fails before the program starts if there is none. The file from `build` uses the search order of Windows, which starts beside the program. The evaluator, `larp eval` and `serve` stop at the first call and name the function.

## Streams and diagnostics

`(read b)` reads up to the length of a writable byte buffer from standard input. It returns a `u64` byte count, with zero at EOF. Use a nonempty buffer for reading. A successful read may fill only a prefix. `(write b n)` writes exactly the first n bytes to standard output. `(write b)` writes the entire buffer or slice. `(print a b ...)` evaluates all items, then writes them without separators and ends the line with LF. An item is a scalar, a text, a `u8` view or `(fixed x digits)`. `eprint` writes to standard error. Text is UTF-8, including embedded NUL.

`(ints)` and `(chunks)` are stream sources for `for`, `count` and `sum`. Each reserves one private buffer and consumes stdin until EOF or a loop exit. The optional positive literal sets the byte capacity, 65536 by default. A small one saves memory and costs more system calls. Each chunk exposes only the nonempty prefix actually read. It can be sliced or passed as `ro`. The loop cannot perform another input operation, even through a function call. `break` discards unread buffered input. The number syntax and traps are the same as for `for_u64`.

```larp
(for b (chunks 16384) (write b))
```

With a type, as in `(ints i64)`, each value must fit it, or the program traps with `R_DECIMAL`. Signed types accept a leading minus. Without a type, values wrap modulo 2⁶⁴.

`(lines)` yields each line without its LF or CRLF, `(words)` each run of bytes between spaces, tabs, CRs and LFs. The view is valid until the next iteration. The optional literal is the longest item allowed, 1048576 bytes by default. A longer one traps with `R_LINE` or `R_WORD`. The limit also sets the size of the private buffer, which has at least 8192 bytes. Only the parts in use become resident.

The explicit equivalent of `(print (sum (ints)))` lets a program provide its own scratch.

```larp
(fn main () i32 (! in out)
  (buf input u8 8192)
  (var sum 0)
  (for_u64 x input (set sum (+ sum x)))
  (print sum)
  0)
```

`for_u64` reads ASCII decimal tokens separated by one or more spaces, tabs, CRs or LFs. Leading and trailing whitespace is allowed. Each immutable loop binding holds one `u64`. Values wrap modulo 2⁶⁴, even across reads. The last number can end at EOF. An invalid byte, including a sign, triggers `R_DECIMAL`. An empty scratch slice triggers `R_BOUNDS`. After the loop the scratch holds what the reads stored in it, like a buffer given to `read`. The end of input stores nothing.

The loop requires the `in` effect and a writable `u8` buffer or slice. Its body cannot access the borrowed buffer or perform other input, even through function calls. `continue` skips to the next token. `break` discards the unread portion of the current chunk, so use `read` directly if later input must resume at an exact byte. `--opt size` favors a simpler scanner. On AVX2 hosts, `--native` speed builds can locate separators in 64-byte blocks and convert up to 16 digits in parallel. Invalid characters are reported only when consumed.

`check` reports up to ten errors, at most one per function, each with a stable code and half-open byte offsets in the original UTF-8 file. An error in an imported file names that file. `usage` shows the form that was expected, `similar` a likely name and `fix` a replacement that the compiler has checked. Lines and byte columns start at one. File, CLI and project-wide errors may have the zero-length span `[0,0)`. Status is 0 for successful compiler commands, 1 for compilation or test failure and 2 for invalid command syntax. `run` forwards the child status.

Runtime checks write a code and, for source operations, `@` followed by the byte position to stderr. Exit 101 denotes a trap such as `R_ASSERT`, `R_BOUNDS`, `R_ZERO`, `R_OVERFLOW`, `R_DIV_OVERFLOW`, `R_SHIFT`, `R_CAST`, `R_STACK`, `R_LIST`, `R_READ` or `R_FORMAT`. Exit 102 denotes a failed write.

The [JSON contract](spec.json) documents the line protocol. `serve` accepts one request per line up to 26 MiB, replies in order and recovers after invalid input. `open` and `apply` edit one document, `run` evaluates a program, `validate` gives a pass/fail response, `check` adds resource and function reports and `compact` canonical source. See [Editing with an agent](guide.md#editing-with-an-agent). The server starts no processes, opens no files and runs programs only in its evaluator, with limits on steps, output and storage.
