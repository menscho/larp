"""An independent model of Larp in Python, written from docs/language.md.

It shares no code with the compiler, so it can catch mistakes that every Larp
backend has in common. It covers scalars, buffers, records, loops and the `in`
and `out` effects. Any other form raises Unsupported instead of guessing.

    from reference import run
    status, stdout, stderr = run(source, stdin)
"""
from fractions import Fraction
import json
import math
import re
import struct
import sys

sys.setrecursionlimit(5_000_000)
MAX = 2**64 - 1
NEST = 100_000


class Unsupported(Exception):
    pass


class Trap(Exception):
    def __init__(self, code, at=None):
        self.text = code if at is None else f"{code}@{at}"


class Exit(Exception):
    def __init__(self, status):
        self.status = status


class Break(Exception):
    pass


class Continue(Exception):
    pass


class Return(Exception):
    def __init__(self, value):
        self.value = value


# --- source -----------------------------------------------------------------
class Node:
    """kind is atom, text or list. Positions are UTF-8 byte offsets."""
    __slots__ = ("kind", "value", "start")

    def __init__(self, kind, value, start):
        self.kind, self.value, self.start = kind, value, start

    def is_(self, s):
        return self.kind == "atom" and self.value == s

    @property
    def head(self):
        return self.value[0].value if self.kind == "list" and self.value and self.value[0].kind == "atom" else None

    @property
    def args(self):
        return self.value[1:]


def bound(n, binds):
    """A copy of a generic form with types in place of the letters."""
    if n.kind == "atom":
        return Node("atom", binds.get(n.value, n.value), n.start)
    return Node("list", [bound(x, binds) for x in n.value], n.start) if n.kind == "list" else n


def written(n):
    """(get b i f) is a field of an element, and (put b i f v) changes it."""
    if not (n.head == "get" and len(n.value) > 3 or n.head == "put" and len(n.value) > 4):
        return n
    def form(head, *parts):
        return Node("list", [Node("atom", head, n.start), *parts], n.start)
    path = n.args if n.head == "get" else n.args[:-1]
    place = form("get", *path[:2])
    for key in path[2:]:
        place = form("field", place, key)
    return place if n.head == "get" else form("set", place, n.args[-1])


def parse(source):
    raw = source.encode("utf-8")
    pos = 3 if raw.startswith(b"\xef\xbb\xbf") else 0
    stack, out = [], []
    while pos < len(raw):
        c = raw[pos:pos + 1]
        if c.isspace():
            pos += 1
        elif c == b";":
            while pos < len(raw) and raw[pos] != 10:
                pos += 1
        elif c == b"(":
            stack.append((out, pos))
            out = []
            pos += 1
        elif c == b")":
            items, (out, start) = out, stack.pop()
            out.append(written(Node("list", items, start)))
            pos += 1
        elif c == b'"':
            end = pos + 1
            while raw[end] != 34:
                end += 2 if raw[end] == 92 else 1
            out.append(Node("text", json.loads(raw[pos:end + 1]), pos))
            pos = end + 1
        elif c == b"'":
            end = pos + (4 if raw[pos + 1:pos + 2] == b"\\" else 3)
            out.append(Node("atom", raw[pos:end].decode(), pos))
            pos = end
        else:
            end = pos
            while end < len(raw) and raw[end:end + 1] not in (b"(", b")", b";", b'"') and not raw[end:end + 1].isspace():
                end += 1
            out.append(Node("atom", raw[pos:end].decode(), pos))
            pos = end
    assert not stack, "unbalanced"
    return out


# --- numbers ----------------------------------------------------------------
INTS = {f"{s}{b}": (s == "i", b) for s in "ui" for b in (8, 16, 32, 64)}
FLOATS = ("f32", "f64")


def limits(t):
    signed, bits = INTS[t]
    return (-(1 << bits - 1), (1 << bits - 1) - 1) if signed else (0, (1 << bits) - 1)


def wrap(v, t):
    signed, bits = INTS[t]
    v &= (1 << bits) - 1
    return v - (1 << bits) if signed and v >> (bits - 1) else v


def nearest(x, digits, low, high):
    """Round an exact rational to a binary float once, ties to even."""
    if x == 0:
        return 0.0
    sign, x = (-1, -x) if x < 0 else (1, x)
    e = x.numerator.bit_length() - x.denominator.bit_length()
    if x < Fraction(2) ** e:
        e -= 1
    unit = Fraction(2) ** max(e - digits + 1, low)
    n, rest = divmod(x, unit)
    if rest * 2 > unit or rest * 2 == unit and n & 1:
        n += 1
    v = n * unit
    return sign * (math.inf if v >= Fraction(2) ** high else float(v))


def single(x):
    if isinstance(x, float) and not math.isfinite(x):
        return x
    if isinstance(x, float) and x == 0:
        return x
    return nearest(Fraction(x), 24, -149, 128)


def double(x):
    return nearest(Fraction(x), 53, -1074, 1024)


def narrow(v, t):
    return single(v) if t == "f32" else v


def divide(a, b):
    if b:
        try:
            return a / b
        except OverflowError:
            return math.copysign(math.inf, a) * math.copysign(1, b)
    if a == 0 or math.isnan(a):
        return math.nan
    return math.copysign(math.inf, a) * math.copysign(1, b)


def number(raw):
    if raw[0] == "'":
        return ord({"n": "\n", "r": "\r", "t": "\t", "0": "\0"}.get(raw[2], raw[2]) if raw[1] == "\\" else raw[1])
    try:
        if raw.startswith("0x"):
            return int(raw[2:], 16) if raw[2:].isalnum() else None
        return int(raw) if raw.lstrip("-").isdigit() and raw.count("-") <= 1 else None
    except ValueError:
        return None


def digits_of(v, t):
    """The shortest significant digits that read back as v, and their exponent."""
    if t == "f64":
        text = f"{v!r}"
        if "e" not in text:
            whole, _, part = text.partition(".")
            digits = (whole + part).lstrip("0")
            return digits.rstrip("0"), (len(whole) if whole != "0" else len(digits) - len(part)) - 1
    else:
        for n in range(9):
            # The nearest decimal of a length can miss just below a power of two.
            unit = Fraction(10) ** (math.floor(math.log10(v)) - n)
            near = [k for k in (int(v / unit), int(v / unit) + 1) if single(k * unit) == v]
            if near:
                k = min(near, key=lambda k: (abs(k * unit - Fraction(v)), k & 1))
                digits = str(k)
                return digits.rstrip("0"), math.floor(math.log10(v)) - n + len(digits) - 1
    mantissa, _, exp = text.partition("e")
    return mantissa.replace(".", "").rstrip("0"), int(exp)


def show(v, t):
    if t == "bool":
        return "true" if v else "false"
    if t not in FLOATS:
        return str(v)
    if math.isnan(v):
        return "nan"
    sign = "-" if math.copysign(1, v) < 0 else ""
    if math.isinf(v) or v == 0:
        return sign + ("inf" if v else "0")
    digits, top = digits_of(abs(v), t)
    if not -4 <= top < 17:
        return f"{sign}{digits[0]}{'.' * (len(digits) > 1)}{digits[1:]}e{'-' if top < 0 else '+'}{abs(top):02}"
    if top < 0:
        return f"{sign}0.{'0' * (-top - 1)}{digits}"
    digits = digits.ljust(top + 1, "0")
    return sign + digits[:top + 1] + ("." + digits[top + 1:] if len(digits) > top + 1 else "")


