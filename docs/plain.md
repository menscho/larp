# The plain form

A source that does not start with `(` or `;` is in the plain form: Python 3 syntax, compiled to native code with inferred types. `larp check`, `eval`, `run` and `build` accept it. The [card](card.md) is all that a model needs. Programs in the prefix form stay valid, see [its page](prefix.md).

```python
import sys

counts = {}
for word in sys.stdin.read().split():
    counts[word] = counts.get(word, 0) + 1
for word, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
    print(word, n)
```

## What works

Functions with defaults and named arguments, nested functions, recursion, `global` and `nonlocal`, all loops and comprehensions, `try` with own exception classes, f-strings and `%` formats, slices, unpacking, `bool int float str bytes bytearray list tuple dict set`, `deque`, `defaultdict`, `Counter`, `lru_cache`, and the usual functions of `sys`, `math`, `collections`, `heapq`, `functools`, `bisect`, `itertools`, `operator` and `string`. `re` has `match`, `search`, `fullmatch`, `findall`, `finditer`, `split`, `sub` and `compile`, `zlib` has `crc32` and `adler32`.

## Types

Every variable, and the elements of every container, have one type, found before the program starts. `None` may join any of them. `bool`, `int`, `float`, `str` and `bytes` may also mix, as in `[1, "a", 0.5]`, `x if ok else "none"` or a total that starts as `0` and grows by floats. Each value then carries its kind, so it prints, compares and hashes like in Python, and a wrong use raises `TypeError`. That costs time only where a mix exists. A variable can take another type when it is assigned again. `E_TYPE` reports what never fits, such as `"a" + 1`.

A list literal of values that never mix, such as `["name", [1, 2], {}]`, keeps the type of each place. Its indices must be constants, and it cannot grow.

## Differences from Python

- An int has 64 bits and never wraps. It stops the program with `R_OVERFLOW` instead. A program that compares with a limit of 64 bits, such as `x < 2**63`, gets ints of 128 bits. `u64(text)` reads unsigned numbers.
- A `str` holds UTF-8 bytes. Its length and indices count bytes.
- The functions of `math` round correctly and give the same digits on every machine. The C library below CPython can differ in the last digit.
- An int to a negative power is a float only if the exponent is a constant, as in `10 ** -9`.
- A pattern of `re` is a constant, compiled before the start. `E_PATTERN` reports what is missing: lookbehind, groups inside a lookahead, possessive repeats, characters above ASCII inside `[...]` or with `IGNORECASE`. Positions count bytes, and `\d` and `\s` know ASCII only.
- Sets keep the order of insertion. CPython has another one.
- Memory errors, `R_OVERFLOW` and endless recursion stop the program, and no handler sees them. An uncaught exception prints `CODE@BYTE` and exits with status 101, in CPython with 1.
- `zip`, `map`, `enumerate`, generator expressions and the iterators of `itertools` are lists when they are kept in a variable. The texts of built-in exceptions differ.
- There are no classes except exceptions, no generator functions, functions as values, `match`, `with` and `*args` in a definition. Leaving a `try` with `finally` by `return` is not supported. All of this is reported before the program starts.
- `serve`, `diff`, `test`, `compact`, `emit`, the C backend and the interface services need the prefix form.

`tools/plain.py` compares random programs with CPython.
