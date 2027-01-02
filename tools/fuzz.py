"""Random typed Larp programs, compared with the independent model in reference.py.

    python tools/fuzz.py --backend eval --count 300
    python tools/fuzz.py --backend eval fast --count 20000 --seed 7

Backends: eval (in the compiler), fast (generated code), native (with all
instructions of this CPU), auto (may store a known result), linux and wasm.
The model never sees compiler output.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import random
import re
import subprocess as sp
import tempfile
import threading
import time

from reference import INTS, Unsupported, limits, run

ROOT = Path(__file__).resolve().parents[1]
FLOATS = ("f32", "f64")
NUMBERS = (*INTS, *FLOATS)
# Declared in every program, so any function can return a parse result.
RESULTS = "".join(f"(result R_{t} {t})" for t in NUMBERS)
TEXTS = ["0", "7", "-7", "255", "256", "-128", "-129", "65535", "4294967296", "18446744073709551615", "00012",
         "18446744073709551616", "-9223372036854775808", "1.5", "-0.0", "1e3", "2.5E-3", "1e400", "0.1", "16777217",
         "1.000000059604644775390625000001", "x", "", "-", "1.", ".5", "1e", "+1", "1 ", "nan", "3.4028236e38"]
FLAGS = {"linux": ["--target", "linux-x64"], "wasm": ["--target", "wasm32-wasi"],
         "fast": ["--backend", "fast"], "auto": [], "native": ["--backend", "fast", "--native"]}


class Generator:
    def __init__(self, seed, floats=True, traps=0.02):
        self.r = random.Random(seed)
        self.floats, self.traps, self.serial = floats, traps, 0
        self.fns, self.bufs, self.scope, self.depth, self.streaming = [], [], [], 0, False
        self.loops, self.ret, self.roots, self.dicts = 0, None, {}, []
        self.cycle, self.left = [], None
        self.lists, self.structs, self.enums = [], {}, {}
        # T is any type in a generic function and N any integer.
        self.letters = ()
        # Functions for threads, and those that threads cannot call.
        self.parts, self.loud = [], set()

    def name(self, prefix):
        self.serial += 1 + (f"{prefix}{self.serial + 1}" in FLOATS)
        return f"{prefix}{self.serial}"

    def type(self, boolean=True):
        pool = list(INTS) + ["u64"] * 5 + ["i64"] * 2
        if self.floats:
            pool += ["f64", "f64", "f32"]
        if boolean:
            pool += ["bool", "bool"]
        return self.r.choice(pool)

    def stored(self):
        """A type for elements and fields."""
        if self.letters and self.r.random() < .4:
            return self.r.choice(self.letters)
        named = [*self.structs, *self.enums]
        return self.r.choice(named) if named and self.r.random() < .3 else self.type()

    def records(self):
        """Declare a few named types. Later ones can contain earlier ones."""
        r, text = self.r, []
        for _ in range(r.randrange(4)):
            if r.random() < .3:
                name = self.name("E")
                self.enums[name] = [f"q{i}" for i in range(r.randint(1, 5))]
                text.append(f"(enum {name} {' '.join(self.enums[name])})")
            else:
                name = self.name("S")
                fields = [(f"m{i}", self.stored()) for i in range(r.randint(1, 5))]
                self.structs[name] = fields
                text.append(f"(struct {name} {' '.join(f'({f} {t})' for f, t in fields)})")
        return " ".join(text)

    def named(self, t, d, known=False):
        """A value of a named type."""
        r, names = self.r, self.variables(t)
        if names and r.random() < .5:
            return r.choice(names)
        found = [x for x, u in self.fields() if u == t]
        if found and r.random() < .4:
            return r.choice(found)
        if t in self.enums:
            tag = r.choice(self.enums[t])
            return tag if known and r.random() < .8 else f"(variant {t} {tag})"
        lists = [n for n, u, _ in self.lists if u == t]
        if lists and d > 0 and r.random() < .5:
            xs = r.choice(lists)
            return f"(if (> (len {xs}) 0) (get {xs} (% {self.expr('u64', d - 1, True)} (len {xs}))) {self.fresh(t, d)})"
        return self.fresh(t, d)

    def generic(self, t, d, known):
        """A value of a type that only the caller knows."""
        r, names = self.r, self.variables(t)
        if d > 0:
            pick = r.random()
            views = [b for b in self.bufs if b[1] == t and b[2]]
            if pick < .15:
                return f"(if {self.expr('bool', d - 1, True)} {self.expr(t, d - 1, known)} {self.expr(t, d - 1, True)})"
            if pick < .3 and views:
                b = r.choice(views)
                return f"(get {b[0]} {self.index(b[2])})"
            if pick < .6 and t == "N":
                op = r.choice(["+", "-", "*", "&", "|", "^", "min", "max"])
                return f"({op} {self.expr(t, d - 1, known)} {self.expr(t, d - 1, True)})"
            if pick < .7:
                return self.invoke(t, d, lambda f: f[2] == t) or r.choice(names)
        if t == "N" and r.random() < .2:
            return f"(N {r.choice([r.randrange(128), self.variables('u64')[0] if self.variables('u64') else 7])})"
        return r.choice(names)

    def fresh(self, t, d):
        return f"(new {t} {' '.join(self.expr(u, max(d - 1, 0), True) for _, u in self.structs[t])})"

    def inside(self, place, t):
        """Every field inside a struct at a place, with its type."""
        for f, u in self.structs.get(t, []):
            inner = f"{place[:-1]} {f})" if place[:5] == "(get " and self.r.random() < .6 else f"(field {place} {f})"
            yield inner, u
            yield from self.inside(inner, u)

    def fields(self, mutable=False):
        return [x for n, kind, t in self.scope if kind == "var" or not mutable for x in self.inside(n, t)]

    def raw(self, t):
        r = self.r
        if t in FLOATS:
            return r.choice(["0.0", "-0.0", "1.0", "0.5", "-2.25", "3.0e3", "1e-3", "0.1", "7.0", "1.5e10",
                             "123456.789", "-0.3333333333333333"])
        low, high = limits(t)
        v = r.choice([0, 1, 2, 3, 7, 10, low, high, high - 1, max(low, -1), r.randint(low, high), r.randint(0, 100)])
        if r.random() < .08 and v >= 0:
            return hex(v)
        if 32 <= v < 127 and v not in (39, 92) and r.random() < .3:
            return f"'{chr(v)}'"
        return str(v)

    def literal(self, t, known):
        if t == "bool":
            return self.r.choice(["true", "false"])
        raw = self.raw(t)
        natural = "f64" if t in FLOATS else "i64" if raw[0] == "-" else "u8" if raw[0] == "'" else "u64"
        return raw if known or natural == t else f"({t} {raw})"

    def variables(self, t, mutable=False):
        return [n for n, kind, u in self.scope if u == t and (kind == "var" or not mutable)]

    def index(self, n):
        r = self.r
        if r.random() < .4:
            return str(r.randrange(n))
        if r.random() < self.traps:
            # A bare out-of-range literal is rejected before the runtime check.
            i = self.expr("u64", 1, True)
            return f"(u64 {i})" if i[0].isdigit() else i
        return f"(% {self.expr('u64', 1, True)} {n})"

    def view(self, t, write=False):
        """A buffer operand and a length that all indices below it must respect."""
        found = [b for b in self.bufs if b[1] == t and (b[3] or not write)]
        if not found:
            return None
        name, _, n, _ = self.r.choice(found)
        if n and self.r.random() < .25:
            a = self.r.randint(0, n)
            z = self.r.randint(a, n)
            return f"(slice {name} {a} {z})", z - a
        return name, n

    def piece(self, binding=None):
        """A word or part of a text, often of another part."""
        r, b = self.r, self.view("u8")
        if r.random() < .2:
            one, fixed = self.piece(binding), json.dumps(r.choice(TEXTS))
            pair = r.sample([one, fixed], 2)
            return r.choice([f"(if {self.expr('bool', 1, True)} {' '.join(pair)})",
                             f"(cond ({self.expr('bool', 1, True)} {pair[0]}) (else {pair[1]}))",
                             f"(match {self.expr('u64', 1, False)} ((1 2) {pair[0]}) (else {pair[1]}))"])
        if b and r.random() < .6:
            text = b[0]
            if binding:
                self.roots[binding] = self.root(text)
        else:
            text = json.dumps(r.choice(["a b  c", " x\ty\n", "1,2,,3,", ",", "", "7 8", *TEXTS]))
        if r.random() < .2:
            text = f"(part {text} ' ' {r.randrange(3)})"
        i = self.expr("u64", 1, True) if r.random() < .2 else str(r.randrange(5))
        mark = r.choice(["','", "','", "' '", self.expr("u8", 1, True)])
        return f"(word {text} {i})" if r.random() < .5 else f"(part {text} {mark} {i})"

    def key(self):
        r, b = self.r, self.view("u8")
        pick = r.random()
        if pick < .25:
            return json.dumps(r.choice(TEXTS))
        if pick < .35:
            return self.piece()
        if pick < .45 and b:
            return b[0]
        if pick < .55:
            return self.expr(r.choice(list(INTS)), 1, False)
        return f"(% {self.expr('u64', 1, False)} 30)"

    def gone(self):
        """A form that control never leaves normally."""
        r = self.r
        if self.ret and r.random() < .6:
            stop = f"(return {self.expr(self.ret, 1, True)})"
        else:
            stop = f"(exit {r.randrange(9)})"
        return r.choice([stop, stop, f"(do (print 1) {stop})", f"(while true {stop})", "(assert false)"])

    def split(self, a, b):
        """Choose between two forms."""
        test = self.expr("bool", 1, True)
        return self.r.choice([f"(if {test} {a} {b})", f"(cond ({test} {a}) (else {b}))"])

    def expr(self, t, d, known):
        if d > 1 and self.r.random() < self.traps:
            a, b = self.gone(), self.expr(t, d - 1, known)
            return self.split(a, b) if self.r.random() < .5 else self.split(b, a)
        return self.value(t, d, known)

    def value(self, t, d, known):
        r = self.r
        if t in ("T", "N"):
            return self.generic(t, d, known)
        if t in self.structs or t in self.enums:
            if d > 0 and r.random() < .15:
                return self.match(t, d, known)
            return self.named(t, d, known)
        if d <= 0 or r.random() < .12:
            names = self.variables(t)
            return r.choice(names) if names and r.random() < .7 else self.literal(t, known)
        kinds = ["op"] * 6 + ["if", "cast", "call", "get", "do", "many", "cond", "match"]
        kinds += ["field", "field"] * bool(self.structs) + ["element"] * 2 * bool(self.lists)
        if t != "bool" and r.random() < .15:
            kinds = ["parse"]
        if t == "u64":
            kinds += ["bits", "reduce", "len", "count"] + ["find", "find"] * bool(self.dicts)
        kind = r.choice(kinds)
        if kind == "field":
            found = [x for x, u in self.fields() if u == t]
            if found:
                return r.choice(found)
        if kind == "element":
            found = [x[0] for x in self.lists if x[1] == t]
            if found:
                xs, other = r.choice(found), self.expr(t, d - 1, known)
                pick = r.choice([f"(get {xs} (% {self.expr('u64', d - 1, True)} (len {xs})))", f"(pop {xs})"])
                return f"(if (== (len {xs}) 0) (do {other}) {pick})"
        if kind == "match":
            return self.match(t, d, known)
        if kind == "if":
            return f"(if {self.expr('bool', d - 1, True)} {self.expr(t, d - 1, known)} {self.expr(t, d - 1, True)})"
        if t == "bool" and r.random() < .08:
            return f"(text_{r.choice(['lt', 'lt', 'eq'])} {self.piece()} {self.piece()})"
        if kind == "parse":
            text = r.choice(TEXTS)
            if r.random() < self.traps * 4:
                return f"(parse {t} {json.dumps(text)})"
            v = self.name("r")
            return f"(do (let {v} (parse R_{t} {json.dumps(text)})) (if (is_ok {v}) (unwrap {v}) {self.expr(t, 1, True)}))"
        if kind == "cond":
            rows = [f"({self.expr('bool', d - 1, True)} {self.expr(t, d - 1, known)})"]
            rows += [f"({self.expr('bool', d - 1, True)} {self.expr(t, d - 1, True)})" for _ in range(r.randrange(3))]
            return f"(cond {' '.join(rows)} (else {self.expr(t, d - 1, True)}))"
        if kind == "many":
            ops = ["and", "or"] if t == "bool" else ["+", "-", "*", "min", "max"] + ["&", "|", "^"] * (t in INTS)
            first = self.expr(t, d - 1, known)
            rest = [self.expr(t, d - 1, True) for _ in range(r.randrange(2, 4))]
            return f"({r.choice(ops)} {first} {' '.join(rest)})"
        if kind == "call":
            text = self.invoke(t, d, lambda f: f[2] == t or f[2] == "T" or f[2] == "N" and t in INTS)
            if text:
                return text
        if kind == "get":
            b = self.view(t)
            if b and b[1]:
                return f"(get {b[0]} {self.index(b[1])})"
        if kind == "do" and self.depth < 3:
            v, u = self.name("t"), self.type()
            init = self.expr(u, d - 1, False)
            self.scope.append((v, "let", u))
            self.depth += 1
            last = self.expr(t, d - 1, known)
            self.depth -= 1
            self.scope.pop()
            return f"(do (let {v} {init}) {last})"
        if kind == "find":
            table, cap = r.choice(self.dicts)
            pick = r.random()
            if pick < .3:
                return f"(len {table})"
            return f"({'slot' if cap == 400 and pick < .6 else 'find'} {table} {self.key()})"
        if kind == "bits":
            return f"({r.choice(['popcnt', 'clz', 'ctz'])} {self.expr(r.choice(list(INTS)), d - 1, False)})"
        if kind == "len":
            b = self.view(self.type())
            if b:
                return f"(len {b[0]})"
        if kind == "count":
            u = self.type()
            b = self.view(u)
            if b:
                if r.random() < .6:
                    return f"({r.choice(['count_eq', 'find_eq'])} {b[0]} {self.expr(u, 1, True)})"
                return f"(count {self.bound(u)} {b[0]} {self.scoped('bool', d - 1)})"
        if kind == "reduce" and self.loops < 2:
            op, body = r.choice([("sum", "u64"), ("count", "bool"), ("sum", "u8")])
            lo = r.randrange(5)
            self.loops += 1
            i = self.bound("u64")
            text = f"({op} {i} {lo} {lo + r.randrange(9)} {self.scoped(body, d - 1, False)})"
            self.loops -= 1
            return text
        if kind == "cast" or t == "bool" and kind == "op":
            if t == "bool":
                pick = r.random()
                if pick < .55:
                    u = self.type()
                    op = r.choice(["==", "!="] if u == "bool" else ["==", "!=", "<", "<=", ">", ">="])
                    return f"({op} {self.expr(u, d - 1, False)} {self.expr(u, d - 1, True)})"
                if pick < .8:
                    return f"({r.choice(['and', 'or'])} {self.expr('bool', d - 1, True)} {self.expr('bool', d - 1, True)})"
                if pick < .9:
                    return f"(not {self.expr('bool', d - 1, True)})"
            u = self.type()
            if u in FLOATS and t in INTS and r.random() > self.traps:
                u = "u16"
            if u == "f64" and t == "f32":
                return f"(f32 {self.expr('u32', d - 1, False)})"
            return f"({t} {self.expr(u, d - 1, False)})"
        if t in FLOATS:
            if r.random() < .15:
                return f"({r.choice(['neg', '-', 'abs', 'sqrt'])} {self.expr(t, d - 1, known)})"
            return f"({r.choice(['+', '-', '*', '/', 'min', 'max'])} {self.expr(t, d - 1, known)} {self.expr(t, d - 1, True)})"
        if t == "bool":
            return self.literal(t, known)
        if r.random() < .1:
            ops = ["neg", "bitnot", "-"] + ["abs"] * INTS[t][0]
            return f"({r.choice(ops)} {self.expr(t, d - 1, known)})"
        op = r.choice(["+", "-", "*", "+", "-", "*", "&", "|", "^", "min", "max", "/", "%", "<<", ">>",
                       *["+!", "-!", "*!"] * (r.random() < 4 * self.traps)])
        a = self.expr(t, d - 1, known)
        bits = INTS[t][1]
        if op in ("/", "%") and r.random() > self.traps:
            b = str(r.randint(1, min(limits(t)[1], 1000)))
        elif op in ("<<", ">>") and r.random() > self.traps:
            b = str(r.randrange(bits))
        else:
            b = self.expr(t, d - 1, True)
        return f"({op} {a} {b})"

    def match(self, t, d, known):
        """Choose by a variant, a number or a bool."""
        r = self.r
        u = r.choice([*self.enums] * 3 + ["u8", "i32", "u64", "bool"])
        value = self.expr(u, d - 1, False)
        pool = self.enums[u] if u in self.enums else ["true", "false"] if u == "bool" else \
            ["0", "1", "2", "3", "7", *(["'a'", "' '"] if u == "u8" else ["100"])]
        pool, rows = r.sample(pool, len(pool)), []
        complete = len(pool) < 6 and u not in INTS and r.random() < .6
        while pool and (complete or len(rows) < 3):
            n = r.randint(1, 2) if len(rows) < 4 else len(pool)
            case, pool = pool[:n], pool[n:]
            head = case[0] if len(case) == 1 and r.random() < .9 else f"({' '.join(case)})"
            rows.append(f"({head} {self.expr(t, d - 1, known)})")
            known = True
        if not complete:
            rows.append(f"(else {self.expr(t, d - 1, known)})")
        return f"(match {value} {' '.join(rows)})"

    def order(self, x, y, t):
        """A condition that puts x before y."""
        r, inner = self.r, [("", u) for u in [t] if u in NUMBERS]
        if t in self.structs:
            inner = [(f, u) for f, u in self.structs[t] if u in NUMBERS]
        if not inner:
            return self.expr("bool", 2, True)
        f, _ = r.choice(inner)
        a, b = (f"(field {v} {f})" if f else v for v in (x, y))
        return f"({r.choice('<<>')} {a} {b})"

    def invoke(self, t, d, fits):
        """A call of some function with that result, if the arguments exist."""
        r = self.r
        found, again = list(filter(fits, self.fns)), list(filter(fits, self.cycle))
        if again and r.random() < .6:
            found = again
        if not found:
            return None
        name, params, ret = r.choice(found)
        binds = {"T": self.stored(), "N": r.choice([*INTS, *(["N"] * ("N" in self.letters))])}
        if ret in binds:
            binds[ret] = t
        args, loans, sure = [], [], set()
        for u, mode in params:
            # Only the first value for a letter has to show its type.
            letter, u = u, binds.get(u, u)
            if mode == "n":
                # A cycle ends after few rounds, or at the limit.
                less = f"(- {self.left} 1)" if r.random() > self.traps / 4 else self.left
                args.append(less if found is again else str(r.randrange(4)))
            elif mode:
                if mode in ("list", "dict"):
                    pool = self.dicts if mode == "dict" else [x for x in self.lists if x[1] == u]
                    b = r.choice(pool) if pool else None
                else:
                    b = self.view(u, mode == "rw")
                root = b and self.root(b[0])
                if not b or any(x == root and "ro" not in (mode, m) or x == root and mode != m for x, m in loans):
                    return None
                loans.append((root, mode))
                args.append(b[0])
                sure.add(letter)
            else:
                args.append(self.expr(u, d - 1, letter not in binds or letter in sure))
                if args[-1][0] not in "-'0123456789":
                    sure.add(letter)
        return f"({name}{''.join(' ' + a for a in args)})"

    def bound(self, t):
        self.pending = (self.name("i"), "let", t)
        return self.pending[0]

    def scoped(self, t, d, known=True):
        self.scope.append(self.pending)
        self.loops += 1
        text = self.expr(t, d, known)
        self.loops -= 1
        self.scope.pop()
        return text

    def grow(self, xs, t):
        """Change the length or an element of a list."""
        r = self.r
        pick = r.random()
        if pick < .4:
            v = self.name("v")
            text = f"(push {xs} {self.expr(t, 2, True)})"
            if r.random() < .5:
                return text
            self.scope.append((v, "let", "u64"))
            return f"(let {v} {text})"
        if pick < .5:
            return f"(if (> (len {xs}) 0) (pop {xs}))" if r.random() > self.traps else f"(pop {xs})"
        if pick < .6:
            place, size = f"(get {xs} (% {self.expr('u64', 1, True)} (len {xs})))", r.randint(1, 9)
            inner = [x for x in self.inside(place, t) if x[1] in INTS] or [(place, t)]
            place, u = r.choice(inner)
            change = f"(+= {place} {self.expr(u, 1, True)})" if u in INTS else f"(set {place} {self.expr(u, 1, True)})"
            return f"(if (== (len {xs}) 0) (resize {xs} {size})) {change}"
        if pick < .65:
            return f"({r.choice(['clear', 'release'])} {xs})"
        if pick < .75:
            return f"(resize {xs} {r.choice([0, 1, 5, 20, 100, self.expr('u8', 1, False).join(['(u64 ', ')'])])})"
        if pick < .85:
            v = self.name("v")
            self.bufs.append((v, t, 0, True))
            self.roots[v] = xs
            return f"(let {v} (slice {xs} (/ (len {xs}) {r.randint(2, 5)}) (len {xs})))"
        items = []
        for _ in range(r.randint(1, 3)):
            b = self.view(t)
            if b and self.root(b[0]) != xs:
                items.append(b[0])
            elif t == "u8":
                items.append(r.choice([json.dumps(r.choice(TEXTS)), self.expr(self.type(), 2, False),
                                       f"(fixed {self.expr('f64', 1, True)} {r.randrange(18)})"]))
        if items:
            return f"(append {xs} {' '.join(items)})"
        return f"(print (len {xs}))"

    def silent(self, text):
        called = set(re.findall(r"\((\w+)", text))
        return not called & {"print", "eprint", "write", "exit", "arg", "arg_count", "parallel", "parallel_sum",
                             *self.loud}

    def quiet(self, make):
        """Text without output or threads, if a few attempts find any."""
        for _ in range(9):
            saved = [list(x) for x in (self.scope, self.bufs, self.dicts, self.lists)]
            text = make()
            if self.silent(text):
                return text
            self.scope, self.bufs, self.dicts, self.lists = saved
        return ""

    def part(self):
        """A function for the parts of a parallel call, or for a parallel sum."""
        r, name, both = self.r, self.name("f"), self.r.random() < .25
        self.scope, self.bufs, self.lists, self.dicts, self.roots = [], [], [], [], {}
        text, params, self.cyclic = [], [], False
        if not both:
            t, p = self.stored(), self.name("p")
            text.append(f"({p} (rw {t}))")
            params.append((t, "rw"))
            self.bufs.append((p, t, 0, True))
            for _ in range(r.randrange(3)):
                t, p = self.stored(), self.name("p")
                if r.random() < .5:
                    text.append(f"({p} (ro {t}))")
                    params.append((t, "ro"))
                    self.bufs.append((p, t, 0, False))
                else:
                    text.append(f"({p} {t})")
                    params.append((t, ""))
                    self.scope.append((p, "let", t))
        at = self.name("p")
        text.append(f"({at} u64)")
        self.scope.append((at, "let", "u64"))
        body = [self.quiet(lambda: self.statement(2)) for _ in range(r.randint(1, 5))]
        if both:
            last = self.quiet(lambda: self.expr("u64", 3, True)) or at
            self.parts.append((name, None))
            return f"(fn {name} ({' '.join(text)}) u64 {' '.join(body)} {last})"
        part, t = text[0][1:].split()[0], params[0][0]
        x = self.quiet(lambda: self.expr(t, 2, True))
        if x:
            body.append(f"(for i 0 (len {part}) (if (== (& (+ i {at}) 3) 1) (put {part} i {x})))")
        self.parts.append((name, params))
        return f"(fn {name} ({' '.join(text)}) void {' '.join(body)})"

    def parallel(self):
        r = self.r
        name, params = r.choice(self.parts)
        if params is None:
            lo = r.randrange(9)
            return f"(print (parallel_sum {name} {lo} {lo + r.randrange(20)}{r.choice(['', ' 1', ' 2', ' 5', ' 16'])}))"
        count = r.choice([1, 2, 2, 3, 3, 4, 5, 8, f"(+ 1 (% {self.expr('u64', 1, True)} 6))",
                          f"(% {self.expr('u64', 1, True)} 3)" if r.random() < self.traps * 9 else 2])
        args, loans = [], []
        for t, mode in params:
            if not mode:
                args.append(self.expr(t, 2, True))
                continue
            b = self.view(t, mode == "rw")
            root = b and self.root(b[0])
            if not b or any(x == root and "rw" in (mode, m) for x, m in loans):
                return None
            loans.append((root, mode))
            args.append(b[0])
        show = f"(for i 0 (len {args[0]}) (print (get {args[0]} i)))" if params[0][0] in (*NUMBERS, "bool") else ""
        return f"(parallel {count} {name} {' '.join(args)}) {show}"

    def block(self, count, d):
        """Statements in a fresh scope, as source text."""
        mark, bufs, dicts, lists = len(self.scope), len(self.bufs), len(self.dicts), len(self.lists)
        text = " ".join(self.statement(d) for _ in range(count))
        del self.scope[mark:], self.bufs[bufs:], self.dicts[dicts:], self.lists[lists:]
        return text

    def statement(self, d):
        r = self.r
        kind = r.choice(["let", "let", "var", "var", "set", "set", "add", "print", "print", "if", "for", "while",
                         "put", "put", "buf", "map", "filter", "each", "assert", "sort", "copy", "write",
                         "items", "line", "view", "update", "leave", "total", "stop",
                         "dict", "slot", "slot", "slot", "element", "element",
                         "list", "push", "push", "push", "push", "push", "field", "field", "record",
                         *["parallel"] * 12 * bool(self.parts)])
        if kind == "parallel":
            text = None if self.cyclic else self.parallel()
            if text:
                return text
        if kind == "record" and (self.structs or self.enums):
            v, t = self.name("v"), r.choice([*self.structs, *self.enums])
            text = f"(var {v} {self.named(t, 2)})"
            self.scope.append((v, "var", t))
            return text
        if kind == "field":
            found = self.fields(True)
            for n, t, size, writable in self.bufs:
                if t in self.structs and writable and size:
                    found += self.inside(f"(get {n} {self.index(size)})", t)
            if found:
                place, t = r.choice(found)
                if t in (*self.structs, *self.enums, "bool") or r.random() < .5:
                    if place[:5] == "(get " and r.random() < .5:
                        return f"(put {place[5:-1]} {self.expr(t, 2, True)})"
                    return f"(set {place} {self.expr(t, 2, True)})"
                return f"({r.choice('+-*')}= {place} {self.expr(t, 2, True)})"
        if kind == "push" and not self.lists:
            kind = "list"
        if kind == "list":
            v, t = self.name("l"), "u8" if r.random() < .25 else self.stored()
            self.lists.append((v, t, 0))
            self.bufs.append((v, t, 0, True))
            text = f"(list {v} {t}{r.choice(['', '', ' 2000', ' 2000', f' {r.randint(1, 20)}'])})"
            return " ".join([text, *(self.grow(v, t) for _ in range(r.randrange(4)))])
        if kind == "push":
            return self.grow(*r.choice(self.lists)[:2])
        if kind in ("if", "for", "while", "each", "items") and (d <= 0 or self.loops > 2):
            kind = "set"
        if kind == "let" and r.random() < .1:
            return f"(let _ {self.expr(self.type(), 2, False)})"
        if kind in ("let", "var"):
            t, v = self.type(), self.name("v")
            text = f"({kind} {v} {self.expr(t, 3, False)})"
            self.scope.append((v, kind, t))
            return text
        if kind in ("set", "add"):
            found = [(n, t) for n, k, t in self.scope if k == "var" and (kind == "set" or t in NUMBERS)]
            if found:
                n, t = r.choice(found)
                return f"({'set' if kind == 'set' else '+='} {n} {self.expr(t, 3, True)})"
        if kind == "update":
            found = [(n, t) for n, k, t in self.scope if k == "var" and t in NUMBERS]
            if found:
                n, t = r.choice(found)
                if t in INTS and r.random() < .5:
                    op, x = r.choice([("&", None), ("|", None), ("^", None), ("<<", 8), (">>", 8), ("/", 99), ("%", 99)])
                    return f"({op}= {n} {r.randrange(1, x) if x else self.expr(t, 2, True)})"
                return f"({r.choice('+-*')}= {n} {self.expr(t, 2, True)})"
        if kind == "line":
            parts = []
            for _ in range(r.randrange(5)):
                pick, b = r.random(), self.view("u8")
                if pick < .3:
                    parts.append(json.dumps(r.choice(["", " ", "x=", "é", "a\nb", ", "])))
                elif pick < .45 and b:
                    parts.append(b[0])
                elif pick < .5:
                    parts.append(self.piece())
                elif pick < .6 and self.floats:
                    parts.append(f"(fixed {self.expr(r.choice(FLOATS), 2, False)} {r.randrange(18)})")
                else:
                    parts.append(self.expr(r.choice([*self.enums, self.type()]), 2, False))
            return f"({r.choice(['print', 'print', 'print', 'eprint'])} {' '.join(parts)})"
        if kind == "view" and r.random() < .3:
            v = self.name("v")
            text = self.piece(v)
            self.bufs.append((v, "u8", 0, False))
            return f"(let {v} {text}) (print {v} (len {v}))"
        if kind == "view":
            b = self.view(r.choice(["u8", "bool", self.type()]))
            if b and b[0][0] == "(":
                v = self.name("v")
                name, t, _, writable = next(x for x in self.bufs if x[0] == self.root(b[0]))
                self.bufs.append((v, t, b[1], writable))
                self.roots[v] = self.root(name)
                return f"(let {v} {b[0]})"
        if kind == "leave" and self.ret and r.random() < .5:
            return f"(if {self.expr('bool', 2, True)} (return {self.expr(self.ret, 2, True)}))"
        if kind == "stop" and r.random() < self.traps:
            return f"(if {self.expr('bool', 2, True)} (exit {self.expr('i32', 1, True)}))"
        if kind == "total":
            t = self.type(False)
            b = self.view(t)
            if b:
                x = self.bound(t)
                return f"(print (sum {x} {b[0]} {self.scoped(self.type(False), 2, False)}) (sum {b[0]}))"
        if kind == "buf":
            t, v, n = self.stored(), self.name("b"), r.choice([1, 2, 7, 8, 9, 16, 33, 64, 65])
            self.bufs.append((v, t, n, True))
            return f"(buf {v} {t} {n})"
        if kind in ("put", "map", "filter", "each", "sort", "items"):
            t = self.type() if kind in ("items", "each") else self.stored()
            b = self.view(t, write=kind not in ("each", "items"))
            if b:
                if kind == "sort" and t in (*NUMBERS, "bool") and r.random() < .5:
                    return f"(sort {b[0]})"
                if kind == "sort":
                    x, y = self.name("x"), self.name("y")
                    self.scope += [(x, "let", t), (y, "let", t)]
                    self.loops, loops = 9, self.loops
                    less = self.order(x, y, t) if r.random() < .8 else self.expr("bool", 2, True)
                    self.loops = loops
                    del self.scope[-2:]
                    return f"(sort {b[0]} {x} {y} {less})"
                if kind == "items":
                    x = self.name("x")
                    self.scope.append((x, "let", t))
                    self.loops += 1
                    body = self.block(2, d - 1)
                    self.loops -= 1
                    self.scope.pop()
                    return f"(for {x} {b[0]} (print {x}) {body})"
                if kind == "put" and b[1]:
                    return f"(put {b[0]} {self.index(b[1])} {self.expr(t, 2, True)})"
                if kind == "map":
                    return f"(map {self.bound(t)} {b[0]} {self.scoped(t, 2)})"
                if kind == "filter":
                    v = self.name("v")
                    text = f"(let {v} (filter {self.bound(t)} {b[0]} {self.scoped('bool', 2)}))"
                    self.scope.append((v, "let", "u64"))
                    return text
                if kind == "each" and b[1]:
                    i = self.name("i")
                    self.scope.append((i, "let", "u64"))
                    self.loops += 1
                    body = self.block(2, d - 1)
                    self.loops -= 1
                    self.scope.pop()
                    return f"(for {i} 0 (len {b[0]}) (print (get {b[0]} {i})) {body})"
        if kind == "element":
            t = self.type()
            b = self.view(t, True)
            if b and b[1]:
                place = f"(get {b[0]} {self.index(b[1])})"
                if t not in NUMBERS or r.random() < .3:
                    return f"(set {place} {self.expr(t, 2, True)})"
                if t in INTS and r.random() < .4:
                    op, top = r.choice([("&", 99), ("|", 99), ("^", 99), ("<<", 8), (">>", 8), ("/", 99), ("%", 99)])
                    return f"({op}= {place} {r.randrange(1, top)})"
                return f"({r.choice('++-*')}= {place} {self.expr(t, 2, True)})"
        if kind == "slot" and not self.dicts:
            kind = "dict"
        if kind == "dict":
            v, cap = self.name("d"), r.choice([400, 400, 400, 400, 1, 2, 3, 40])
            self.dicts.append((v, cap))
            if cap == 400 and not self.cyclic and r.random() < .5:
                return f"(dict {v})"
            return f"(dict {v} {cap}{r.choice(['', ' 20', ' 300']) if cap < 400 else ' 9000'})"
        if kind == "slot":
            table, cap = r.choice(self.dicts)
            if cap < 400 and r.random() > self.traps * 5:
                return f"(print (find {table} {self.key()}) (len {table}))"
            if r.random() < .3:
                i = self.name("i")
                return f"(for {i} 0 (len {table}) (print {i} (key {table} {i}) (len (key {table} {i}))))"
            if r.random() < .2:
                return f"(slot {table} {self.key()})"
            v = self.name("s")
            text = f"(let {v} (slot {table} {self.key()}))"
            self.scope.append((v, "let", "u64"))
            if r.random() < .3:
                w = self.name("k")
                self.bufs.append((w, "u8", 0, False))
                self.roots[w] = table
                return f"{text} (let {w} (key {table} {v}))"
            return f"{text} (print {v} (key {table} {v}))"
        if kind == "copy":
            a, b = self.view("u8"), self.view("u8", True)
            if a and b and a[1] <= b[1] and a[0].strip("(").split()[-3:] and self.root(a[0]) != self.root(b[0]):
                copy = f"(copy {a[0]} {b[0]})"
                if r.random() < .6:
                    return r.choice([copy, f"(if {self.expr('bool', 2, True)} {copy})", f"(for {self.name('i')} 0 2 {copy})"])
                v = self.name("v")
                self.scope.append((v, "let", "u64"))
                return f"(let {v} {copy})"
        if kind == "write":
            b = self.view("u8")
            if b:
                return f"(write {b[0]})"
        if kind == "if":
            tail = f" (do {self.block(1, d - 1)})" if r.random() < .5 else ""
            if r.random() < .1:
                return self.split(*r.sample([f"(do {self.block(2, d - 1)})", str(r.randrange(3))], 2))
            if r.random() < .15:
                rows = [f"({k} {self.block(r.randrange(1, 3), d - 1)})" for k in range(r.randrange(1, 3))]
                return f"(match (% {self.expr('u64', 2, False)} 3) {' '.join(rows)} (else {self.block(1, d - 1)}))"
            return f"(if {self.expr('bool', 2, True)} (do {self.block(2, d - 1)}){tail})"
        if kind == "for":
            i, lo = self.name("i"), r.randrange(4)
            self.scope.append((i, "let", "u64"))
            self.loops += 1
            body = self.block(2, d - 1)
            if r.random() < .3:
                body += f" (if {self.expr('bool', 2, True)} ({r.choice(['break', 'continue'])}))"
                body += " " + self.block(1, d - 1)
            self.loops -= 1
            self.scope.pop()
            return f"(for {i} {lo} {lo + r.randrange(7)} {body})"
        if kind == "while":
            v = self.name("w")
            self.loops += 1
            body = self.block(2, d - 1)
            self.loops -= 1
            return f"(var {v} 0) (while (< {v} {r.randrange(1, 7)}) (+= {v} 1) {body})"
        if kind == "assert" and r.random() < self.traps * 3:
            return f"(assert {self.expr('bool', 2, True)})"
        return f"(print {self.expr(self.type(), 3, False)})"

    def root(self, operand):
        name = operand.replace("(slice ", "").split()[0]
        return self.roots.get(name, name)

    def function(self):
        if self.r.random() > .35:
            return self.define(*self.signature([]))
        # One or two functions that call each other and count down.
        both = [self.signature([("u64", "n")]) for _ in range(self.r.choice([1, 1, 2]))]
        cycle = [s[0] for s in both]
        text = " ".join(self.define(*s, cycle) for s in both)
        if not self.silent(text):
            self.loud.update(f[0] for f in cycle)
        return text

    def signature(self, params):
        r, name, ret = self.r, self.name("f"), self.type()
        text = [f"({self.name('p')} u64)" for _ in params]
        self.scope, self.bufs = [(t[1:-5], "let", "u64") for t in text], []
        self.lists, self.dicts = [], []
        # One value of each letter, so that the body can always name one.
        self.letters = r.choice(["T", "N", "TN"]) if r.random() < .3 else ()
        for t in self.letters:
            p = self.name("p")
            params.append((t, ""))
            self.scope.append((p, "let", t))
            text.append(f"({p} {t})")
        if self.letters and r.random() < .5:
            ret = r.choice(self.letters)
        for _ in range(r.randrange(4)):
            t, p = self.stored(), self.name("p")
            pick = r.random()
            if pick < .25:
                mode = r.choice(["ro", "rw"])
                params.append((t, mode))
                self.bufs.append((p, t, 0, mode == "rw"))
                text.append(f"({p} ({mode} {t}))")
            elif pick < .4:
                params.append((t, "list"))
                self.lists.append((p, t, 0))
                self.bufs.append((p, t, 0, True))
                text.append(f"({p} (list {t}))")
            elif pick < .5:
                # A caller can pass a dict that is nearly full.
                params.append(("", "dict"))
                self.dicts.append((p, 1))
                text.append(f"({p} dict)")
            else:
                params.append((t, ""))
                self.scope.append((p, "let", t))
                text.append(f"({p} {t})")
        known = self.scope, self.bufs, self.lists, self.dicts, self.letters
        return (name, params, ret), text, known

    def define(self, f, text, known, cycle=()):
        r, (name, params, ret) = self.r, f
        self.scope, self.bufs, self.lists, self.dicts, self.letters = known
        first, self.cyclic = self.scope[0][0] if cycle else None, bool(cycle)
        self.ret = ret
        body = self.block(r.randrange(3), 1)
        self.ret = None
        self.scope = [s for s in self.scope if s[0].startswith("p")]
        self.ret = ret
        last = self.expr(ret, 3, True) if r.random() < .9 else self.gone()
        if cycle:
            self.cycle, self.left = cycle, first
            last = f"(if (== {self.left} 0) {last} (do {self.block(r.randrange(3), 1)} {self.expr(ret, 3, True)}))"
            self.cycle = []
        self.ret = None
        source = f"(fn {name} ({' '.join(text)}) {ret} {body} {last})"
        if not self.silent(source):
            self.loud.add(name)
        self.fns.append(f)
        self.letters = ()
        return source

    def stream(self):
        """Consume standard input once with a random source and body."""
        r = self.r
        x = self.name("x")
        pick = r.random()
        self.loops += 1
        self.scope.append((x, "let", "u64"))
        cap = r.choice(["", " 1", " 7", " 64", " 8192"])
        if pick < .5:
            self.scope.pop()
            t = r.choice(["ints"] * 3 + ["lines", "words"])
            leave = f" (if {self.expr('bool', 2, True)} (break))" if r.random() < .3 else ""
            if t == "ints":
                u = r.choice(list(INTS) + ["i64", "u64"] * 4)
                self.scope.append((x, "let", u))
                source = f"(ints {u}{cap})"
                text = f"(print (sum {source}))" if r.random() < .2 else \
                    f"(for {x} {source} (print {x}){leave} {self.block(1, 1)})"
            else:
                # The capacity is random too, and long items must trap.
                self.scope.append((self.name("unused"), "let", "never"))
                self.bufs.append((x, "u8", 0, False))
                cap = r.choice(["", " 1", " 7", " 20", " 30", " 64"])
                text = f"(for {x} ({t}{cap}) (print \"[\" {x} \"] \" (len {x}) (is_ok (parse R_i64 {x}))){leave} {self.block(1, 1)})"
                self.bufs.pop()
        elif pick < .6:
            text = f"(print ({r.choice(['sum', 'count'])} {x} (ints{cap}) %s))"
            text %= self.expr("u64", 2, False) if "(sum" in text else self.expr("bool", 2, True)
        elif pick < .7:
            leave = f" (if {self.expr('bool', 2, True)} (break))" if r.random() < .3 else ""
            n = r.choice([1, 7, 20, 64, 200])
            text = f"(buf s{x} u8 {n}) (for_u64 {x} s{x} (print {x}){leave} {self.block(1, 1)}) (print s{x})"
        elif pick < .8:
            text = f"(for {x} (ints{cap}) {self.block(2, 1)} (print {x}))"
        else:
            self.scope.pop()
            self.scope.append((self.name("unused"), "let", "never"))
            text = f"(var {x} 0) (for c{x} (chunks) (+= {x} (count_eq c{x} 10)) (write c{x})) (print {x})"
        self.scope.pop()
        self.loops -= 1
        return text

    def objects(self):
        r = self.r
        t = r.choice(["i8", "u8", "i32", "u64"])
        start, step, n = r.randrange(100), r.randrange(1, 80), r.randrange(2, 20)
        if r.random() < .35:
            end = r.choice(["clear", "release"])
            slot = r.randrange(n)
            replace = r.choice(["(get xs 0)", "(shared (new Obj 7))", "(get xs i)"])
            return f"""(struct Obj (v {t}))