def parse_text(text, t):
    """(0, value), (1, 0) for malformed text or (2, 0) outside the type."""
    body = text[1:] if text[:1] == b"-" and (t in FLOATS or INTS[t][0]) else text
    minus = body is not text
    digits = b"0123456789"
    def run(s):
        n = 0
        while n < len(s) and s[n] in digits:
            n += 1
        return n
    if t in INTS:
        if not body or run(body) != len(body):
            return 1, 0
        v = -int(body) if minus else int(body)
        return (0, v) if limits(t)[0] <= v <= limits(t)[1] else (2, 0)
    n = run(body)
    whole, rest, part, exp = body[:n], body[n:], b"", 0
    if not whole:
        return 1, 0
    if rest[:1] == b".":
        n = run(rest[1:])
        part, rest = rest[1:n + 1], rest[n + 1:]
        if not part:
            return 1, 0
    if rest[:1] in (b"e", b"E"):
        signed = rest[1:2] in (b"+", b"-")
        n = run(rest[1 + signed:])
        if not n or len(rest) != 1 + signed + n:
            return 1, 0
        exp, rest = int(rest[1:]), b""
    if rest:
        return 1, 0
    m = int(whole + part)
    if not m:
        v = 0.0
    elif abs(exp) > 5000 + len(body):
        v = math.inf if exp > 0 else 0.0
    else:
        v = (single if t == "f32" else double)(Fraction(m) * Fraction(10) ** (exp - len(part)))
    return (2, 0) if math.isinf(v) else (0, -v if minus else v)


# --- buffers ----------------------------------------------------------------
class View:
    __slots__ = ("data", "at", "len", "type")

    def __init__(self, data, at, n, t):
        self.data, self.at, self.len, self.type = data, at, n, t

    def bytes(self):
        return bytes(self.data[self.at:self.at + self.len])

    def items(self):
        for i in range(self.len):
            yield self.data[self.at + i]


class Dict:
    """Distinct keys in the order of their first use."""
    def __init__(self, cap, room):
        self.cap, self.room, self.at, self.keys = cap, room, {}, []
        self.values = {}

    def slot(self, key, at):
        if key not in self.at:
            if len(self.keys) == self.cap or len(key) > self.room:
                raise Trap("R_DICT", at)
            self.room -= len(key)
            self.at[key] = len(self.keys)
            self.keys.append(key)
        return self.at[key]


class List:
    """Elements stay in `data` after they are removed, so views remain valid."""
    def __init__(self, cap, t):
        self.data, self.len, self.cap, self.type = [], 0, cap, t

    def view(self):
        return View(self.data, 0, self.len, self.type)

    def extend(self, items, at):
        items = list(items)
        if self.len + len(items) > self.cap:
            raise Trap("R_LIST", at)
        self.data[self.len:self.len + len(items)] = items
        self.len += len(items)


class Input:
    def __init__(self, data):
        self.data, self.at = data, 0

    def read(self, n):
        part = self.data[self.at:self.at + n]
        self.at += len(part)
        return part


SPACE = (b" ", b"\t", b"\r", b"\n")
UPDATES = {f"{op}=": op for op in ("+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>")}
OPS = {"+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", "==", "!=", "<", "<=", ">", ">=", "min", "max",
       "+!", "-!", "*!"}
COMPARE = {"==", "!=", "<", "<=", ">", ">="}


STREAMS = {"ints", "chunks", "lines", "words"}


class Object:
    """Names share a mutable cell, while its struct remains a value tuple."""
    def __init__(self, value):
        self.value = value


def signature(n):
    return (n.head, n.args[0].value) if n.head in ("box", "shared") else n.value


