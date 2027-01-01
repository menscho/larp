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

Functions with defaults and named arguments, nested functions, recursion, `global` and `nonlocal`, all loops and comprehensions, `try` with own exception classes, f-strings and `%` formats, slices, unpacking, `bool int float str bytes list tuple dict set`, `deque`, `defaultdict`, `Counter`, `lru_cache`, and the usual functions of `sys`, `math`, `collections`, `heapq`, `functools`, `bisect` and `string`.

## Types

Every variable, and the elements of every container, have one type. `None` may join any of them. An int and a float together become a float. A variable can take another type when it is assigned again. `E_TYPE` reports a mix, such as a list of numbers and strings.

## Differences from Python

- An int has 64 bits and never wraps. It stops the program with `R_OVERFLOW` instead. A program that compares with a limit of 64 bits, such as `x < 2**63`, gets ints of 128 bits. `u64(text)` reads unsigned numbers.
- A `str` holds UTF-8 bytes. Its length and indices count bytes.
- An int in a variable or container that also holds floats prints as a float.
- Sets keep the order of insertion. CPython has another one.
- Memory errors, `R_OVERFLOW` and endless recursion stop the program, and no handler sees them. An uncaught exception prints `CODE@BYTE` and exits with status 101, in CPython with 1.
- `zip`, `map`, `enumerate` and generator expressions are lists when they are kept in a variable. The texts of built-in exceptions differ.
- There are no classes except exceptions, no generator functions, functions as values, `match`, `with`, `*args` in a definition, `re` and `itertools`. Leaving a `try` with `finally` by `return` is not supported. All of this is reported before the program starts.
- `serve`, `diff`, `test`, `compact`, `emit`, the C backend and the interface services need the prefix form.

`tools/plain.py` compares random programs with CPython.