(struct Row (tag u8) (child (shared Obj)))
(fn fill ((out (list (shared Obj)))) void
  (for i 0 {n} (let v (shared (new Obj ({t} (+ {start} i))))) (push out v)))
(fn look ((os (ro (list (shared Obj)))) (rs (ro (list Row))) (k u64)) {t}
  (var all ({t} 0))
  (for o os (+= all (field o v)))
  (for row rs (let c (field row child)) (+= all (field c v)))
  (let one (get os (% k (len os))))
  (+ all (field one v) (field (get os 0) v)))
(list xs (shared Obj) {n})
(list more (shared Obj) {n * r.choice([1, 2, 2])})
(list rows Row {n})
(fill xs)
(append more {r.choice(['xs', 'xs xs'])})
(print (look more rows {slot}))
(for i 0 (len xs)
  (push rows (new Row (u8 i) (get xs i)))
  (put xs i {replace}))
(for x xs (+= (field x v) {step}))
(let saved (get rows {slot}))
(print (look more rows {slot}) " " (look xs rows {slot}))
(let last (pop xs))
({end} xs)
(for row rows (print (field (field row child) v)))
(set (field (get rows 0) child) last)
({end} rows)
(print (field (field saved child) v) " " (field last v))"""
        if r.random() < .5:
            side = r.choice(["left", "right"])
            parent = r.choice(["box", "shared"])
            child = r.choice(["(field pair left)", "(field pair right)", "(make_obj i)"])
            return f"""(struct Obj (v {t}))