class Machine:
    """Compile each function to closures over a list-of-dicts environment."""

    def __init__(self, source, stdin=b"", args=(), fuel=2_000_000):
        self.out, self.err = bytearray(), bytearray()
        self.stdin, self.fuel, self.argv = Input(stdin), fuel, args
        self.types, self.fns, self.tests, script = {}, {}, [], []
        for n in parse(source):
            h = n.head
            if h in ("struct", "enum", "result"):
                name = n.args[0].value
                if h == "struct":
                    self.types[name] = ("struct", [(f.value[0].value, signature(f.value[1])) for f in n.args[1:]])
                elif h == "enum":
                    self.types[name] = ("enum", [f.value for f in n.args[1:]])
                else:
                    self.types[name] = ("result", n.args[1].value)
            elif h == "fn":
                body = n.args[3:]
                if body[0].head == "!":
                    body = body[1:]
                params = []
                for p in n.args[1].value:
                    t = p.value[1]
                    params.append((p.value[0].value, "", "dict") if t.is_("dict") else
                                  (p.value[0].value, signature(t), "") if t.kind == "atom" or t.head in ("box", "shared") else
                                  (p.value[0].value, signature(t.args[0].args[0]), "items") if t.head == "ro" and t.args[0].head == "list" else
                                  (p.value[0].value, signature(t.args[0]), "look") if t.head == "ro" and t.args[0].head else
                                  (p.value[0].value, signature(t.value[1]), t.value[0].value))
                self.fns[n.args[0].value] = [params, signature(n.args[2]), body, None]
            elif h == "test":
                name = n.args[0].value
                self.tests.append(name)
                self.fns["test " + name] = [[], "bool", n.args[1:], None]
            else:
                script.append(n)
        if script:
            self.fns["main"] = [[], "void", script, None]
        self.streams = STREAMS - self.fns.keys()
        self.active, self.current, self.calls, self.group = {}, None, {}, {}

    def letter(self, t):
        return len(t) == 1 and t.isupper() and t not in self.types

    def ready(self, name):
        """Compile a function and all that it can call."""
        todo = [name]
        while todo:
            name = todo.pop()
            if name in self.calls:
                continue
            f, calls = self.fns[name], set()
            self.calls[name] = calls
            kinds = {"": "let", "look": "let", "ro": "buf", "rw": "buf", "list": "list", "items": "list", "dict": "dict"}
            scope = {p[0]: (kinds[p[2]], p[1]) for p in f[0]}
            self.ret, self.current = f[1], name
            f[3] = self.body(f[2], f[1], [scope])[1]
            todo += calls
        # Functions that can call each other count their active calls together.
        calls, reach = self.calls, {}
        for name in calls:
            seen, todo = set(), list(calls[name])
            while todo:
                callee = todo.pop()
                if callee not in seen:
                    seen.add(callee)
                    todo += calls[callee]
            reach[name] = seen
        self.group = {a: min(b for b in reach if b in reach[a] and a in reach[b])
                      for a in reach if a in reach[a]}

    def zero(self, t):
        kind, parts = self.types.get(t, ("", t))
        if kind == "struct":
            return tuple(self.zero(f[1]) for f in parts)
        if kind == "result":
            return False, 0
        return False if t == "bool" else 0.0 if t in FLOATS else 0

    def layout(self, t):
        """Size and alignment of a stored value."""
        if isinstance(t, tuple):
            return 8, 8
        if t not in self.types:
            n = INTS[t][1] // 8 if t in INTS else int(t[1:]) // 8 if t in FLOATS else 1
            return n, n
        kind, parts = self.types[t]
        if kind == "enum":
            return 1, 1
        end, wide = 0, 1
        for f in [f[1] for f in parts] if kind == "struct" else ["bool", parts, "u64"]:
            n, align = self.layout(f)
            end, wide = -(-end // align) * align + n, max(wide, align)
        return -(-end // wide) * wide, wide

    def spend(self):
        self.fuel -= 1
        if self.fuel < 0:
            raise Unsupported("out of fuel")

    def call(self, name, args):
        f = self.fns[name]
        if f[3] is None:
            self.ready(name)
        self.spend()
        group = self.group.get(name)
        self.active[group] = self.active.get(group, 0) + 1
        try:
            return f[3]([dict(zip((p[0] for p in f[0]), args))])
        except Return as r:
            return r.value
        finally:
            self.active[group] -= 1

    def leaves(self, n):
        """Whether control never comes back from a form."""
        op, a = n.head, n.args if n.head else []
        if op in self.fns:
            return False
        if op in ("return", "exit", "break", "continue"):
            return True
        if op == "assert":
            return a[0].is_("false")
        if op == "do":
            return bool(a) and self.leaves(a[-1])
        if op == "if":
            return len(a) == 3 and self.leaves(a[1]) and self.leaves(a[2])
        if op == "match":
            return all(self.leaves(c.value[-1]) for c in a[1:])
        if op == "cond":
            return a[-1].value[0].is_("else") and all(self.leaves(c.value[-1]) for c in a)
        if op == "while":
            return a[0].is_("true") and "break" not in str([self.heads(x) for x in a[1:]])
        return False

    def heads(self, n):
        return [n.head, *map(self.heads, n.value)] if n.kind == "list" else []

    def idle(self, n):
        return n.kind == "atom" and (self.is_number(n.value) or n.value in ("true", "false"))

    # The static scopes in `s` mirror the runtime scopes in `e`.
    def body(self, nodes, want, s):
        s.append({})
        steps, t, last = [], "void", len(nodes) - 1
        for i, n in enumerate(nodes):
            if n.head in ("let", "var", "buf") or n.head in ("dict", "list") and n.head not in self.fns:
                steps.append(self.declare(n, s))
                t = "void"
            else:
                quiet = "void" if n.head in ("copy", "slot", "push", "pop", "if", "do", "cond", "match") else None
                t, f = self.expr(n, want if i == last else quiet, s)
                steps.append(f)
        s.pop()

        def go(e):
            e.append({})
            try:
                v = None
                for f in steps:
                    v = f(e)
                return v
            finally:
                e.pop()
        return t, go

    def declare(self, n, s):
        name = n.args[0].value
        if name == "_":
            name = None  # Discarded bindings cannot shadow a parameter.
        if n.head == "list":
            t, owner = signature(n.args[1]), self.current
            cap = number(n.args[2].value) if len(n.args) > 2 else 0
            s[-1][name] = ("list", t)
            def go(e):
                most = (32 << 20 if owner in self.group else 1 << 30) // self.layout(t)[0]
                e[-1][name] = List(cap or most, t)
            return go
        if n.head == "dict":
            sizes = n.args[1:]
            ty = sizes[0].value if sizes and not self.is_number(sizes[0].value) else ""
            if ty:
                sizes = sizes[1:]
            cap = number(sizes[0].value) if sizes else 1 << 26
            room = number(sizes[1].value) if len(sizes) > 1 else 16 * cap
            s[-1][name] = ("dict", ty)
            def go(e):
                e[-1][name] = Dict(cap, room)
            return go
        if n.head == "buf":
            t, count = n.args[1].value, number(n.args[2].value)
            zero = self.zero(t)
            s[-1][name] = ("buf", t)
            def go(e):
                e[-1][name] = View([zero] * count, 0, count, t)
            return go
        if n.head == "let" and n.args[1].kind == "text":
            data = n.args[1].value.encode()
            s[-1][name] = ("buf", "u8")
            def go(e):
                e[-1][name] = View(data, 0, len(data), "u8")
            return go
        if n.head == "let" and n.args[1].kind == "list" and self.is_view(n.args[1], s):
            t, f = self.buffer(n.args[1], s)
            s[-1][name] = ("buf", t)
        else:
            t, f = self.expr(n.args[1], None, s)
            s[-1][name] = (n.head, t)
        def go(e):
            v = f(e)
            e[-1][name] = v
        return go

    @staticmethod
    def find(s, name):
        for scope in reversed(s):
            if name in scope:
                return scope[name]
        raise Unsupported(f"unknown {name}")

    @staticmethod
    def load(name):
        def go(e):
            for scope in reversed(e):
                if name in scope:
                    return scope[name]
            raise AssertionError(name)
        return go

    def buffer(self, n, s):
        if n.kind == "text":
            data = n.value.encode()
            return "u8", lambda e: View(data, 0, len(data), "u8")
        if n.kind == "atom":
            kind, t = self.find(s, n.value)
            if kind == "list":
                get = self.load(n.value)
                return t, lambda e: get(e).view()
            assert kind == "buf", n.value
            return t, self.load(n.value)
        if n.head == "arg":
            i = self.typed(n.args[0], "u64", s)
            def pick(e):
                k = i(e)
                if k >= len(self.argv):
                    raise Trap("R_BOUNDS", n.args[0].start)
                data = self.argv[k].encode()
                return View(data, 0, len(data), "u8")
            return "u8", pick
        if n.head in ("word", "part") and n.head not in self.fns:
            t, text = self.buffer(n.args[0], s)
            assert t == "u8"
            mark = self.typed(n.args[1], "u8", s) if n.head == "part" else lambda e: None
            i = self.typed(n.args[-1], "u64", s)
            def piece(e):
                b, c, k = text(e), mark(e), i(e)
                data = b.bytes()
                if c is None:
                    for j, m in enumerate(re.finditer(rb"[^ \t\r\n]+", data)):
                        if j == k:
                            return View(b.data, b.at + m.start(), m.end() - m.start(), "u8")
                else:
                    at = 0
                    for j, part in enumerate(data.split(bytes([c]))):
                        if j == k:
                            return View(b.data, b.at + at, len(part), "u8")
                        at += len(part) + 1
                return View(b.data, b.at + b.len, 0, "u8")
            return "u8", piece
        if n.head == "key":
            d, i = self.table(n.args[0], s), self.typed(n.args[1], "u64", s)
            def pick(e):
                keys, k = d(e).keys, i(e)
                if k >= len(keys):
                    raise Trap("R_BOUNDS", n.args[1].start)
                return View(keys[k], 0, len(keys[k]), "u8")
            return "u8", pick
        if n.head != "slice":
            return self.chosen(n, s)
        t, source = self.buffer(n.args[0], s)
        lo, hi = self.typed(n.args[1], "u64", s), self.typed(n.args[2], "u64", s)
        def go(e):
            b = source(e)
            a, z = lo(e), hi(e)
            if not a <= z <= b.len:
                raise Trap("R_BOUNDS", n.start)
            return View(b.data, b.at + a, z - a, t)
        return t, go

    def is_view(self, n, s):
        if n.kind == "atom":
            return any(scope[n.value][0] in ("buf", "list") for scope in s if n.value in scope)
        if n.head in ("if", "cond", "match"):
            return any(self.is_view(x, s) for x in self.choices(n))
        return n.kind == "text" or n.head == "slice" or n.head in ("arg", "key", "word", "part") and n.head not in self.fns

    @staticmethod
    def choices(n):
        """The forms that a condition selects from, if each is a single one."""
        if n.head == "if":
            return n.args[1:] if len(n.args) == 3 else []
        clauses = n.args[n.head == "match":]
        return [c.value[1] for c in clauses] if all(len(c.value) == 2 for c in clauses) else []

    def chosen(self, n, s):
        types, rows = set(), []
        def row(x):
            if self.leaves(x):
                return self.expr(x, "void", s)[1]
            t, f = self.buffer(x, s)
            types.add(t)
            return f
        if n.head == "if":
            test = self.typed(n.args[0], "bool", s)
            rows = [(test, row(n.args[1])), (None, row(n.args[2]))]
        else:
            tests = self.cases(n.args[0], n.args[1:], s) if n.head == "match" else \
                [None if c.value[0].is_("else") else self.typed(c.value[0], "bool", s) for c in n.args]
            rows = [(test, row(x)) for test, x in zip(tests, self.choices(n))]
        t, = types
        return t, lambda e: next(f for test, f in rows if test is None or test(e))(e)

    def cases(self, x, clauses, s):
        """One test for each clause of a match, which evaluates x once."""
        t, f = self.expr(x, None, s)
        kept, out = [None], []
        for i, clause in enumerate(clauses):
            head = clause.value[0]
            many = [self.typed(c, t, s) for c in (head.value if head.kind == "list" else [head])
                    if not head.is_("else")]
            def test(e, i=i, many=many):
                if i == 0:
                    kept[0] = f(e)
                return not many or any(c(e) == kept[0] for c in many)
            out.append(test)
        return out

    def do_match(self, a, want, s, at):
        return self.rows(self.cases(a[0], a[1:], s), [c.value[1:] for c in a[1:]], want, s)

    def table(self, n, s):
        assert self.find(s, n.value)[0] == "dict", n.value
        return self.load(n.value)

    @staticmethod
    def is_number(raw):
        return raw[0].isdigit() or raw[0] in "-'"

    def typed(self, n, t, s):
        got, f = self.expr(n, t, s)
        assert got == t, f"{n.start}: expected {t}, got {got}"
        return f

    def literal(self, raw, want):
        floating = not raw.startswith(("0x", "'")) and any(c in raw for c in ".eE")
        t = want if want in INTS or want in FLOATS else "f64" if floating else \
            "i64" if raw[0] == "-" else "u8" if raw[0] == "'" else "u64"
        if t in FLOATS:
            v = Fraction(raw)
            v = single(v) if t == "f32" else double(v)
            if v == 0 and raw[0] == "-":
                v = -0.0
        else:
            v = number(raw)
            assert v is not None and limits(t)[0] <= v <= limits(t)[1], raw
        return t, lambda e: v

    def expr(self, n, want, s):
        if n.kind == "atom":
            raw = n.value
            if raw in ("true", "false"):
                return "bool", lambda e: raw == "true"
            if self.is_number(raw):
                return self.literal(raw, want)
            if self.types.get(want, [""])[0] == "enum" and not any(raw in scope for scope in s):
                i = self.types[want][1].index(raw)
                return want, lambda e: i
            kind, t = self.find(s, raw)
            assert kind not in ("buf", "dict", "list"), raw
            return t, self.load(raw)
        op, a, at = n.head, n.args, n.start
        if op in self.fns:
            return self.invoke(op, a, s, at)
        if want not in (None, "void") and self.leaves(n):
            return want, self.expr(n, "void", s)[1]
        if want == "void" and op in ("copy", "slot", "push", "pop"):
            _, f = self.expr(n, None, s)
            return "void", lambda e: f(e) and None
        if op in self.streams:
            raise Unsupported(op)
        if op in ("box", "shared"):
            t, init = self.expr(a[0], None, s)
            return (op, t), lambda e: Object(init(e))
        if op == "unbox":
            t, obj = self.expr(a[0], None, s)
            return t[1], lambda e: obj(e).value
        method = getattr(self, "do_" + op, None) if op.isidentifier() else None
        if method:
            return method(a, want, s, at)
        if op in UPDATES and a[0].head == "get":
            return self.update(UPDATES[op], a[0], a[1], s)
        if op in UPDATES and a[0].head == "field":
            return self.change(a[0], a[1], s, UPDATES[op])
        if op in UPDATES:
            kind, t = self.find(s, a[0].value)
            assert kind == "var"
            f, name = self.binary(UPDATES[op], a[0], a[1], t, s)[1], a[0].value
            return "void", lambda e: self.store(e, name, f(e))
        if op == "-" and len(a) == 1:
            return self.do_neg(a, want, s, at)
        if op in OPS and len(a) >= 2:
            hint = None if op in COMPARE else want
            if hint in (None, "void") and a[0].kind == "atom" and self.is_number(a[0].value):
                right = a[1]
                if right.kind == "atom":
                    hint = next((scope[right.value][1] for scope in reversed(s) if right.value in scope), None)
                elif (right.head == "get" and len(right.args) == 2 or
                      right.head == "lookup" and right.head not in self.fns) and right.args[0].kind == "atom":
                    hint = self.find(s, right.args[0].value)[1]
                elif right.head in INTS or right.head in FLOATS:
                    hint = right.head
            out = self.expr(a[0], hint, s)
            for b in a[1:]:
                out = self.combine(op, out, b, s)
            return out
        if (op in INTS or op in FLOATS or op == "bool") and len(a) == 1:
            return self.cast(op, a[0], s)
        raise Unsupported(op)

    @staticmethod
    def store(e, name, v):
        for scope in reversed(e):
            if name in scope:
                scope[name] = v
                return
        raise AssertionError(name)

    def passed(self, name, a, s, added=0):
        """The function that a call means, its result and its arguments."""
        params, ret, code = self.fns[name][:3]
        assert len(params) == len(a) + added
        fs, binds = [None] * len(a), {}
        # A bare number takes the type that the other arguments decide.
        bare = [self.letter(p[1]) and x.kind == "atom" and self.is_number(x.value) for p, x in zip(params, a)]
        for i in sorted(range(len(a)), key=lambda i: bare[i]):
            (_, t, mode), x = params[i], a[i]
            want = binds.get(t, None if self.letter(t) else t)
            if mode in ("list", "items", "dict"):
                kind, got = self.find(s, x.value)
                assert kind == ("list" if mode == "items" else mode)
                fs[i] = self.load(x.value)
            elif mode == "look":
                got, fs[i] = self.expr(x, None, s)
                # Any kind of owner can lend an object to a reader.
                assert got[1] == want[1]
                continue
            else:
                got, fs[i] = self.buffer(x, s) if mode else self.expr(x, want, s)
            assert want in (None, got), f"{x.start}: expected {want}, got {got}"
            if want is None:
                binds[t] = got
        if binds:
            name = ":".join([name, *(binds[t] for t in sorted(binds))])
            ret = binds.get(ret, ret)
            self.fns.setdefault(name, [[(p[0], binds.get(p[1], p[1]), p[2]) for p in params], ret,
                                       [bound(n, binds) for n in code], None])
        self.calls[self.current].add(name)
        return name, ret, fs

    def invoke(self, name, a, s, at):
        name, ret, fs = self.passed(name, a, s)
        caller = self.current

        def go(e):
            args = [f(e) for f in fs]
            group = self.group.get(name)
            if group is not None and group == self.group.get(caller) and self.active[group] == NEST:
                raise Trap("R_STACK", at)
            return self.call(name, args)
        return ret, go

    def binary(self, op, a, b, want, s):
        return self.combine(op, self.expr(a, None if op in COMPARE else want, s), b, s)

    def combine(self, op, left, b, s):
        cmp = op in COMPARE
        t, x = left
        y = self.typed(b, t, s)
        if cmp:
            f = {"==": lambda p, q: p == q, "!=": lambda p, q: p != q, "<": lambda p, q: p < q,
                 "<=": lambda p, q: p <= q, ">": lambda p, q: p > q, ">=": lambda p, q: p >= q}[op]
            return "bool", lambda e: f(x(e), y(e))
        if op in ("min", "max"):
            def pick(e):
                p, q = x(e), y(e)
                if t in FLOATS:
                    if math.isnan(p):
                        return q
                    if math.isnan(q):
                        return p
                    if p == q == 0:
                        p_low = math.copysign(1, p) < 0
                        return (p if p_low else q) if op == "min" else (q if p_low else p)
                return min(p, q) if op == "min" else max(p, q)
            return t, pick
        if t in FLOATS:
            f = {"+": lambda p, q: p + q, "-": lambda p, q: p - q, "*": lambda p, q: p * q, "/": divide}[op]
            return t, lambda e: narrow(f(x(e), y(e)), t)
        signed, bits = INTS[t]

        def go(e):
            p, q = x(e), y(e)
            if op in "/%":
                if q == 0:
                    raise Trap("R_ZERO", b.start)
                if signed and p == limits(t)[0] and q == -1:
                    raise Trap("R_DIV_OVERFLOW", b.start)
                d = abs(p) // abs(q)
                d = -d if (p < 0) != (q < 0) else d
                return d if op == "/" else p - d * q
            if op[-1] == "!":
                v = {"+!": p + q, "-!": p - q, "*!": p * q}[op]
                if wrap(v, t) != v:
                    raise Trap("R_OVERFLOW", b.start)
                return v
            if op in ("<<", ">>"):
                if not 0 <= q < bits:
                    raise Trap("R_SHIFT", b.start)
                return wrap(p << q, t) if op == "<<" else p >> q
            return wrap({"+": p + q, "-": p - q, "*": p * q, "&": p & q, "|": p | q, "^": p ^ q}[op], t)
        return t, go

    def cast(self, to, x, s):
        t, f = self.expr(x, None, s)
        at = x.start

        def go(e):
            v = f(e)
            if to == "bool":
                return v != 0
            if t in FLOATS and to in INTS:
                signed, bits = INTS[to]
                low, high = (-(1 << bits - 1), 1 << bits - 1) if signed else (0, 1 << bits)
                if not low <= v < high:
                    raise Trap("R_CAST", at)
                return int(v)
            if to in INTS:
                return wrap(int(v), to)
            if t in FLOATS:
                top = float(2**128 - 2**104)
                if to == "f32" and t == "f64" and math.isfinite(v) and abs(v) > top:
                    raise Trap("R_CAST", at)
                return narrow(v, to)
            return single(int(v)) if to == "f32" else double(int(v))
        return to, go

    # Loops. A source binds successive items. `leave` handles break.
    def source(self, a, s, item):
        """Return (bound type, kind, iterator factory) for the forms before a body."""
        if len(a) == 1:
            n = a[0]
            head = n.head if n.head in self.streams else None
            if head == "ints":
                kind = n.args[0].value if n.args and n.args[0].value in INTS else None
                rest = n.args[kind is not None:]
                cap = number(rest[0].value) if rest else 65536
                return (kind or "u64"), "let", lambda e: self.decimals(kind, item, cap)
            if head == "chunks":
                cap = number(n.args[0].value) if n.args else 65536
                def chunks(e):
                    while part := self.stdin.read(cap):
                        yield View(part, 0, len(part), "u8")
                return "u8", "buf", chunks
            if head in ("lines", "words"):
                cap = number(n.args[0].value) if n.args else 1 << 20
                return "u8", "buf", lambda e: self.pieces(cap, item, head == "lines")
            t, b = self.buffer(n, s)
            def each(e):
                view = b(e)
                for i in range(view.len):
                    yield view.data[view.at + i]
            return t, "let", each
        lo, hi = self.typed(a[0], "u64", s), self.typed(a[1], "u64", s)
        def span(e):
            first = lo(e)
            yield from range(first, hi(e))
        return "u64", "let", span

    # A scanner reads ahead by its capacity. Leaving the loop drops the rest.
    def decimals(self, kind, at, cap, scratch=None):
        value, digits, negative = 0, 0, False
        signed = kind and INTS[kind][0]
        block, pos = b"", 0
        while True:
            if pos == len(block):
                block, pos = self.stdin.read(cap), 0
                if scratch:
                    scratch.data[scratch.at:scratch.at + len(block)] = list(block)
            c = block[pos:pos + 1]
            pos += 1
            if c and c.isdigit():
                value, digits = value * 10 + c[0] - 48, digits + 1
                continue
            if c == b"-" and signed and not digits and not negative:
                negative = True
                continue
            if c not in (b"", *SPACE) or negative and not digits:
                raise Trap("R_DECIMAL", at)
            if digits:
                value = -value if negative else value
                if kind and not limits(kind)[0] <= value <= limits(kind)[1]:
                    raise Trap("R_DECIMAL", at)
                yield value if kind else value & MAX
            if not c:
                return
            value, digits, negative = 0, 0, False

    def pieces(self, cap, at, lines):
        block, ended = b"", False
        while True:
            if not lines:
                block = block.lstrip(b" \t\r\n")
            stops = [i for i in (block.find(c) for c in ((b"\n",) if lines else SPACE)) if i >= 0]
            if not stops and not ended and len(block) - (lines and block.endswith(b"\r")) <= cap:
                part = self.stdin.read(min(max(cap + 2, 8192) - len(block), 65536))
                block, ended = block + part, not part
                continue
            n = min(stops, default=len(block))
            if n - (lines and block[:n].endswith(b"\r")) > cap:
                raise Trap("R_LINE" if lines else "R_WORD", at)
            if not block:
                return
            data = block[:n]
            block = block[n + lines:]
            if lines and data.endswith(b"\r"):
                data = data[:-1]
            yield View(data, 0, len(data), "u8")

    def loop(self, name, a, body, want, s, step):
        """Compile a body run once per item. `step(value, element)` accumulates."""
        t, kind, items = self.source(a, s, a[0].start)
        s.append({name: (kind, t)} if name else {})
        if isinstance(body, list):
            got, f = self.body(body, want or "void", s)
        else:
            got, f = self.expr(body, want, s)
        s.pop()
        if step is None:
            return got, items, f
        assert got == (want or "void"), f"loop body is {got}"

        def go(e, acc):
            for v in items(e):
                self.spend()
                e.append({name: v} if name else {})
                depth = len(e)
                try:
                    step(acc, f(e), v)
                except Continue:
                    del e[depth:]
                except Break:
                    del e[depth:]
                    break
                finally:
                    e.pop()
        return t, go

    def do_for(self, a, want, s, at):
        cut = 2 if a[1].head in self.streams or self.is_view(a[1], s) else 3
        _, go = self.loop(a[0].value, a[1:cut], a[cut:], None, s, lambda acc, v, x: None)
        return "void", lambda e: go(e, None)

    def do_for_u64(self, a, want, s, at):
        _, b = self.buffer(a[1], s)
        s.append({a[0].value: ("let", "u64")})
        _, f = self.body(a[2:], "void", s)
        s.pop()
        def go(e):
            scratch = b(e)
            if not scratch.len:
                raise Trap("R_BOUNDS", a[1].start)
            for v in self.decimals(None, at, scratch.len, scratch):
                self.spend()
                e.append({a[0].value: v})
                try:
                    f(e)
                except Continue:
                    pass
                except Break:
                    break
                finally:
                    e.pop()
        return "void", go

    def do_while(self, a, want, s, at):
        test = self.typed(a[0], "bool", s)
        _, f = self.body(a[1:], "void", s)
        def go(e):
            while True:
                self.spend()
                try:
                    if not test(e):
                        break
                    f(e)
                except Continue:
                    pass
                except Break:
                    break
        return "void", go

    def total(self, name, a, body, want, s):
        kind = {}
        def add(acc, v, x):
            acc[0] = acc[0] + v if kind["t"] in FLOATS else (acc[0] + int(v)) & MAX
        if want == "bool":
            kind["t"] = "u64"
            _, go = self.loop(name, a, body, want, s, add)
        else:
            kind["t"] = self.loop(name, a, body, want, s, None)[0]
            _, go = self.loop(name, a, body, kind["t"], s, add)
        t = kind["t"]
        out = "f64" if t in FLOATS else "i64" if INTS[t][0] else "u64"
        def run(e):
            acc = [0.0 if t in FLOATS else 0]
            go(e, acc)
            return acc[0] if t in FLOATS else wrap(acc[0], out)
        return out, run

    def do_sum(self, a, want, s, at):
        if len(a) == 1 and a[0].head not in self.streams:
            t, b = self.buffer(a[0], s)
            if t in FLOATS:
                def go(e):
                    acc = 0.0
                    for v in b(e).items():
                        acc += v
                    return acc
                return "f64", go
            out = "i64" if t in INTS and INTS[t][0] else "u64"
            return out, lambda e: wrap(sum(b(e).items()), out)
        if len(a) == 1:
            t, shape, items = self.source(a, s, a[0].start)
            if shape == "buf":
                return "u64", lambda e: sum(sum(v.items()) for v in items(e)) & MAX
            out = "i64" if INTS[t][0] else "u64"
            return out, lambda e: wrap(sum(items(e)), out)
        return self.total(a[0].value, a[1:-1], a[-1], None, s)

    def do_parallel(self, a, want, s, at):
        """One call for each part, in order. No part sees what others write."""
        count = self.typed(a[0], "u64", s)
        name, ret, fs = self.passed(a[1].value, a[2:], s, 1)
        assert ret == "void"
        def go(e):
            n = count(e)
            if not 1 <= n <= 64:
                raise Trap("R_BOUNDS", a[0].start)
            view, *rest = [f(e) for f in fs]
            each, more = divmod(view.len, n)
            for k in range(n):
                start = each * k + min(k, more)
                part = View(view.data, view.at + start, each + (k < more), view.type)
                self.call(name, [part, *rest, start])
        return "void", go

    def do_parallel_sum(self, a, want, s, at):
        name = a[0].value
        lo, hi = self.typed(a[1], "u64", s), self.typed(a[2], "u64", s)
        self.calls[self.current].add(name)
        def go(e):
            first, end = lo(e), hi(e)
            return sum(self.call(name, [i]) for i in range(first, end)) & MAX
        return "u64", go

    def do_count(self, a, want, s, at):
        return self.total(a[0].value, a[1:-1], a[-1], "bool", s)

    def do_count_eq(self, a, want, s, at):
        t, b = self.buffer(a[0], s)
        x = self.typed(a[1], t, s)
        def go(e):
            view, key = b(e), x(e)
            return sum(v == key for v in view.items())
        return "u64", go

    def do_find_eq(self, a, want, s, at):
        t, b = self.buffer(a[0], s)
        x = self.typed(a[1], t, s)
        def go(e):
            view, key = b(e), x(e)
            return next((i for i, v in enumerate(view.items()) if v == key), view.len)
        return "u64", go

    def transform(self, a, s, keep):
        t, b = self.buffer(a[1], s)
        s.append({a[0].value: ("let", t)})
        _, f = self.expr(a[2], "bool" if keep else t, s)
        s.pop()
        def go(e):
            view, kept = b(e), 0
            for i in range(view.len):
                self.spend()
                v = view.data[view.at + i]
                e.append({a[0].value: v})
                try:
                    r = f(e)
                    if not keep:
                        view.data[view.at + i] = r
                    elif r:
                        view.data[view.at + kept] = v
                        kept += 1
                except Continue:
                    pass
                except Break:
                    break
                finally:
                    e.pop()
            return kept if keep else None
        return ("u64" if keep else "void"), go

    def do_map(self, a, want, s, at):
        return self.transform(a, s, False)

    def do_filter(self, a, want, s, at):
        return self.transform(a, s, True)

    def do_sort(self, a, want, s, at):
        t, b = self.buffer(a[0], s)
        if len(a) == 4:
            return self.merge(t, b, a, s, at)
        def order(v):
            return (math.isnan(v), v, math.copysign(1, v)) if t in FLOATS else v
        def go(e):
            view = b(e)
            view.data[view.at:view.at + view.len] = sorted(view.items(), key=order)
        return "void", go

    def merge(self, t, b, a, s, at):
        """Merge runs from the bottom up. The order of comparisons counts."""
        x, y = a[1].value, a[2].value
        s.append({x: ("let", t), y: ("let", t)})
        less = self.typed(a[3], "bool", s)
        s.pop()
        owner, size = self.current, self.layout(t)[0]
        def go(e):
            view = b(e)
            n, run = view.len, 1
            if n > (32 << 20 if owner in self.group else 1 << 30) // size:
                raise Trap("R_LIST", at)
            one, two = view, View([None] * n, 0, n, t)
            while run < n:
                high = 0
                while high < n:
                    i = k = high
                    j = mid = min(i + run, n)
                    high = min(mid + run, n)
                    while k < high:
                        right = i == mid
                        if not right and j < high:
                            self.spend()
                            e.append({x: one.data[one.at + j], y: one.data[one.at + i]})
                            right = less(e)
                            e.pop()
                        two.data[two.at + k] = one.data[one.at + (j if right else i)]
                        i, j, k = i + (not right), j + right, k + 1
                one, two, run = two, one, 2 * run
            view.data[view.at:view.at + n] = one.data[one.at:one.at + n]
        return "void", go

    def do_parse(self, a, want, s, at):
        name = a[0].value
        t = self.types[name][1] if name in self.types else name
        b = self.buffer(a[1], s)[1]
        def go(e):
            code, v = parse_text(b(e).bytes(), t)
            if name == t:
                if code:
                    raise Trap("R_PARSE", at)
                return v
            return (False, code) if code else (True, v)
        return name, go

    def do_arg_count(self, a, want, s, at):
        return "u64", lambda e: len(self.argv)

    # Control flow and scalars.
    def do_do(self, a, want, s, at):
        return self.body(a, want, s) if a else ("void", lambda e: None)

    def do_if(self, a, want, s, at):
        test = self.typed(a[0], "bool", s)
        nothing = lambda e: None
        if len(a) == 3:
            quiet = want == "void"
            if self.leaves(a[1]) and not self.leaves(a[2]):
                _, yes = self.expr(a[1], "void", s)
                t, no = ("void", nothing) if quiet and self.idle(a[2]) else self.expr(a[2], want, s)
                return t, lambda e: yes(e) if test(e) else no(e)
            if quiet and self.idle(a[1]) != self.idle(a[2]):
                t, yes = ("void", nothing) if self.idle(a[1]) else self.expr(a[1], want, s)
                t, no = ("void", nothing) if self.idle(a[2]) else self.expr(a[2], want, s)
                return "void", lambda e: yes(e) if test(e) else no(e)
        t, yes = self.expr(a[1], want, s)
        no = self.typed(a[2], t, s) if len(a) == 3 else (lambda e: None)
        return t, lambda e: yes(e) if test(e) else no(e)

    def do_cond(self, a, want, s, at):
        tests = [None if c.value[0].is_("else") else self.typed(c.value[0], "bool", s) for c in a]
        return self.rows(tests, [c.value[1:] for c in a], want, s)

    def rows(self, tests, bodies, want, s):
        rows, t = [], None
        for check, body in zip(tests, bodies):
            if want == "void" and len(body) == 1 and self.idle(body[0]):
                f = lambda e: None
            elif self.leaves(body[-1]):
                _, f = self.body(body, "void", s)
            else:
                got, f = self.body(body, t or want, s)
                assert t in (None, got)
                t = got
            rows.append((check, f))
        t = t or "void"
        def go(e):
            for check, f in rows:
                if check is None or check(e):
                    return f(e)
        return t, go

    def do_return(self, a, want, s, at):
        f = self.typed(a[0], self.ret, s) if a else (lambda e: None)
        def go(e):
            raise Return(f(e))
        return "void", go

    def do_and(self, a, want, s, at):
        fs = [self.typed(x, "bool", s) for x in a]
        return "bool", lambda e: all(f(e) for f in fs)

    def do_or(self, a, want, s, at):
        fs = [self.typed(x, "bool", s) for x in a]
        return "bool", lambda e: any(f(e) for f in fs)

    def do_not(self, a, want, s, at):
        f = self.typed(a[0], "bool", s)
        return "bool", lambda e: not f(e)

    def do_set(self, a, want, s, at):
        if a[0].head == "get":
            return self.do_put([*a[0].args, a[1]], want, s, at)
        if a[0].head == "field":
            return self.change(a[0], a[1], s)
        kind, t = self.find(s, a[0].value)
        assert kind == "var"
        f = self.typed(a[1], t, s)
        return "void", lambda e: self.store(e, a[0].value, f(e))

    def do_break(self, a, want, s, at):
        def go(e):
            raise Break
        return "void", go

    def do_continue(self, a, want, s, at):
        def go(e):
            raise Continue
        return "void", go

    def do_assert(self, a, want, s, at):
        f = self.typed(a[0], "bool", s)
        def go(e):
            if not f(e):
                raise Trap("R_ASSERT", at)
        return "void", go

    def do_neg(self, a, want, s, at):
        t, f = self.expr(a[0], want, s)
        return t, (lambda e: -f(e)) if t in FLOATS else (lambda e: wrap(-f(e), t))

    def do_abs(self, a, want, s, at):
        t, f = self.expr(a[0], want, s)
        assert t in FLOATS or INTS[t][0]
        return t, (lambda e: abs(f(e))) if t in FLOATS else (lambda e: wrap(abs(f(e)), t))

    def do_sqrt(self, a, want, s, at):
        t, f = self.expr(a[0], want if want in FLOATS else "f64", s)
        assert t in FLOATS
        def go(e):
            v = f(e)
            return math.nan if v < 0 else narrow(math.sqrt(v), t)
        return t, go

    def do_bitnot(self, a, want, s, at):
        t, f = self.expr(a[0], want, s)
        return t, lambda e: wrap(~f(e), t)

    def bits(self, a, s, f):
        t, x = self.expr(a[0], None, s)
        bits = INTS[t][1]
        return "u64", lambda e: f(x(e) & (1 << bits) - 1, bits)

    def do_popcnt(self, a, want, s, at):
        return self.bits(a, s, lambda v, n: v.bit_count())

    def do_clz(self, a, want, s, at):
        return self.bits(a, s, lambda v, n: n - v.bit_length())

    def do_ctz(self, a, want, s, at):
        return self.bits(a, s, lambda v, n: (v & -v).bit_length() - 1 if v else n)

    # Buffers.
    def do_len(self, a, want, s, at):
        if a[0].kind == "atom" and self.find(s, a[0].value)[0] == "dict":
            d = self.load(a[0].value)
            return "u64", lambda e: len(d(e).keys)
        _, b = self.buffer(a[0], s)
        return "u64", lambda e: b(e).len

    def do_get(self, a, want, s, at):
        t, b = self.buffer(a[0], s)
        i = self.typed(a[1], "u64", s)
        def go(e):
            view, k = b(e), i(e)
            if k >= view.len:
                raise Trap("R_BOUNDS", a[1].start)
            return view.data[view.at + k]
        return t, go

    def do_put(self, a, want, s, at):
        t, b = self.buffer(a[0], s)
        i, x = self.typed(a[1], "u64", s), self.typed(a[2], t, s)
        def go(e):
            view, k = b(e), i(e)
            if k >= view.len:
                raise Trap("R_BOUNDS", a[1].start)
            view.data[view.at + k] = x(e)
        return "void", go

    def update(self, op, place, x, s):
        """One bounds check, then the old value, then the operand."""
        t, b = self.buffer(place.args[0], s)
        i, old = self.typed(place.args[1], "u64", s), []
        f = self.combine(op, (t, lambda e: old.pop()), x, s)[1]
        def go(e):
            view, k = b(e), i(e)
            if k >= view.len:
                raise Trap("R_BOUNDS", place.args[1].start)
            old.append(view.data[view.at + k])
            view.data[view.at + k] = f(e)
        return "void", go

    def place(self, n, s):
        """Type of an assignable form and a function that gives its reader and writer."""
        if n.head == "field":
            of, open = self.place(n.args[0], s)
            fields = self.types[of[1] if isinstance(of, tuple) else of][1]
            i = [f[0] for f in fields].index(n.args[1].value)
            def part(e):
                read, write = open(e)
                if isinstance(of, tuple):
                    obj = read()
                    read, write = lambda: obj.value, lambda v: setattr(obj, "value", v)
                def store(v):
                    old = read()
                    write(old[:i] + (v,) + old[i + 1:])
                return lambda: read()[i], store
            return fields[i][1], part
        if n.head == "get":
            t, b = self.buffer(n.args[0], s)
            i = self.typed(n.args[1], "u64", s)
            def element(e):
                view, k = b(e), i(e)
                if k >= view.len:
                    raise Trap("R_BOUNDS", n.args[1].start)
                return lambda: view.data[view.at + k], lambda v: view.data.__setitem__(view.at + k, v)
            return t, element
        kind, t = self.find(s, n.value)
        get = self.load(n.value)
        if isinstance(t, tuple):
            def cell(e):
                obj = get(e)
                return lambda: obj.value, lambda v: setattr(obj, "value", v)
            return t[1], cell
        # A fixed struct binding can still lead to a mutable child.
        assert kind in ("var", "let")
        return t, lambda e: (lambda: get(e), lambda v: self.store(e, n.value, v))

    def change(self, place, x, s, op=None):
        (t, open), old = self.place(place, s), []
        f = self.combine(op, (t, lambda e: old.pop()), x, s)[1] if op else self.typed(x, t, s)
        def go(e):
            read, write = open(e)
            if op:
                old.append(read())
            write(f(e))
        return "void", go

    # Lists.
    def listed(self, n, s):
        kind, t = self.find(s, n.value)
        assert kind == "list", n.value
        return t, self.load(n.value)

    def do_push(self, a, want, s, at):
        t, xs = self.listed(a[0], s)
        x = self.typed(a[1], t, s)
        def go(e):
            v, l = x(e), xs(e)
            l.extend([v], at)
            return l.len - 1
        return "u64", go

    def do_pop(self, a, want, s, at):
        t, xs = self.listed(a[0], s)
        def go(e):
            l = xs(e)
            if not l.len:
                raise Trap("R_BOUNDS", at)
            l.len -= 1
            return l.data[l.len]
        return t, go

    def do_clear(self, a, want, s, at):
        _, xs = self.listed(a[0], s)
        def go(e):
            xs(e).len = 0
        return "void", go

    def do_release(self, a, want, s, at):
        t, xs = self.listed(a[0], s)
        def go(e):
            l = xs(e)
            l.data[:l.len] = [self.zero(t)] * l.len
            l.len = 0
        return "void", go

    def do_resize(self, a, want, s, at):
        t, xs = self.listed(a[0], s)
        n = self.typed(a[1], "u64", s)
        def go(e):
            count, l = n(e), xs(e)
            if count > l.cap:
                raise Trap("R_LIST", at)
            if count > l.len:
                l.extend([self.zero(t)] * (count - l.len), at)
            l.len = count
        return "void", go

    def do_append(self, a, want, s, at):
        t, xs = self.listed(a[0], s)
        if t == "u8":
            fs = self.pieces_of(a[1:], s)
        else:
            fs = [(self.buffer(x, s)[1], View.items) for x in a[1:]]
        def go(e):
            values = [f(e) for f, _ in fs]
            for v, (_, items) in zip(values, fs):
                xs(e).extend(items(v), at)
        return "void", go

    # Dicts. An integer key is its 64-bit value as eight bytes.
    def position(self, a, s, borrow=False):
        d = self.table(a[0], s)
        if self.is_view(a[1], s):
            t, b = self.buffer(a[1], s)
            assert t == "u8"
            return d, b if borrow else lambda e: b(e).bytes()
        t, x = self.expr(a[1], None, s)
        assert t in INTS
        return d, lambda e: (x(e) & MAX).to_bytes(8, "little")

    def do_lookup(self, a, want, s, at):
        d, key = self.position(a, s)
        t = self.find(s, a[0].value)[1]
        default = self.typed(a[2], t, s)
        def go(e):
            table, k = d(e), key(e)
            return table.values[k] if k in table.values else default(e)
        return t, go

    def do_insert(self, a, want, s, at):
        d, key = self.position(a, s, borrow=True)
        value = self.typed(a[2], self.find(s, a[0].value)[1], s)
        def go(e):
            table, k, v = d(e), key(e), value(e)
            if isinstance(k, View):
                k = k.bytes()
            table.slot(k, at)
            table.values[k] = v
        return "void", go

    def do_find(self, a, want, s, at):
        d, key = self.position(a, s)
        def go(e):
            table, k = d(e), key(e)
            return table.at.get(k, len(table.keys))
        return "u64", go

    def do_slot(self, a, want, s, at):
        d, key = self.position(a, s)
        def go(e):
            return d(e).slot(key(e), at)
        return "u64", go

    def do_wipe(self, a, want, s, at):
        _, b = self.buffer(a[0], s)
        def go(e):
            v = b(e)
            v.data[v.at:v.at + v.len] = [0] * v.len
        return "void", go

    def do_copy(self, a, want, s, at):
        (_, x), (_, y) = self.buffer(a[0], s), self.buffer(a[1], s)
        def go(e):
            src, dst = x(e), y(e)
            if src.len > dst.len:
                raise Trap("R_BOUNDS")
            dst.data[dst.at:dst.at + src.len] = list(src.items())
            return src.len
        return "u64", go

    def do_text_eq(self, a, want, s, at):
        (_, x), (_, y) = self.buffer(a[0], s), self.buffer(a[1], s)
        return "bool", lambda e: (lambda p, q: p.bytes() == q.bytes())(x(e), y(e))

    def do_text_lt(self, a, want, s, at):
        (_, x), (_, y) = self.buffer(a[0], s), self.buffer(a[1], s)
        return "bool", lambda e: (lambda p, q: p.bytes() < q.bytes())(x(e), y(e))

    def do_utf8_len(self, a, want, s, at):
        _, b = self.buffer(a[0], s)
        def go(e):
            try:
                return len(b(e).bytes().decode("utf-8"))
            except UnicodeDecodeError:
                return MAX
        return "u64", go

    def do_utf8_valid(self, a, want, s, at):
        f = self.do_utf8_len(a, want, s, at)[1]
        return "bool", lambda e: f(e) != MAX

    # Input and output.
    def do_read(self, a, want, s, at):
        _, b = self.buffer(a[0], s)
        def go(e):
            v = b(e)
            part = self.stdin.read(v.len)
            v.data[v.at:v.at + len(part)] = list(part)
            return len(part)
        return "u64", go

    def do_write(self, a, want, s, at):
        _, b = self.buffer(a[0], s)
        k = self.typed(a[1], "u64", s) if len(a) == 2 else None
        def go(e):
            v = b(e)
            n = k(e) if k else v.len
            if n > v.len:
                raise Trap("R_BOUNDS", a[1].start)
            self.out += v.bytes()[:n]
        return "void", go

    def pieces_of(self, a, s):
        """A reader and a formatter for everything that print accepts."""
        fs = []
        for x in a:
            if self.is_view(x, s):
                t, f = self.buffer(x, s)
                assert t == "u8"
                fs.append((f, View.bytes))
            elif x.head == "fixed":
                t, f = self.expr(x.args[0], None, s)
                assert t in FLOATS
                fs.append((f, lambda v, n=number(x.args[1].value): (f"{v:.{n}f}" if v == v else "nan").encode()))
            else:
                t, f = self.expr(x, None, s)
                names = self.types[t][1] if t in self.types else None
                fs.append((f, lambda v, t=t, names=names: (names[v] if names else show(v, t)).encode()))
        return fs

    def do_print(self, a, want, s, at, error=False):
        fs = self.pieces_of(a, s)
        def go(e):
            # Evaluate every item, then read the views and write the line.
            values = [f(e) for f, _ in fs]
            line = b"".join(text(v) for v, (_, text) in zip(values, fs)) + b"\n"
            if error:
                self.err += line
            else:
                self.out += line
        return "void", go

    def do_eprint(self, a, want, s, at):
        return self.do_print(a, want, s, at, True)

    def do_print_hex(self, a, want, s, at):
        _, b = self.buffer(a[0], s)
        def go(e):
            self.out += b(e).bytes().hex().encode() + b"\n"
        return "void", go

    def do_exit(self, a, want, s, at):
        f = self.typed(a[0], "i32", s)
        def go(e):
            raise Exit(f(e))
        return "void", go

    def do_flush(self, a, want, s, at):
        return "void", lambda e: None

    # Named values.
    def do_new(self, a, want, s, at):
        fields = self.types[a[0].value][1]
        fs = [self.typed(x, t, s) for x, (_, t) in zip(a[1:], fields, strict=True)]
        return a[0].value, lambda e: tuple(f(e) for f in fs)

    def do_field(self, a, want, s, at):
        t, f = self.expr(a[0], None, s)
        if isinstance(t, tuple):
            t, f = t[1], lambda e, obj=f: obj(e).value
        fields = self.types[t][1]
        i = [x[0] for x in fields].index(a[1].value)
        return fields[i][1], lambda e: f(e)[i]

    def do_variant(self, a, want, s, at):
        i = self.types[a[0].value][1].index(a[1].value)
        return a[0].value, lambda e: i

    def do_ok(self, a, want, s, at):
        f = self.typed(a[1], self.types[a[0].value][1], s)
        return a[0].value, lambda e: (True, f(e))

    def do_err(self, a, want, s, at):
        f = self.typed(a[1], "u64", s)
        return a[0].value, lambda e: (False, f(e))

    def do_is_ok(self, a, want, s, at):
        f = self.expr(a[0], None, s)[1]
        return "bool", lambda e: f(e)[0]

    def result(self, a, s, at, good):
        t, f = self.expr(a[0], None, s)
        def go(e):
            v = f(e)
            if v[0] != good:
                raise Trap("R_RESULT", at)
            return v[1]
        return (self.types[t][1] if good else "u64"), go

    def do_unwrap(self, a, want, s, at):
        return self.result(a, s, at, True)

    def do_error(self, a, want, s, at):
        return self.result(a, s, at, False)


def run(source, stdin=b"", args=(), fuel=2_000_000, tests=False):
    """Return (status, stdout, stderr) exactly as the native program would."""
    m = Machine(source, stdin, args, fuel)
    try:
        if tests:
            for name in m.tests:
                m.out += name.encode() + b"\n"
                if not m.call("test " + name, []):
                    return 1, bytes(m.out), bytes(m.err)
            return 0, bytes(m.out), bytes(m.err)
        status = m.call("main", [])
        return (status or 0) & 0xFFFFFFFF, bytes(m.out), bytes(m.err)
    except Exit as e:
        return e.status & 0xFFFFFFFF, bytes(m.out), bytes(m.err)
    except Trap as t:
        return 101, bytes(m.out), bytes(m.err) + t.text.encode() + b"\n"


if __name__ == "__main__":
    status, out, err = run(open(sys.argv[1], encoding="utf-8").read(), sys.stdin.buffer.read(), sys.argv[2:])
    sys.stdout.buffer.write(out)
    sys.stderr.buffer.write(err)
    sys.exit(status)
