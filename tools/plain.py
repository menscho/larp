"""Random programs in the plain form, compared with CPython.

    python tools/plain.py --count 2000 --seed 1 [--backend eval fast] [--jobs 4]

The plain form is a part of Python, so Python is its model. A program must
print the same bytes and end the same way. Larp may stop where a number needs
more than 64 bits, and then everything before must be the same.
"""
import argparse
import concurrent.futures
import contextlib
import io
import pathlib
import random
import re
import subprocess
import sys
import tempfile
import warnings

ROOT = pathlib.Path(__file__).resolve().parent.parent
LARP = ROOT / ("larp.exe" if sys.platform == "win32" else "larp")
SCALARS = ["int", "str", "bool", "float"]
TYPES = SCALARS + ["list[int]", "list[str]", "list[list[int]]", "dict[str, int]", "dict[int, str]",
                   "dict[str, list[int]]", "set[int]", "set[str]", "tuple[int, str]",
                   "list[tuple[int, str]]", "int | None", "dict[tuple[int, str], int]",
                   "num", "any", "maybe", "list[num]", "list[any]", "list[maybe]", "set[num]",
                   "dict[num, str]", "dict[any, num]", "dict[str, any]", "tuple[num, any]",
                   "bytes", "bytearray"]
# Values whose kind is only known at run time.
MIXED = """import math, operator, re, zlib
from itertools import *
NUM = [0, 1, 2.0, 0.5, -3, -2.25, 7, 1e3, 1.0, 2]
ANY = [0, "a", 1.0, True, "ab", 2.5, -3, "", 1, False, "12", 2.0]
def num(i): return NUM[i % 10]
def any_(i): return ANY[i % 12]
def maybe(i): return None if i % 4 == 0 else ANY[i % 12]"""
WORDS = ["", "a", "b", "ab", "ba", "abc", "x y", "  pad ", "A,b,,c", "12", "-7", "0", "Zz", "it's", "q\"", "1.5", "l\n"]


def note(ty):
    """A type as an annotation."""
    for short, long in ("num", "float"), ("any", "int | str | float"), ("maybe", "int | str | None"):
        ty = re.sub(rf"\b{short}\b", long, ty)
    return ty