(struct Pair (left (shared Obj)) (tag u8) (right (shared Obj)))
(fn make_obj ((k u64)) (shared Obj) (shared (new Obj ({t} k))))
(fn snapshot ((p Pair)) Pair (new Pair (field p right) (field p tag) (field p left)))
(fn peek ((o (ro ({r.choice(['box', 'shared'])} Obj))) (k {t})) {t} (+ (field o v) k))
(fn total ((a (ro (box Pair))) (b (ro (box Pair))) (k {t})) {t}
  (let all (unbox b))
  (let part (field {r.choice(['a', 'all'])} {side}))
  (+ (peek (field a left) k) (field (field b right) v) (field (unbox part) v) (peek (field all left) 1)))
(fn lose ((p (ro (box Pair))) (c (shared Pair)) (o (shared Obj))) {t}
  (let part (field p {side}))
  (set (field c {side}) o)
  (+ (peek part 1) (peek (field p {side}) 2)))
(let initial (make_obj {start}))
(let pair ({parent} (new Pair initial 3 initial)))
(for i 0 {n}
  (let before (snapshot (unbox pair)))
  (let old (field pair {side}))
  (+= (field (field pair {side}) v) (do (set (field pair {side}) {child}) {step}))
  (print (total pair pair (do (set (field pair {side}) {child}) (field old v))))
  (let twin (shared (unbox pair)))
  (print (lose twin twin (make_obj i)))
  (print (field old v) " " (field (field before left) v) " " (field (field before right) v)))
(print (field (field pair left) v) " " (field (field pair right) v))"""
        change = r.choice(["(set obj alias)", "(set obj (shared (unbox one)))",
                           "(set obj (if (== i 1) alias (make_obj i)))"])
        return f"""(struct Obj (tag u8) (v {t}))
(fn make_obj ((k u64)) (shared Obj) (shared (new Obj (u8 k) ({t} k))))
(fn inc_obj ((v (shared Obj))) (shared Obj) (+= (field v v) {step}) v)
(fn copy_obj ((v {r.choice(['(box Obj)', '(ro (box Obj))'])})) (box Obj) (box (unbox v)))
(fn both ((a (ro (box Obj))) (b (shared Obj))) {t} (+= (field b v) {step}) (field a v))
(var obj (make_obj {start}))
(let alias obj)
(for i 0 {n}
  (let one (box (unbox obj)))
  (let two (copy_obj one))
  (+= (field two v) {step})
  (let saved (inc_obj obj))
  (print (both one obj) " " (both two alias) " " (both obj alias) " " (both (make_obj i) obj))
  {change}
  (print (field one v) " " (field two v) " " (field saved v) " " (field obj v)))
(print (field alias v) " " (field obj tag))"""

    def program(self):
        r = self.r
        records = self.records()
        functions = [self.function() for _ in range(r.randrange(4))]
        if r.random() < .25:
            functions += [self.part() for _ in range(r.randint(1, 2))]
            functions += [self.function() for _ in range(r.randrange(2))]
        parts = []
        self.scope, self.bufs, self.dicts, self.lists, self.cyclic = [], [], [], [], False
        if r.random() < .15:
            ty = r.choice(["i8", "i16", "i32", "i64", "f32", "f64"])
            parts.append(f"(let val ({ty} -2)) (print (+ 1 val) (< 0 val) (* 3 ({ty} 4)))")
        if r.random() < .15:
            ty = r.choice(["i8", "i32", "u64", "f64"])
            key = r.choice(['"k"', "99", "-6"])
            limit = r.choice(["", " 1", " 2 7", " 2 16"])
            parts.append(f"(dict index {ty}{limit}) (insert index {key} (lookup index {key} 3)) "
                         f"(insert index {key} (+ (lookup index {key} 7) 1)) (print (lookup index {key} 5))")
        parts.append(self.block_open(r.randrange(3, 9)))
        while r.random() < .5:
            parts.append(self.stream())
        parts.append("(for a 0 (arg_count) (print a \"=\" (arg a)))" if r.random() < .2 else "(print 1)")
        # Definitions can stand between statements.
        for f in functions:
            parts.insert(r.randrange(len(parts) + 1) if r.random() < .3 else 0, f)
        parts.insert(r.randrange(len(parts) + 1) if r.random() < .1 else 0, RESULTS)
        if r.random() < .2:
            parts.insert(0, self.objects())
        return f"{records}\n" * bool(records) + "\n".join(parts)

    def args(self):
        pool = ["", "a", "two words", 'say "hi"', "back\\slash", 'end\\"', "\\\\", "é€😀", "tab\there", "--x=1"]
        return [self.r.choice(pool) for _ in range(self.r.randrange(4))]

    def block_open(self, count):
        return "\n".join(self.statement(2) for _ in range(count))

    def stdin(self):
        r = self.r
        sep = [" ", "\n", "\r\n", "\t", "  "]
        text = "".join(str(r.choice([0, 1, 9, 10, 199, 200, 201, 2**32, 2**63, 2**64 - 1, r.getrandbits(r.randrange(1, 64))]))
                       + r.choice(sep) for _ in range(r.randrange(12)))
        if r.random() < .1:
            text += r.choice(["x", "-1", "12x", "+5", "18446744073709551616", "7", "-", "5-3", "-99999999999999999999"])
        if r.random() < .3:
            text = text.replace(" ", " -", 1 + r.randrange(3))
        return text.encode()


class Server:
    """One warm compiler process per thread."""
    def __init__(self, compiler):
        self.p = sp.Popen([compiler, "serve"], stdin=sp.PIPE, stdout=sp.PIPE)

    def ask(self, **request):
        self.p.stdin.write(json.dumps(request).encode() + b"\n")
        self.p.stdin.flush()
        if not (reply := self.p.stdout.readline()):
            raise SystemExit(f"the compiler ended with {self.p.wait():#x} on\n{request['source']}")
        return json.loads(reply)


class Backends:
    def __init__(self, compiler, folder):
        self.compiler, self.folder, self.local = compiler, Path(folder), threading.local()

    def eval(self, source, stdin, args, **limits):
        if not hasattr(self.local, "server"):
            self.local.server = Server(self.compiler)
        r = self.local.server.ask(op="run", source=source, run={
            "stdin": stdin.decode("latin-1"), "args": list(args), "encoding": "latin-1", **limits})
        if not r["ok"]:
            return "rejected", r["diagnostics"][0]
        r = r["result"]
        if r["status"] != "exited":
            return r["status"], r
        return r["exit"], r["stdout"].encode("latin-1"), r.get("stderr", "").encode("latin-1")

    def native(self, mode, source, stdin, args):
        exe = self.folder / f"{threading.get_ident()}-{mode}.exe"
        p = sp.run([self.compiler, "build", "-", "-o", exe, "--fresh", "--json", *FLAGS[mode]],
                   input=source.encode(), capture_output=True, timeout=120)
        r = json.loads(p.stdout)
        if not r["ok"]:
            return "rejected", r["diagnostics"][0]
        if mode in ("linux", "wasm"):
            import targets
            return (targets.linux if mode == "linux" else targets.wasm)(exe, stdin, args)
        for attempt in range(20):
            try:
                p = sp.run([exe, *args], input=stdin, capture_output=True, timeout=20)
                break
            except sp.TimeoutExpired:
                return -1, b"no end within 20 s", b""
            except PermissionError:  # A virus scanner can briefly hold a new file.
                time.sleep(.05)
        return p.returncode, p.stdout, p.stderr

    def run(self, mode, source, stdin=b"", args=()):
        return self.eval(source, stdin, args) if mode == "eval" else self.native(mode, source, stdin, args)


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--backend", nargs="+", default=["eval", "fast"], choices=["eval", *FLAGS])
    cli.add_argument("--count", type=int, default=200)
    cli.add_argument("--seed", type=int, default=1)
    cli.add_argument("--jobs", type=int, default=os.cpu_count() // 2)
    cli.add_argument("--no-floats", action="store_true")
    cli.add_argument("--compiler", type=Path, default=ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp"))
    opt = cli.parse_args()
    seen, bad, lock = {}, [], threading.Lock()

    def check(seed):
        g = Generator(seed, floats=not opt.no_floats)
        source, stdin, args = g.program(), g.stdin(), g.args()
        try:
            model = run(source, stdin, args)
        except Unsupported:
            with lock:
                seen["model declined"] = seen.get("model declined", 0) + 1
            return
        for mode in opt.backend:
            got = backends.run(mode, source, stdin, args)
            # POSIX wait reports only the low byte. Keep all 32 bits for serve
            # and compare the actual return code unchanged so signals still fail.
            posix = mode == "linux" or (os.name == "posix" and mode not in ("eval", "wasm"))
            want = (model[0] & 255, *model[1:]) if posix else model
            kind = "equal" if got == want else got[0] if isinstance(got[0], str) else "DIFFERENT"
            with lock:
                key = f"{mode} {kind}" + (" (trap)" if kind == "equal" and want[0] == 101 else "")
                if kind == "declined":
                    key += " " + str(got[1].get("op"))
                if kind == "rejected":
                    key += " " + got[1]["code"]
                seen[key] = seen.get(key, 0) + 1
                if kind == "DIFFERENT":
                    bad.append((seed, mode, source, stdin, want, got))
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        backends = Backends(opt.compiler.resolve(), folder)
        with ThreadPoolExecutor(opt.jobs) as pool:
            list(pool.map(check, range(opt.seed, opt.seed + opt.count)))
    for key in sorted(seen):
        print(f"{seen[key]:7}  {key}")
    if bad:
        seed, mode, source, stdin, want, got = min(bad, key=lambda b: len(b[2]))
        print(f"\n{len(bad)} mismatches. Shortest, seed {seed} on {mode}:\n{source}\nstdin {stdin!r}\nwant {want}\ngot  {got}")
        raise SystemExit(1)


if __name__ == "__main__":
    main()