class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.out = []
        self.scopes = [{}]
        self.functions = []
        self.names = 0
        self.depth = 0
        self.loops = 0

    def name(self):
        self.names += 1
        return f"v{self.names}"

    def pick(self, *items):
        return self.r.choice(items)

    def known(self, ty):
        return [n for s in self.scopes for n, t in s.items() if t == ty]

    def small(self):
        return str(self.r.choice([0, 1, 2, 3, 5, 7, 10, -1, -2, -3]))

    def expr(self, ty, d=0):
        """An expression of a type. Deeper ones are simpler."""
        names = self.known(ty)
        if names and self.r.random() < 0.45 or d > 3 and names:
            return self.r.choice(names)
        if d > 3 or self.r.random() < 0.2:
            return self.literal(ty, d)
        fs = [f for f in self.functions if f[2] == ty]
        if fs and self.r.random() < 0.2:
            name, params, _ = self.r.choice(fs)
            return f"{name}({', '.join(self.expr(p, d + 1) for p in params)})"
        e = lambda t: self.expr(t, d + 1)
        if self.r.random() < 0.07:
            return f"({e(ty)} if {e('bool')} else {e(ty)})"
        return getattr(self, "x_" + KEYS[ty])(e, d)

    def literal(self, ty, d=0):
        r = self.r
        if ty == "int":
            return str(r.choice([0, 1, 2, 3, 7, 10, 64, 100, 255, -1, -2, -5, -100, r.randint(-10**6, 10**6),
                                 2**31, 2**62, -2**63 + 1]))
        if ty == "str":
            return repr(r.choice(WORDS))
        if ty == "bool":
            return self.pick("True", "False")
        if ty == "float":
            return repr(r.choice([0.0, 1.0, 0.5, -2.25, 3.14159, 1e10, 1e-7, 100.0, r.uniform(-1000, 1000)]))
        if ty == "num":
            return self.pick(self.literal("int"), self.literal("float"), f"num({r.randint(0, 9)})")
        if ty in ("any", "maybe"):
            return f"{ty.replace('any', 'any_')}({r.randint(0, 11)})"
        if ty == "int | None":
            return self.pick("None", self.small())
        n = r.randint(0, 3)
        if ty.startswith("byte"):
            text = repr(bytes(r.choice([0, 1, 7, 32, 65, 97, 98, 200, 255]) for _ in range(n)))
            return text if ty == "bytes" else f"bytearray({text})"
        if ty == "list[int]" and r.random() < 0.4:
            return f"([{self.pick(0, 0, 1, 255, 256)}] * {n})"
        if ty.startswith("list["):
            return "[" + ", ".join(self.literal(ty[5:-1], d) for _ in range(n)) + "]"
        if ty.startswith("set["):
            return "{" + ", ".join(self.literal(ty[4:-1], d) for _ in range(max(n, 1))) + "}"
        if ty == "tuple[int, str]":
            return f"({self.small()}, {self.literal('str')})"
        if ty == "tuple[num, any]":
            return f"({self.literal('num')}, {self.literal('any')})"
        key, value = PAIRS[ty]
        return "{" + ", ".join(f"{self.literal(key)}: {self.literal(value)}" for _ in range(n)) + "}"

    def lists(self):
        return self.pick("list[int]", "list[str]", "list[tuple[int, str]]", "list[list[int]]")

    def x_int(self, e, d):
        r = self.r
        seq = self.pick("str", self.lists(), "dict[str, int]", "set[int]", "set[num]", "dict[any, num]")
        return r.choice([
            lambda: f"({e('int')} {self.pick('+', '-', '*', '+', '-')} {e('int')})",
            lambda: f"({e('int')} {self.pick('//', '%')} {self.pick(self.small(), e('int'))})",
            lambda: f"({e('int')} {self.pick('&', '|', '^')} {e('int')})",
            lambda: f"({e('int')} {self.pick('<<', '>>')} {r.randint(0, 8)})",
            lambda: f"(-{e('int')})", lambda: f"(~{e('int')})", lambda: f"abs({e('int')})",
            lambda: f"({self.small()} ** {r.randint(0, 5)})",
            lambda: f"len({e(seq)})",
            lambda: f"{self.pick('min', 'max')}({e('int')}, {e('int')})",
            lambda: f"{self.pick('min', 'max')}({e('list[int]')}, default={self.small()})",
            lambda: f"sum({e('list[int]')})",
            lambda: f"sum({self.comp('int')})",
            lambda: f"{e('list[int]')}[{self.small()}]",
            lambda: f"{e('tuple[int, str]')}[0]",
            lambda: f"[{e('list[int]')}, {e('int')}, {e('str')}][{self.pick(1, -2)}]",
            lambda: f"len([{e('dict[str, int]')}, {e('int')}][0])",
            lambda: f"{e('dict[str, int]')}.get({e('str')}, {self.small()})",
            lambda: f"{e('dict[str, int]')}[{e('str')}]",
            lambda: f"{e('str')}.{self.pick('find', 'rfind', 'count')}({e('str')})",
            lambda: f"{e('str')}.find({e('str')}, {self.small()})",
            lambda: f"int({e('str')})", lambda: f"int({e('bool')})",
            lambda: f"int({self.literal('float')})",
            lambda: f"ord({self.pick('a', 'Z', '0')!r})",
            lambda: f"({e('int | None')} or {self.small()})",
            lambda: f"{e('list[int]')}.count({self.small()})",
            lambda: f"round({self.literal('float')})",
            lambda: f"{e('list[str]')}.index({e('str')})",
            lambda: f"{self.pick('int', 'round', 'math.floor')}({e('num')})",
            lambda: f"{self.pick('sum', 'len', 'max')}({e(self.pick('bytes', 'bytearray'))})",
            lambda: f"{e(self.pick('bytes', 'bytearray'))}[{self.small()}]",
            lambda: f"{e(self.pick('bytes', 'bytearray'))}.{self.pick('count', 'find')}({self.literal('bytes')})",
            lambda: f"{self.pick('int', 'len')}({e('any')})",
            lambda: f"{e(self.pick('list[num]', 'list[any]'))}.{self.pick('count', 'index')}({e(self.pick('num', 'any'))})",
        ])()

    def x_num(self, e, d):
        return self.r.choice([
            lambda: f"({e('num')} {self.pick('+', '-', '*')} {e(self.pick('num', 'int', 'float'))})",
            lambda: f"({e(self.pick('num', 'float'))} {self.pick('//', '%', '/')} {self.pick(self.small(), e('num'))})",
            lambda: f"({e('int')} if {e('bool')} else {e('float')})",
            lambda: f"{self.pick('min', 'max')}({e('num')}, {e('num')})",
            lambda: f"{self.pick('min', 'max', 'sum')}({e('list[num]')})",
            lambda: f"sum({self.comp(self.pick('num', 'float'))})",
            lambda: f"sum({e('list[num]')}, {self.literal('num')})",
            lambda: f"{self.pick('abs', '-', '+')}({e('num')})",
            lambda: f"round({e('num')}, {self.r.randint(0, 3)})",
            lambda: f"{e('list[num]')}[{self.small()}]",
            lambda: f"{e('tuple[num, any]')}[0]",
            lambda: f"{e('dict[any, num]')}.get({e(self.pick('any', 'num', 'str'))}, {self.small()})",
            lambda: f"({e('int | None')} or {e('float')})",
        ])()

    def x_any(self, e, d):
        return self.r.choice([
            lambda: f"({e('any')} if {e('bool')} else {e(self.pick('int', 'str', 'num', 'bool'))})",
            lambda: f"{e('list[any]')}[{self.small()}]",
            lambda: f"{e('tuple[num, any]')}[1]",
            lambda: f"{e('dict[str, any]')}[{e('str')}]",
            lambda: f"{e('dict[str, any]')}.get({e('str')}, {e('any')})",
            lambda: f"({e('any')} {self.pick('+', '*')} {e(self.pick('any', 'num', 'str', 'int'))})",
            lambda: f"({e('any')} {self.pick('or', 'and')} {e('any')})",
            lambda: f"({e('maybe')} or {e('num')})",
        ])()

    def x_maybe(self, e, d):
        return self.r.choice([
            lambda: f"({e('any')} if {e('bool')} else None)",
            lambda: f"{e('dict[str, any]')}.get({e('str')})",
            lambda: f"{e('list[maybe]')}[{self.small()}]",
        ])()

    def x_str(self, e, d):
        r = self.r
        any_ = self.pick(*[t for t in TYPES if not t.startswith("set")])
        return r.choice([
            lambda: f"{self.literal('str')}.join(str({v}) for {v} in {e(self.pick('list[any]', 'list[maybe]', 'list[num]'))})"
            if (v := self.name()) else "",
            lambda: f"{self.literal('str')}.join({v} for {v} in {e(self.pick('list[any]', 'list[maybe]'))} if isinstance({v}, str))"
            if (v := self.name()) else "",
            lambda: f"{e('any')}.{self.pick('upper', 'strip')}()",
            lambda: f"({e('str')} + {e('str')})",
            lambda: self.match(e), lambda: self.match(e),
            lambda: f"re.sub({self.regex()[0]}, {self.literal('str')}, {e('str')}{self.pick('', ', count=1')})",
            lambda: f"re.sub({self.regex()[0]}, lambda {v}: '<' + {v}.group() + '>', {e('str')})" if (v := self.name()) else "",
            lambda: f"({e('str')} * {r.randint(-1, 3)})",
            lambda: f"str({e(any_)})", lambda: f"repr({e(any_)})",
            lambda: f"str([{e('list[int]')}, {e('num')}, {e('tuple[int, str]')}])",
            lambda: f"{e('str')}[{self.bound()}:{self.bound()}]",
            lambda: f"{e('str')}[::{self.pick(-1, 2, -2)}]",
            lambda: f"{e('str')}[{self.bound()}:{self.bound()}:{self.pick(-1, 2, -2, 3)}]",
            lambda: f"{e('str')}[{self.small()}]",
            lambda: f"{e('str')}.{self.pick('upper', 'lower', 'strip', 'title', 'lstrip', 'rstrip', 'swapcase', 'capitalize')}()",
            lambda: f"{e('str')}.strip({self.pick('a', ' ab', 'x')!r})",
            lambda: f"{e('str')}.replace({self.literal('str')}, {e('str')})",
            lambda: f"{self.literal('str')}.join({e('list[str]')})",
            lambda: f"{self.literal('str')}.join({self.comp('str')})",
            lambda: f"{e('list[str]')}[{self.small()}]",
            lambda: f"{e('tuple[int, str]')}[1]",
            lambda: f"{e('str')}.{self.pick('ljust', 'rjust', 'center')}({r.randint(0, 9)}{self.pick('', ', ' + repr('*'))})",
            lambda: f"{e('str')}.zfill({r.randint(0, 9)})",
            lambda: f"chr({r.randint(32, 126)})",
            lambda: f"{self.pick('hex', 'bin', 'oct')}({e('int')})",
            lambda: self.fstring(e), lambda: self.fstring(e),
            lambda: f"({self.pick('%d|%s', '%5d|%-4s', '%05d|%3s')!r} % ({e('int')}, {e('str')}))",
            lambda: f"{self.pick('{} {}', '{1}{0}', '{:>6}|{:<5}', '{0:+d}{1!r}')!r}.format({e('int')}, {e('str')})",
            lambda: f"{self.pick('min', 'max')}({e('str')}, {e('str')})",
            lambda: f"{e('dict[int, str]')}.get({self.small()}, {self.literal('str')})",
        ])()

    def fstring(self, e):
        safe = lambda t: e(t).replace("'", '"') if "'" in e(t) and '"' not in e(t) else None
        parts = []
        for _ in range(self.r.randint(1, 3)):
            ty, spec = self.pick(("int", ""), ("int", ":5"), ("int", ":<4"), ("int", ":05d"), ("int", ":,"), ("int", ":x"),
                                 ("float", ""), ("float", ":.2f"), ("float", ":8.3f"), ("float", ":.0f"), ("float", ":.1%"),
                                 ("bool", ""), ("int", ":^7"), ("int", ":+"), ("int", ":#010b"))
            name = self.known(ty)
            text = self.r.choice(name) if name else self.literal(ty)
            parts.append("{" + text + spec + "}" + self.pick("", "-", "{{", "}}"))
        return "f\"" + "".join(parts) + "\""

    def pattern(self, d=0):
        """A regular expression, mostly over the letters of WORDS."""
        r = self.r
        if d > 3 or r.random() < 0.35:
            return self.pick("a", "b", "c", ".", r"\w", r"\d", r"\s", r"\W", "[ab]", "[^a]", "[a-c1-3]", " ", ",", "é", r"\b", "^", "$", r"[^\s,]")
        p = lambda: self.pattern(d + 1)
        x = self.pick(
            lambda: p() + p(), lambda: p() + p(), lambda: f"(?:{p()}|{p()})", lambda: f"({p()})", lambda: f"(?:{p()})",
            lambda: f"(?:{p()}{p()}){self.pick('*', '+', '?', '{1,2}', '{2}', '*?', '+?', '??')}",
            lambda: f"{self.pick('a', 'b', '.', '[ab]', '[^b]', r'[0-9]', r'[^ ,]', 'é')}{self.pick('*', '+', '?', '{1,2}', '{2,}', '*?', '+?', '??')}{p()}",
            lambda: f"(?{self.pick('=', '!')}{p()})".replace("((?", "(?:(?") if d == 0 else p(), lambda: f"{p()}|{p()}" if d == 0 else p())
        return x()

    def regex(self, groups=False):
        """A pattern that CPython takes, as a literal."""
        while True:
            text = self.pattern()
            try:
                found = re.compile(text)
            except re.error:
                continue
            if groups or not found.groups:
                return "r" + repr(text).replace("\\\\", "\\"), found

    def match(self, e):
        text, found = self.regex(True)
        how = self.pick("match", "search", "fullmatch", "search")
        k = self.r.randint(0, found.groups)
        v = self.name()
        value = self.pick(f"{v}.group({k})", f"{v}.groups()", f"{v}.span({k})", f"{v}[{k}]", f"{v}.end()")
        return f"str([{value} if {v} else None for {v} in [re.{how}({text}, {e('str')})]][0])"

    def bound(self):
        return self.pick("", "0", "1", "2", "-1", "-2", "5", "-9")

    def x_bool(self, e, d):
        ty = self.pick("int", "str", "int", "float", "list[int]", "tuple[int, str]", "list[str]",
                       "list[num]", "tuple[num, any]")
        return self.r.choice([
            lambda: f"({e(ty)} {self.pick('==', '!=', '<', '<=', '>', '>=')} {e(ty)})",
            lambda: f"({e('bool')} {self.pick('and', 'or')} {e('bool')})",
            lambda: f"(not {e(self.pick(*TYPES))})",
            lambda: f"({e('int')} {self.pick('in', 'not in')} {e(self.pick('list[int]', 'set[int]', 'dict[int, str]'))})",
            lambda: f"({e('str')} {self.pick('in', 'not in')} {e(self.pick('str', 'list[str]', 'set[str]', 'dict[str, int]'))})",
            lambda: f"({e(self.pick('int | None', 'maybe'))} is {self.pick('', 'not ')}None)",
            lambda: f"isinstance({e(self.pick('any', 'maybe', 'num'))}, {self.pick('int', 'str', 'float', 'bool', '(int, float)')})",
            lambda: f"({e(self.pick('any', 'maybe'))} {self.pick('==', '!=')} {e(self.pick('any', 'num', 'str', 'maybe'))})",
            lambda: f"({e('num')} {self.pick('==', '!=', '<', '<=', '>', '>=')} {e(self.pick('num', 'int', 'float'))})",
            lambda: f"({e('any')} {self.pick('<', '>=')} {e('any')})",
            lambda: f"({e(self.pick('num', 'any', 'int', 'float'))} {self.pick('in', 'not in')} {e(self.pick('list[any]', 'set[num]', 'dict[any, num]', 'dict[num, str]', 'list[maybe]'))})",
            lambda: f"{e('str')}.{self.pick('startswith', 'endswith')}({e('str')})",
            lambda: f"{e('str')}.{self.pick('isdigit', 'isalpha', 'isalnum', 'isspace', 'isupper', 'islower')}()",
            lambda: f"({self.small()} < {e('int')} <= {e('int')})",
            lambda: f"{self.pick('any', 'all')}({self.comp('bool')})",
            lambda: f"({e('set[int]')} {self.pick('<=', '==', '<', '>=')} {e('set[int]')})",
            lambda: f"({e('dict[str, int]')} == {e('dict[str, int]')})",
            lambda: f"([{e('int')}, {e('list[str]')}] {self.pick('==', '!=', '<', '>=')} [{e('int')}, {e('list[str]')}])",
            lambda: f"bool({e(self.pick(*TYPES))})",
            lambda: f"({e('bytearray')} {self.pick('==', '!=', '<', '>=')} {e(self.pick('bytes', 'bytearray'))})",
            lambda: f"({self.pick(self.literal('bytes'), '97', '0')} in {e('bytearray')})",
        ])()

    def x_float(self, e, d):
        return self.r.choice([
            lambda: f"({e('float')} {self.pick('+', '-', '*')} {e('float')})",
            lambda: f"({e('int')} / {self.pick(self.small(), e('int'))})",
            lambda: f"float({e('int')})", lambda: f"abs({e('float')})", lambda: f"(-{e('float')})",
            lambda: f"{self.pick('min', 'max')}({e('float')}, {e('float')})",
            lambda: f"round({e('float')}, {self.r.randint(0, 4)})",
            # C libraries round the last digit in different ways, Larp exactly.
            lambda: f"round(math.{self.pick('sin', 'cos', 'atan', 'tanh', 'cbrt')}({e('float')} % 9), 9)",
            lambda: f"round(math.{self.pick('log', 'log2', 'log10', 'sqrt', 'log1p')}(abs({e('float')}) + 1), 9)",
            lambda: f"round(math.{self.pick('exp', 'asin', 'acos', 'expm1', 'sinh')}({e('float')} % 1), 9)",
            lambda: f"round(math.{self.pick('atan2', 'fmod', 'copysign', 'hypot', 'remainder')}({e('float')}, {e(self.pick('int', 'float'))}), 6)",
            lambda: f"round((abs({e('float')}) % 50) ** {self.pick('0.5', '1.5', '-0.3', '2.0', '0.1')}, 7)",
            lambda: f"float({self.pick('1.5', ' 2e3', 'x', '-0', '1_0.5', '.5', '7.')!r})",
        ])()

    def comp(self, ty):
        """The inside of a generator expression."""
        source = self.pick("pairs", "list[int]", "list[str]", "list[num]", "list[any]", "range", "str", "list[tuple[int, str]]", "items", "enumerate", "zip")
        v, w = self.name(), self.name()
        scope = {}
        if source == "range":
            text, scope[v] = f"range({self.range()})", "int"
        elif source == "str":
            text, scope[v] = self.expr("str", 3), "str"
        elif source in ("items", "enumerate", "zip", "list[tuple[int, str]]", "pairs"):
            key, value, text = {
                "items": ("str", "int", lambda: self.expr("dict[str, int]", 3) + ".items()"),
                "pairs": ("int", "int", lambda: f"{self.pick('combinations', 'permutations', 'combinations_with_replacement')}({self.expr('list[int]', 3)}[:5], 2)"),
                "enumerate": ("int", "str", lambda: f"enumerate({self.expr('list[str]', 3)})"),
                "zip": ("int", "str", lambda: f"zip({self.expr('list[int]', 3)}, {self.expr('str', 3)})"),
            }.get(source, ("int", "str", lambda: self.expr("list[tuple[int, str]]", 3)))
            text, scope[v], scope[w] = text(), key, value
            v = f"{v}, {w}"
        else:
            text, scope[v] = self.expr(source, 3), source[5:-1]
        self.scopes.append(scope)
        item = self.expr(ty, 2)
        test = f" if {self.expr('bool', 3)}" if self.r.random() < 0.4 else ""
        self.scopes.pop()
        return f"{item} for {v} in {text}{test}"

    def range(self):
        a, b = self.r.randint(-3, 6), self.r.randint(-3, 9)
        return self.pick(f"{b}", f"{a}, {b}", f"{a}, {b}, {self.pick(1, 2, 3, -1, -2)}", f"len({self.expr('list[int]', 3)})")

    def x_list(self, e, d, ty=None):
        item = ty[5:-1]
        options = [
            lambda: f"[{self.comp(item)}]",
            lambda: f"({e(ty)} + {e(ty)})",
            lambda: f"{e(ty)}[{self.bound()}:{self.bound()}]",
            lambda: f"{e(ty)}[::{self.pick(-1, 2, -2)}]",
            lambda: f"sorted({e(ty)}{self.pick('', ', reverse=True')})",
            lambda: f"list(reversed({e(ty)}))",
            lambda: f"[{e(item)}, {e(item)}]",
            lambda: f"({e(ty)} * {self.r.randint(0, 2)})",
        ]
        v = self.name()
        few = lambda: f"{e(ty)}[:{self.r.randint(0, 4)}]"
        options += [
            lambda: f"list(chain({e(ty)}, {e(ty)}))",
            lambda: f"list(islice({e(ty)}, {self.r.randint(0, 3)}, {self.pick('None', '2', '5')}))",
            lambda: f"list({self.pick('takewhile', 'dropwhile', 'filterfalse')}(lambda {v}: {v} == {v} and {e('bool')}, {e(ty)}))",
            lambda: f"[{v}[{self.pick(0, -1)}] for {v} in {self.pick('permutations', 'combinations')}({few()}, {self.r.randint(1, 3)})]",
            lambda: f"[{v}[0] for {v} in product({few()}, {few()})]",
            lambda: f"[{v} for {v}, _ in groupby({e(ty)})]",
            lambda: f"[{v} for {v}, _ in zip(cycle({e(ty)}), range(5))]",
        ]
        if ty == "list[list[int]]":
            options += [lambda: f"[list({v}) for {v} in {self.pick('permutations', 'combinations', 'combinations_with_replacement')}({e('list[int]')}[:4], {self.pick(0, 1, 2, 3, 'len(' + e('str') + ') % 4')})]",
                        lambda: f"[list({v}) for {v} in product({e('list[int]')}[:3], repeat={self.pick(1, 2, 3)})]",
                        lambda: f"[list({v}) for _, {v} in groupby(sorted({e('list[int]')}), key=lambda {v}: {v} % 3)]",
                        lambda: f"[[{v} or 0, len({v}_ or '')] for {v}, {v}_ in zip_longest({e('list[int]')}, {e('list[str]')})]"]
        if ty == "list[int]":
            options += [lambda: f"list(accumulate({e(ty)}{self.pick('', ', max', ', lambda a, b: a - b')}))",
                        lambda: f"[{v}[1] - {v}[0] for {v} in pairwise({e(ty)})]",
                        lambda: f"list(islice(count({self.small()}, {self.small()}), 4))",
                        lambda: f"list(starmap(operator.{self.pick('add', 'sub', 'mul')}, zip({e(ty)}, {e(ty)})))",
                        lambda: f"list({e(self.pick('bytes', 'bytearray'))})", lambda: f"sorted({e('bytearray')})",
                        lambda: f"[1 if {v} > {self.small()} else 0 for {v} in {e(ty)}]",
                        lambda: f"list(range({self.range()}))", lambda: f"sorted({e('set[int]')})",
                        lambda: f"list({e('dict[str, int]')}.values())", lambda: f"list(map(len, {e('list[str]')}))",
                        lambda: f"sorted({e(ty)}, key=lambda {v}: (-{v} % 3, {v}))",
                        lambda: f"[{v} for {v} in {e('list[int]')} if {v} > {self.small()}]"]
        if ty == "list[str]":
            options += [lambda: f"{e('str')}.split({self.pick('', repr(','), repr('b'), repr(' ') + ', 1')})", lambda: f"list({e('str')})",
                        lambda: f"re.findall({self.regex()[0]}, {e('str')})", lambda: f"re.split({self.regex()[0]}, {e('str')})",
                        lambda: f"list({e('dict[str, int]')})", lambda: f"list(map(str, {e('list[int]')}))",
                        lambda: f"sorted({e(ty)}, key=len)", lambda: f"{e('str')}.splitlines()",
                        lambda: f"sorted({e('set[str]')})"]
        if ty == "list[num]":
            options += [lambda: f"({e('list[int]')} + {e(ty)})", lambda: f"sorted({e('set[num]')})",
                        lambda: f"([{self.small()}] * {self.r.randint(0, 3)} + [{self.literal('float')}])"]
        if ty == "list[any]":
            options += [lambda: f"[{v} for {v} in {e('list[maybe]')} if {v} is not None]", lambda: f"list({e('dict[any, num]')})",
                        lambda: f"[{self.literal('str')}, {self.small()}, {self.literal('float')}]"]
        if ty == "list[tuple[int, str]]":
            options += [lambda: f"list(enumerate({e('list[str]')}))", lambda: f"list(zip({e('list[int]')}, {e('list[str]')}))",
                        lambda: f"sorted({e(ty)}, key=lambda {v}: {v}[{self.pick(0, 1, -1)}])",
                        lambda: f"list({e('dict[int, str]')}.items())"]
        return self.r.choice(options)()

    def x_bytes(self, e, d):
        return self.r.choice([
            lambda: f"({e('bytes')} + {e(self.pick('bytes', 'bytearray'))})",
            lambda: f"bytes({e(self.pick('bytearray', 'list[int]', 'bytes'))})",
            lambda: f"bytes({self.r.randint(-1, 4)})",
            lambda: f"{e('bytes')}[{self.bound()}:{self.bound()}]",
            lambda: f"{e('str')}.encode()",
        ])()

    def x_bytearray(self, e, d):
        return self.r.choice([
            lambda: f"({e('bytearray')} + {e(self.pick('bytes', 'bytearray'))})",
            lambda: f"bytearray({e(self.pick('bytearray', 'list[int]', 'bytes'))})",
            lambda: f"bytearray({self.r.randint(-1, 9)})",
            lambda: f"({e('bytearray')} * {self.r.randint(0, 3)})",
            lambda: f"{e('bytearray')}[{self.bound()}:{self.bound()}{self.pick('', ':2', ':-1')}]",
        ])()

    def x_dict(self, e, d, ty=None):
        key, value = PAIRS[ty]
        v, w = self.name(), self.name()
        return self.r.choice([
            lambda: f"{{{e(key)}: {e(value)}, {e(key)}: {e(value)}}}",
            lambda: f"dict({e(ty)})", lambda: f"{e(ty)}.copy()",
            lambda: f"{{{v}: {w} for {v}, {w} in {e(ty)}.items()}}",
            lambda: f"dict(sorted({e(ty)}.items()))",
        ])()

    def x_set(self, e, d, ty=None):
        return self.r.choice([
            lambda: f"set({e('list' + ty[3:])})", lambda: f"({e(ty)} {self.pick('|', '&', '-', '^')} {e(ty)})",
            lambda: f"{{{self.comp(ty[4:-1])}}}", lambda: f"{{{e(ty[4:-1])}}}",
        ])()

    def x_pair(self, e, d):
        return f"({e('num')}, {e('any')})"

    def x_tuple(self, e, d):
        return f"({e('int')}, {e('str')})"

    def x_opt(self, e, d):
        return self.pick(f"({e('int')} if {e('bool')} else None)", f"{e('dict[str, int]')}.get({e('str')})", "None")

    # Statements.
    def line(self, text):
        self.out.append("    " * self.depth + text)

    def show(self, ty, text):
        return f"sorted({text})" if ty.startswith("set[") else text

    def block(self, n, scope=None):
        self.depth += 1
        self.scopes.append(scope or {})
        for _ in range(n):
            self.statement()
        self.scopes.pop()
        self.depth -= 1

    def statement(self):
        r = self.r
        kind = r.random()
        size = r.randint(1, 3) if self.depth < 3 else 1
        if kind < 0.3 or self.depth > 3:
            ty = r.choice(TYPES)
            names = self.known(ty)
            if names and r.random() < 0.4:
                return self.line(f"{r.choice(names)} = {self.expr(ty)}")
            text = self.expr(ty)
            n = self.name()
            self.line(f"{n}: {note(ty)} = {text}" if r.random() < 0.2 else f"{n} = {text}")
            self.scopes[-1][n] = ty
        elif kind < 0.5:
            types = [r.choice(TYPES) for _ in range(r.randint(1, 3))]
            end = self.pick("", "", "", ", sep='-'", ", end='|'")
            self.line(f"print({', '.join(self.show(t, self.expr(t)) for t in types)}{end})")
        elif kind < 0.62:
            self.change()
        elif kind < 0.74:
            self.line(f"if {self.expr('bool')}:")
            self.block(size)
            if r.random() < 0.3:
                self.line(f"elif {self.expr('bool')}:")
                self.block(1)
            if r.random() < 0.5:
                self.line("else:")
                self.block(size)
        elif kind < 0.86 and self.loops < 2:
            self.loops += 1
            v = self.name()
            source = self.pick("range", "list[int]", "list[str]", "str", "dict[str, int]")
            text = f"range({self.range()})" if source == "range" else self.expr(source)
            ty = {"range": "int", "list[int]": "int"}.get(source, "str")
            self.line(f"for {v} in {text if source in ('range', 'str') else f'list({text})'}:")
            self.block(size, {v: ty})
            if r.random() < 0.3:
                self.depth += 1
                self.line(f"if {self.expr('bool')}: {self.pick('break', 'continue')}")
                self.depth -= 1
            self.loops -= 1
        elif kind < 0.9 and self.loops < 2:
            self.loops += 1
            v = self.name()
            self.line(f"{v} = {r.randint(1, 4)}")
            self.line(f"while {v}:")
            self.depth += 1
            self.line(f"{v} -= 1")
            self.depth -= 1
            self.block(size)
            self.loops -= 1
        elif kind < 0.97:
            self.line("try:")
            self.block(size)
            what = self.pick("Exception", "ValueError", "(IndexError, KeyError)", "ZeroDivisionError", "LookupError")
            self.line(f"except {what}:")
            self.block(1)
            if r.random() < 0.2:
                self.line("finally:")
                self.block(1)
        else:
            self.line(self.pick("raise ValueError('no')", "assert " + self.expr("bool"), "pass"))

    def change(self):
        """Change an object that has a name."""
        r = self.r
        e = lambda t: self.expr(t, 2)
        ty = r.choice(["list[int]", "list[str]", "dict[str, int]", "set[int]", "int", "str", "dict[str, list[int]]", "float", "list[list[int]]",
                       "num", "num", "any", "list[num]", "list[any]", "set[num]", "dict[any, num]", "dict[str, any]",
                       "bytearray", "bytearray", "bytes"])
        names = self.known(ty)
        if not names:
            return self.line("pass")
        n = r.choice(names)
        if ty == "int":
            return self.line(f"{n} {self.pick('+=', '-=', '*=', '^=', '//=', '%=')} {e('int')}")
        if ty == "float":
            return self.line(f"{n} {self.pick('+=', '-=', '*=')} {e('float')}")
        if ty == "str":
            return self.line(f"{n} += {e('str')}")
        if ty == "bytes":
            return self.line(f"{n} += {e('bytes')}")
        if ty == "bytearray":
            source = e(self.pick("bytes", "bytearray", "list[int]"))
            text = e(self.pick("bytes", "bytearray"))
            byte = self.pick("0", "7", "255", "256", e("int"))
            return self.line(self.pick(
                f"{n}[{self.small()}] = {byte}", f"{n}[{self.small()}] = {byte}", f"{n}.append({byte})",
                f"{n}.insert({self.small()}, {byte})", f"{n}.extend({source})", f"{n} += {text}", f"{n}.pop()",
                f"{n}.pop({self.small()})", f"{n}.reverse()", f"{n}[{self.bound()}:{self.bound()}] = {text}",
                f"{n}[::2] = bytes(len({n}[::2]))", f"{n}[1::2] = b'\\x01' * len({n}[1::2])", f"{n}[::3] = {text}",
                f"{n}[0] ^= 1", f"del {n}[{self.small()}]", f"{n}.remove({byte})", f"{n}.clear()"))
        if ty == "num":
            return self.line(f"{n} {self.pick('+=', '-=', '*=', '/=', '//=', '%=')} {e(self.pick('num', 'int', 'float'))}")
        if ty == "any":
            return self.line(f"{n} = {e(self.pick('any', 'int', 'str', 'float'))}")
        if ty == "set[num]":
            return self.line(self.pick(f"{n}.add({e('num')})", f"{n}.discard({e('num')})", f"{n}.update({e('list[int]')})"))
        if ty in ("dict[any, num]", "dict[str, any]"):
            key, value = PAIRS[ty]
            return self.line(self.pick(f"{n}[{e(key)}] = {e(value)}", f"{n}.pop({e(key)}, None)", f"{n}[{e(key)}] += {e('num')}"))
        if ty == "set[int]":
            return self.line(self.pick(f"{n}.add({e('int')})", f"{n}.discard({e('int')})", f"{n}.update({e('list[int]')})", f"{n} |= {e(ty)}"))
        if ty == "dict[str, int]":
            return self.line(self.pick(f"{n}[{e('str')}] = {e('int')}", f"{n}.pop({e('str')}, None)", f"del {n}[{e('str')}]",
                                       f"{n}.update({e(ty)})", f"{n}[{e('str')}] += 1", f"{n}.setdefault({e('str')}, 4)"))
        if ty == "dict[str, list[int]]":
            return self.line(self.pick(f"{n}.setdefault({e('str')}, []).append({e('int')})", f"{n}[{e('str')}] = {e('list[int]')}"))
        item = ty[5:-1]
        if ty == "list[int]" and r.random() < 0.3:
            return self.line(self.pick(
                f"{n}[{self.small()}] = {self.pick(0, 1, 255)}", f"{n}.append(1)", f"{n}[::2] = [1] * len({n}[::2])",
                f"{n}[{self.small()}] = {n}[{self.small()}]", f"{n}[1:3] = [0, 0]", f"{n} += [0] * 3"))
        self.line(self.pick(
            f"{n}.append({e(item)})", f"{n}.append({e(item)})", f"{n}.insert({self.small()}, {e(item)})", f"{n}.pop()",
            f"{n}.pop({self.small()})", f"{n}[{self.small()}] = {e(item)}", f"{n}.extend({e(ty)})", f"{n} += {e(ty)}",
            f"{n}.sort({self.pick('', 'reverse=True')})", f"{n}.reverse()", f"{n}[{self.bound()}:{self.bound()}] = {e(ty)}",
            f"del {n}[{self.small()}]", f"{n}.remove({e(item)})", f"{n}.clear()"))

    def function(self):
        name = f"f{len(self.functions)}"
        params = [self.r.choice(TYPES) for _ in range(self.r.randint(0, 3))]
        ret = self.r.choice(TYPES)
        names = [self.name() for _ in params]
        typed = self.r.random() < 0.3
        self.line(f"def {name}({', '.join(f'{n}: {note(t)}' if typed else n for n, t in zip(names, params))}):")
        outer, self.scopes = self.scopes, [dict(zip(names, params))]
        self.depth += 1
        for _ in range(self.r.randint(0, 3)):
            self.statement()
        self.line(f"return {self.expr(ret)}")
        self.depth -= 1
        self.scopes = outer
        self.functions.append((name, params, ret))

    def program(self):
        if self.r.random() < .3:
            # A limit above 64 bits switches to integers of 128 bits.
            self.line("LIMIT = 2 ** 63")
            self.line("print(len('ab') < LIMIT)")
        self.out += MIXED.split("\n")
        for _ in range(self.r.randint(0, 3)):
            self.function()
        for _ in range(self.r.randint(3, 9)):
            self.statement()
        for ty in TYPES:
            for n in self.known(ty)[:3]:
                self.line(f"print({self.show(ty, n)})")
        return "\n".join(self.out) + "\n"


PAIRS = {"dict[str, int]": ("str", "int"), "dict[int, str]": ("int", "str"),
         "dict[num, str]": ("num", "str"), "dict[any, num]": ("any", "num"), "dict[str, any]": ("str", "any"),
         "dict[str, list[int]]": ("str", "list[int]"), "dict[tuple[int, str], int]": ("tuple[int, str]", "int")}
KEYS = {"int": "int", "str": "str", "bool": "bool", "float": "float", "tuple[int, str]": "tuple", "int | None": "opt",
        "num": "num", "any": "any", "maybe": "maybe", "tuple[num, any]": "pair",
        "bytes": "bytes", "bytearray": "bytearray"}
for _t in TYPES:
    if _t not in KEYS:
        _kind = _t.split("[")[0]
        KEYS[_t] = f"{_kind}_{len(KEYS)}"
        setattr(Gen, "x_" + KEYS[_t], lambda self, e, d, _t=_t, _k=_kind: getattr(self, "x_" + _k)(e, d, _t))


def python(src):
    """What CPython prints, and whether it ends with an error."""
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            exec(compile(src, "p", "exec"), {"__name__": "__main__"})
        error = None
    except BaseException as e:
        error = type(e).__name__
    return out.getvalue(), error


def check(src, want, error, backends):
    if len(want) > 1 << 20:
        return "skip", src
    with tempfile.TemporaryDirectory() as tmp:
        file = pathlib.Path(tmp) / "p.larp"
        file.write_text(src, encoding="utf-8", newline="\n")
        for b in backends:
            cmd = [LARP, "eval", file] if b == "eval" else [LARP, "run", "--backend", "fast", file]
            try:
                got = subprocess.run(cmd, input=b"", capture_output=True, timeout=20)
            except subprocess.TimeoutExpired:
                return f"{b}: timeout", src
            out, err = got.stdout.decode(errors="replace"), got.stderr.decode(errors="replace").strip()
            if got.returncode == 1 and re.search(r"  E_\w+  ", err):
                return f"reject {err.splitlines()[0].split('  ', 1)[-1]}", src
            # A number above 64 bits stops Larp.
            if "R_OVERFLOW" in err or "R_MEMORY" in err:
                if not want.startswith(out):
                    return f"{b}: output before overflow differs", src
                return "wide", src
            if out != want or (got.returncode != 0) != (error is not None):
                line = next((i for i, (x, y) in enumerate(zip(out.split("\n"), want.split("\n"))) if x != y), -1)
                pair = (out.split("\n")[line], want.split("\n")[line])
                return f"{b}: line {line + 1} {pair} status {got.returncode} {err} want {error}", src
    return "ok", src


def results(pool, a):
    """Python runs in this thread, because it prints to the shared stdout."""
    for first in range(a.seed, a.seed + a.count, 64):
        some = []
        for seed in range(first, min(first + 64, a.seed + a.count)):
            src = Gen(seed).program()
            some.append((seed, pool.submit(check, src, *python(src), a.backend)))
        for seed, job in some:
            yield seed, job.result()[0]


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--count", type=int, default=500)
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--backend", nargs="+", default=["eval", "fast"], choices=["eval", "fast"])
    p.add_argument("--show", action="store_true", help="print the program of --seed")
    a = p.parse_args()
    warnings.simplefilter("ignore")
    if a.show:
        print(Gen(a.seed).program())
        return
    tally = {}
    bad = 0
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        for seed, result in results(pool, a):
            kind = result.split(" ")[0] if result.startswith("reject") else result
            if kind in ("ok", "wide", "skip", "reject"):
                tally[kind] = tally.get(kind, 0) + 1
                if kind != "reject":
                    continue
            else:
                bad += 1
            print(f"{seed}: {result[:400]}")
    print(f"{tally}, {bad} differ")
    sys.exit(bad > 0)


if __name__ == "__main__":
    main()
