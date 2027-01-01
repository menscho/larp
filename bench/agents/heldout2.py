"""Twenty-two more held-out tasks, written on 2027-01-01 while the plain form was being extended.

Same structure as tasks.py. They replace heldout.py, whose tasks have been used
to find what the plain form lacks. Nobody tunes anything on these.
`python bench/agents/heldout2.py` proves that the hidden cases reject each wrong
variant.
"""
from collections import OrderedDict, deque
import csv
import datetime
import heapq
import io
import json
import math
import random

from tasks import Task, lines, prove, strict, whole

R = random.Random(20270101)
WORDS = ["".join(R.choice("abcdefghijklmnoprstuvw") for _ in range(R.randint(2, 9))) for _ in range(4000)]


def rows(data):
    return [r.rstrip("\r") for r in data.decode().split("\n") if r.strip()]


# --- numbers ----------------------------------------------------------------
def longsum(plain=False, lost=False):
    def go(data):
        out = []
        for row in rows(data):
            a, op, b = row.split()
            v = int(a) + int(b) if op == "+" else int(a) * int(b)
            if plain:
                v = int(float(v)) if v > 2**53 else v
            out.append(str(v)[-200:] if lost else str(v))
        return lines(out)
    return go


def percentile(nearest=True, low=False):
    def go(data):
        head, *xs = data.split()
        xs = sorted(map(float, xs))
        if not xs:
            return b"no data\n"
        out = []
        for p in head.decode().split(","):
            p = int(p)
            if nearest:
                at = max(math.ceil(p * len(xs) / 100) - (not low), 0)
                v = xs[min(at, len(xs) - 1)]
            else:
                v = xs[p * (len(xs) - 1) // 100]
            out.append("p%d=%.1f" % (p, v))
        return (" ".join(out) + "\n").encode()
    return go


def spiral(left=False, short=False):
    def go(data):
        grid = [r.split() for r in rows(data)]
        out = []
        while grid:
            out += grid.pop(0)
            if short and len(grid) == 1:
                break
            grid = [list(r) for r in zip(*grid)][::-1] if not left else [list(r)[::-1] for r in zip(*grid)]
        return (" ".join(out) + "\n").encode()
    return go


def fnv(signed=False, plain=False):
    def go(data):
        out = []
        for row in data.split(b"\n")[:-1] if data.endswith(b"\n") else data.split(b"\n") if data else []:
            h = 14695981039346656037
            for c in row:
                if plain:
                    h = h * 1099511628211 % 2**64 ^ c
                else:
                    h = (h ^ c) * 1099511628211 % 2**64
            out.append("%d" % (h - 2**64 if h >> 63 else h) if signed else "%016x %d" % (h, h % 1000))
        return lines(out)
    return go


# --- dates and times --------------------------------------------------------
def dates(julian=False, off=0):
    names = "Monday Tuesday Wednesday Thursday Friday Saturday Sunday".split()

    def go(data):
        out = []
        for row in rows(data):
            a, b = row.split()
            try:
                x, y = (datetime.date(*map(int, t.split("-"))) for t in (a, b))
            except ValueError:
                out.append("bad date")
                continue
            days = abs((y - x).days) + off
            if julian:
                days = abs((y.year - x.year) * 365 + (y.timetuple().tm_yday - x.timetuple().tm_yday))
            out.append(f"{days} {names[y.weekday()]}")
        return lines(out)
    return go


def limiter(closed=False, every=False):
    def go(data):
        first, *rest = rows(data)
        most, span = map(int, first.split())
        seen, out = {}, []
        for row in rest:
            t, name = row.split()
            t, q = int(t), seen.setdefault(name, deque())
            while q and (q[0] < t - span if closed else q[0] <= t - span):
                q.popleft()
            good = len(q) < most
            if good or every:
                q.append(t)
            if not good:
                out.append(f"{t} {name}")
        return lines(out) or b"none\n"
    return go


# --- text -------------------------------------------------------------------
def table(right=False, wide=False):
    def go(data):
        grid = [r.split(";") for r in rows(data)]
        size = [max(len(r[i]) for r in grid) + wide for i in range(len(grid[0]))] if grid else []
        out = []
        for n, r in enumerate(grid):
            cells = [c.rjust(w) if right or n and c.lstrip("-").isdigit() else c.ljust(w) for c, w in zip(r, size)]
            out.append(" | ".join(cells).rstrip())
            if n == 0:
                out.append("-+-".join("-" * w for w in size))
        return lines(out)
    return go


def anagrams(case=False, single=False):
    def go(data):
        groups = {}
        for w in data.decode().split():
            key = "".join(sorted(w if case else w.lower()))
            if w not in groups.setdefault(key, []):
                groups[key].append(w)
        found = [g for g in groups.values() if len(g) > (0 if single else 1)]
        found.sort(key=lambda g: (-len(g), g[0]))
        return lines(" ".join(g) for g in found) or b"none\n"
    return go


def quoted(naive=False, trim=False):
    def go(data):
        text = data.decode()
        if naive:
            grid = [r.replace('"', "").split(",") for r in text.split("\n") if r]
        else:
            grid = list(csv.reader(io.StringIO(text, newline=""), strict=True))
        head, body = grid[0], [r for r in grid[1:] if r]
        out = []
        for r in body:
            cells = [f"{h}={v.strip() if trim else v}" for h, v in zip(head, r) if v != ""]
            out.append("; ".join(cells).replace("\n", "\\n"))
        return lines(out)
    return go


# --- graphs and search ------------------------------------------------------
def route(hops=False, oneway=False):
    def go(data):
        first, *rest = rows(data)
        start, goal = first.split()
        near = {start: [], goal: []}
        for row in rest:
            a, b, w = row.split()
            near.setdefault(a, []).append((b, 1 if hops else int(w)))
            near.setdefault(b, [])
            if not oneway:
                near[b].append((a, 1 if hops else int(w)))
        best, heap = {}, [(0, start)]
        while heap:
            d, at = heapq.heappop(heap)
            if at in best:
                continue
            best[at] = d
            if at == goal:
                return b"%d\n" % d
            for to, w in near[at]:
                if to not in best:
                    heapq.heappush(heap, (d + w, to))
        return b"no route\n"
    return go


def islands(diagonal=False, count=False):
    def go(data):
        land = {(x, y) for y, r in enumerate(rows(data)) for x, c in enumerate(r) if c == "#"}
        sizes = []
        while land:
            todo, n = [land.pop()], 0
            while todo:
                x, y = todo.pop()
                n += 1
                for dx in (-1, 0, 1):
                    for dy in (-1, 0, 1):
                        p = x + dx, y + dy
                        if (diagonal or not dx or not dy) and p in land:
                            land.remove(p)
                            todo.append(p)
            sizes.append(n)
        if count:
            return b"%d\n" % len(sizes)
        return b"%d %d\n" % (len(sizes), max(sizes, default=0))
    return go


def order(steps, late=False, partial=False):
    def go(data):
        need, after = {}, {}
        for row in rows(data):
            name, _, rest = row.partition(":")
            need.setdefault(name, 0)
            for d in dict.fromkeys(rest.split()):
                need.setdefault(d, 0)
                need[name] += 1
                after.setdefault(d, []).append(name)
        ready = [n for n, k in need.items() if not k]
        heapq.heapify(ready)
        out, level, now = [], [], ready
        while ready:
            if steps:
                level, ready = sorted(ready), []
                out.append(" ".join(level))
            else:
                level = [max(ready) if late else heapq.heappop(ready)]
                if late:
                    ready.remove(level[0])
                out.append(level[0])
            for n in level:
                for m in after.get(n, ()):
                    need[m] -= 1
                    if not need[m]:
                        heapq.heappush(ready, m)
        if any(need.values()) and not partial:
            return b"cycle\n"
        return lines(out)
    return go


def edits(swap=False, free=False):
    def go(data):
        a, b = (data.decode().split("\n") + [""])[:2]
        a, b = a.rstrip("\r"), b.rstrip("\r")
        last, prior = list(range(len(b) + 1)), None
        for i, x in enumerate(a, 1):
            row = [i]
            for j, y in enumerate(b, 1):
                v = min(last[j] + 1, row[-1] + 1, last[j - 1] + (x != y) * (1 if not free else 2))
                if swap and prior and i > 1 and j > 1 and x == b[j - 2] and a[i - 2] == y:
                    v = min(v, prior[j - 2] + 1)
                row.append(v)
            prior, last = last, row
        return b"%d\n" % last[-1]
    return go


def huffman(fixed=False, lone=False):
    def go(data):
        counts = {}
        for c in data:
            counts[c] = counts.get(c, 0) + 1
        if not counts:
            return b"0 0\n"
        if len(counts) == 1 and not lone:
            return b"%d 1\n" % len(data)
        if fixed:
            return b"%d %d\n" % (len(data) * math.ceil(math.log2(len(counts))), len(counts))
        heap, total = list(counts.values()), 0
        heapq.heapify(heap)
        while len(heap) > 1:
            n = heapq.heappop(heap) + heapq.heappop(heap)
            total += n
            heapq.heappush(heap, n)
        return b"%d %d\n" % (total, len(counts))
    return go


# --- formats ----------------------------------------------------------------
def pretty(kept=False, spaces=2):
    def go(data):
        try:
            v = json.loads(data, parse_float=lambda s: 1 / 0, parse_constant=lambda s: 1 / 0)
        except (ValueError, ZeroDivisionError):
            return None
        return (json.dumps(v, indent=spaces, sort_keys=not kept) + "\n").encode()
    return go


def roman(loose=False, old=False):
    steps = [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"),
             (9, "IX"), (5, "V"), (4, "IV"), (1, "I")]

    def write(n):
        s = ""
        for v, t in steps:
            if old and len(t) == 2:
                continue
            s += t * (n // v)
            n %= v
        return s

    def read(s):
        v, total = {t: v for v, t in steps if len(t) == 1}, 0
        if any(c not in v for c in s):
            return 0
        for a, b in zip(s, s[1:] + " "):
            total += -v[a] if b != " " and v[a] < v[b] else v[a]
        return total

    def go(data):
        out = []
        for w in data.decode().split():
            if w.isdigit():
                out.append(write(int(w)) if 0 < int(w) < 4000 else "invalid")
            else:
                n = read(w)
                out.append(str(n) if 0 < n < 4000 and (loose or write(n) == w) else "invalid")
        return lines(out)
    return go


# --- programs that change ---------------------------------------------------
def bank(more, overdraw=False, silent=False):
    def go(data):
        money, log, out = {}, [], []
        for row in rows(data):
            op, *a = row.split()
            if op == "open":
                if a[0] in money:
                    out.append("exists " + a[0])
                else:
                    money[a[0]] = 0
            elif op == "pay":
                if a[0] not in money:
                    out.append("unknown " + a[0])
                else:
                    money[a[0]] += int(a[1])
                    log.append((None, a[0], int(a[1])))
            elif op == "move":
                x, y, n = a[0], a[1], int(a[2])
                if x not in money or y not in money:
                    out.append("unknown " + (x if x not in money else y))
                elif money[x] < n and not overdraw:
                    out.append("refused " + x)
                else:
                    money[x] -= n
                    money[y] += n
                    log.append((x, y, n))
            elif op == "history" and more:
                if a[0] not in money:
                    out.append("unknown " + a[0])
                    continue
                mine = [e for e in log if a[0] in e[:2]]
                for x, y, n in mine[-3:] if not silent else mine:
                    out.append(f"  {'-' if x == a[0] and y != x else '+'}{n}" + (f" {y if x == a[0] else x}" if x else ""))
                if not mine:
                    out.append("  empty")
            elif op == "report":
                for k in sorted(money):
                    out.append(f"{k} {money[k]}")
        return lines(out)
    return go


def cache(stats, fifo=False, every=False):
    def go(data):
        first, *rest = rows(data)
        room, held, out, hit, miss, lost = int(first), OrderedDict(), [], 0, 0, 0
        for row in rest:
            op, *a = row.split()
            if op == "get":
                if a[0] in held:
                    if not fifo:
                        held.move_to_end(a[0])
                    out.append(held[a[0]])
                    hit += 1
                else:
                    out.append("miss")
                    miss += 1
            elif op == "put":
                held[a[0]] = a[1]
                if not fifo:
                    held.move_to_end(a[0])
                if len(held) > room:
                    k, _ = held.popitem(last=False)
                    lost += 1
                    if stats:
                        out.append("drop " + k)
            elif op == "stats" and stats:
                total = hit + miss
                out.append(f"{hit} {miss} {lost} {100 * hit // total if total and not every else 0}%")
        return lines(out)
    return go


def life(torus, seven=False, edge=False):
    def go(data):
        first, *grid = rows(data)
        n, h, w = int(first), len(grid), len(grid[0])
        for _ in range(n):
            new = []
            for y in range(h):
                row = ""
                for x in range(w):
                    k = 0
                    for dy in (-1, 0, 1):
                        for dx in (-1, 0, 1):
                            yy, xx = y + dy, x + dx
                            if torus:
                                yy, xx = yy % h, xx % w
                            if (dx or dy) and 0 <= yy < h and 0 <= xx < w and grid[yy][xx] == "#":
                                k += 1
                    if edge and (y in (0, h - 1) or x in (0, w - 1)):
                        k = 0
                    row += "#" if k == 3 or k == 2 and grid[y][x] == "#" or seven and k == 7 else "."
                new.append(row)
            grid = new
        out = list(grid)
        if torus:
            out.append(str(sum(r.count("#") for r in grid)))
        return lines(out)
    return go


def machine(calls, eager=False, shallow=False):
    @strict
    def go(data):
        code, regs, out, stack, at, steps = [r.split() for r in rows(data)], dict.fromkeys("abcd", 0), [], [], 0, 0
        value = lambda t: regs[t] if t in regs else int(t)
        while 0 <= at < len(code):
            op, *a = code[at]
            steps += 1
            assert steps < 3_000_000
            at += 1
            if op == "set":
                regs[a[0]] = value(a[1])
            elif op == "add":
                regs[a[0]] += value(a[1])
            elif op == "mul":
                regs[a[0]] *= value(a[1])
            elif op == "mod":
                if value(a[1]) == 0:
                    raise ValueError
                regs[a[0]] %= abs(value(a[1]))
            elif op == "jump":
                at += value(a[0]) - (not eager)
            elif op == "jpos":
                if value(a[0]) > 0:
                    at += value(a[1]) - 1
            elif op == "out":
                out.append(value(a[0]))
            elif op == "call" and calls:
                stack.append(at)
                if len(stack) > (50 if shallow else 1000):
                    raise ValueError
                at = value(a[0]) - 1
            elif op == "ret" and calls:
                if not stack:
                    break
                at = stack.pop()
            else:
                raise ValueError
        return lines(out)
    return go


def shapes(scaled, bare=False, first=False):
    def go(data):
        found, out = [], []
        for row in rows(data):
            kind, *a = row.split()
            if kind == "scale" and scaled:
                k = float(a[0])
                found = [(n, [x * k for x in v]) for n, v in found]
            elif kind == "sort" and scaled:
                found.sort(key=lambda s: area(*s))
            else:
                found.append((kind, [float(x) for x in a]))
        for n, v in found:
            out.append("%s %.3f %.3f" % (n, area(n, v), round_(n, v)))
        if found:
            pick = (min if first else max)(found, key=lambda s: area(*s))
            out.append("largest %s" % pick[0])
        out.append("total %.3f" % (0 if bare else math.fsum(area(*s) for s in found)))
        return lines(out)

    def area(n, v):
        if n == "circle":
            return math.pi * v[0] * v[0]
        if n == "rect":
            return v[0] * v[1]
        s = sum(v) / 2
        return math.sqrt(max(s * (s - v[0]) * (s - v[1]) * (s - v[2]), 0))

    def round_(n, v):
        return 2 * math.pi * v[0] if n == "circle" else 2 * sum(v) if n == "rect" else sum(v)
    return go


def events(gaps, strict_end=False, unsorted=False):
    """Merged busy times of a day, later also the free ones."""
    def clock(t):
        return "%02d:%02d" % divmod(t, 60)

    def go(data):
        spans = []
        for row in rows(data):
            a, b = (int(t[:2]) * 60 + int(t[3:]) for t in row.split("-"))
            spans.append((a, b))
        if not unsorted:
            spans.sort()
        out = []
        for a, b in spans:
            if out and (a < out[-1][1] if strict_end else a <= out[-1][1]):
                out[-1][1] = max(out[-1][1], b)
            else:
                out.append([a, b])
        text = [f"{clock(a)}-{clock(b)} {b - a}" for a, b in out]
        if gaps:
            at, free = 0, []
            for a, b in out + [[1440, 1440]]:
                if a > at:
                    free.append((a - at, -at))
                at = max(at, b)
            text.append("free %d" % sum(f[0] for f in free))
            if free:
                n, a = max(free)
                text.append(f"longest {clock(-a)}-{clock(n - a)}")
        return lines(text)
    return go


# --- cases ------------------------------------------------------------------
def digits(n):
    return str(R.randint(1, 9)) + "".join(R.choice("0123456789") for _ in range(n - 1))


def graph(n, m, far=99):
    names = WORDS[:n]
    return lines([f"{names[0]} {names[-1]}"] + [f"{R.choice(names)} {R.choice(names)} {R.randint(1, far)}" for _ in range(m)])


def grid(h, w, p, marks="#."):
    return lines("".join(marks[R.random() > p] for _ in range(w)) for _ in range(h))


def accounts(n, more):
    names, out = WORDS[:12], []
    for _ in range(n):
        k = R.random()
        a, b = R.choice(names), R.choice(names)
        out.append(f"open {a}" if k < .1 else f"pay {a} {R.randint(1, 500)}" if k < .5 else
                   f"move {a} {b} {R.randint(1, 400)}" if k < .9 or not more else f"history {a}")
    return lines(out + ["report"])


def requests(room, n, keys, more):
    out = [room]
    for i in range(n):
        k = R.random()
        out.append(f"get {R.choice(WORDS[:keys])}" if k < .55 else f"put {R.choice(WORDS[:keys])} v{i}" if k < .97 or not more
                   else "stats")
    return lines(out)


def figures(n, more):
    """Lengths with one decimal and factors of two, so that no case depends on
    how a program rounds."""
    out = []
    for _ in range(n):
        k = R.random()
        a, b = R.randint(5, 4000), R.randint(5, 4000)
        out.append(f"circle {a / 10}" if k < .3 else f"rect {a / 10} {b / 10}" if k < .65 else
                   f"triangle {(a + b) / 10} {(a + 30) / 10} {(b + 30) / 10}")
    for at in R.sample(range(n), 5 * more):
        out[at] = "sort" if at % 2 else "scale 2"
    return lines(out)


def busy(n):
    out = []
    for _ in range(n):
        a = R.randint(0, 1400)
        b = R.randint(a + 1, min(a + 90, 1439))
        out.append("%02d:%02d-%02d:%02d" % (*divmod(a, 60), *divmod(b, 60)))
    return lines(out)


def tree(depth):
    k = R.random()
    if depth == 0 or k < .3:
        return R.choice([None, True, False, R.randint(-10**12, 10**12), 0, "", R.choice(WORDS), 'say "hi"', "tab\there", "a\\b"])
    if k < .6:
        return [tree(depth - 1) for _ in range(R.randint(0, 4))]
    return {R.choice(WORDS): tree(depth - 1) for _ in range(R.randint(0, 4))}


COUNT = b"set a 10\nout a\nadd a -1\njpos a -2\n"
NESTED = b"call 4\nout a\nret\nset a 5\ncall 8\nadd a 1\nret\nmul a 3\nret\n"

HELDOUT2 = [
    Task("longsum", "numbers",
         "Each line of standard input has a non-negative decimal integer, a space, the character + or *, a space and "
         "another non-negative decimal integer. Each number has at most 400 digits. Print the exact result of each line "
         "on its own line, without leading zeros.",
         longsum(), [b"2 + 40\n12345678901234567890 * 10\n", b"99999999999999999999 + 1\n"],
         [b"0 * 123456789\n0 + 0\n", b"007 + 03\n", lines(f"{digits(R.randint(1, 400))} {R.choice('+*')} {digits(R.randint(1, 400))}"
                                                            for _ in range(60))],
         [longsum(plain=True), longsum(lost=True)]),
    Task("percentile", "numbers",
         "The first token on standard input is a comma-separated list of integers from 1 to 100, such as 50,90. Then "
         "follow decimal numbers, separated by whitespace, at most 200000. For each integer p in the list print the "
         "p-th percentile as pP=VALUE with exactly 1 decimal, all on one line, separated by single spaces. The p-th "
         "percentile is the value at position ceil(p * n / 100), counted from 1, in the n sorted numbers. Without any "
         "number print: no data",
         percentile(), [b"50,90\n1 2 3 4 5 6 7 8 9 10\n", b"50\n"],
         [b"1,100\n5.5\n", b"25,50,75\n4 1 3 2\n", b"99 " + lines(R.randint(-900, 900) / 2 for _ in range(1234)),
          b"1,10,95\n" + lines(R.randint(0, 99999) / 4 * 2 for _ in range(30001))],
         [percentile(nearest=False), percentile(low=True)]),
    Task("spiral", "numbers",
         "Standard input holds a table of integers: the same number of columns in every line, separated by single spaces, "
         "at most 200 lines and 200 columns. Print all numbers on one line, separated by single spaces, in spiral order: "
         "start at the top left, go right along the first row, down the last column, left along the last row, up the "
         "first column, and so on inwards.",
         spiral(), [b"1 2 3\n4 5 6\n7 8 9\n", b"1 2\n3 4\n5 6\n"],
         [b"5\n", b"1 2 3 4\n", b"1\n2\n3\n", lines(" ".join(str(R.randint(-99, 99)) for _ in range(7)) for _ in range(20)),
          lines(" ".join(str(i * j) for j in range(50)) for i in range(51))],
         [spiral(left=True), spiral(short=True)]),
    Task("fnv", "numbers",
         "For each line of standard input, without its line feed, compute the 64-bit FNV-1a hash: start with "
         "14695981039346656037, and for every byte first take the exclusive or of the hash and the byte, then multiply "
         "by 1099511628211 modulo 2^64. Print the hash as 16 lower-case hexadecimal digits, a space and the hash modulo "
         "1000 in decimal. Lines can be empty and contain any bytes except line feeds.",
         fnv(), [b"hello\n", b"a\n\nabc"],
         [b"", b"\n", b"\x80\xff\x00z\n", b"x" * 5000 + b"\n", b"\n".join(w.encode() for w in WORDS[:900]) + b"\n"],
         [fnv(signed=True), fnv(plain=True)]),
    Task("dates", "time",
         "Each line of standard input has two dates as YYYY-MM-DD, separated by a space, in the Gregorian calendar with "
         "years from 1600 to 9999. Print the number of days between them, never negative, a space and the English name "
         "of the weekday of the second date. If one of them does not exist, such as 2023-02-29, print: bad date",
         dates(), [b"2024-02-28 2024-03-01\n2023-02-29 2023-03-01\n", b"2027-01-01 2026-12-31\n"],
         [b"1900-02-28 1900-03-01\n2000-02-28 2000-03-01\n1600-01-01 9999-12-31\n", b"2024-04-31 2024-05-01\n2024-13-01 2024-01-01\n",
          b"2100-02-29 2100-03-01\n2024-00-10 2024-01-10\n2024-06-15 2024-06-15\n",
          lines(f"{R.randint(1600, 2400)}-{R.randint(1, 12):02}-{R.randint(1, 31):02} {R.randint(1600, 2400)}-{R.randint(1, 12):02}-"
                f"{R.randint(1, 28):02}" for _ in range(300))],
         [dates(julian=True), dates(off=1)]),
    Task("limiter", "time",
         "A rate limiter. The first line of standard input has two integers M and S. Every further line has a time in "
         "seconds, an integer that never decreases, and the name of a client. A request is accepted if fewer than M "
         "requests of the same client were accepted in the last S seconds, that is at times greater than the current "
         "time minus S. Otherwise it is refused. Print the line of each refused request, or the word none if all are "
         "accepted. There are at most 200000 requests.",
         limiter(), [b"2 10\n1 ann\n5 ann\n9 ann\n11 ann\n", b"1 5\n0 bob\n5 bob\n5 eve\n"],
         [b"3 1\n1 a\n1 a\n1 a\n1 a\n2 a\n", b"1 100\n",
          lines(["3 50"] + [f"{i // 3} {R.choice(WORDS[:9])}" for i in range(3000)]),
          lines(["5 7"] + [f"{i // 9} {R.choice(WORDS[:4])}" for i in range(3000)])],
         [limiter(closed=True), limiter(every=True)]),
    Task("table", "text",
         "Each line of standard input is a row of cells separated by semicolons. All rows have the same number of cells, "
         "the first row holds the titles. Print the rows as an aligned table. Every column is as wide as its longest "
         "cell. Separate columns by a space, a vertical bar and a space. Below the titles print a line of hyphens with "
         "-+- between the columns. Cells below the titles that are integers, with an optional minus sign, are aligned to "
         "the right, all others to the left. Remove spaces at the end of each printed line.",
         table(), [b"name;n\nbolt;5\nnut;120\n", b"a;b;c\nlong cell;;-3\n"],
         [b"x\n", b"id;note\n7;ok\n-12;not ok at all\n003;-\n",
          lines(["k;v;w"] + [f"{R.choice(WORDS)};{R.randint(-9999, 99999)};{R.choice(WORDS + ['12', '5x'])}" for _ in range(300)])],
         [table(right=True), table(wide=True)]),
    Task("anagrams", "text",
         "Read words separated by whitespace, made of ASCII letters. Words are anagrams if they have the same letters in "
         "the same numbers, where upper and lower case are equal. Print every group of at least two different words, one "
         "group per line, its words separated by single spaces in the order of their first appearance. Words that differ "
         "only in case are different words, and a repeated word counts once. Print larger groups first, and groups of "
         "equal size by their first word in ASCII order. If there is no such group print the word none.",
         anagrams(), [b"tea eat Ate tan ant dog\n", b"one two\n"],
         [b"", b"a a A\n", b"ab ba AB ab abc cab\n", " ".join("".join(R.choice("abcde") for _ in range(R.randint(1, 4)))
                                                               for _ in range(900)).encode(), " ".join(WORDS).encode()],
         [anagrams(case=True), anagrams(single=True)]),
    Task("quoted", "formats",
         "Read CSV from standard input. Fields are separated by commas. A field can be enclosed in double quotes, and "
         "then it can contain commas, line feeds and doubled double quotes that stand for one. The first record holds "
         "the column names. For each further record print its fields as NAME=VALUE, separated by a semicolon and a space, "
         "and leave out empty fields. Print a line feed inside a field as the two characters \\n. Every record has as "
         "many fields as there are names and at least one that is not empty. Lines end with a line feed.",
         quoted(), [b'id,text\n1,"a, b"\n2,"say ""hi"""\n', b"x,y\n,5\n"],
         [b'a,b\n"1\n2",3\n', b'a\n" pad "\n', b'"na,me",z\n"",1\n"""",","\n', b"a,b,c\n1,,3\n,,x y \n",
          b"p,q\n" + b'"x ""y"" z",plain\n' * 500],
         [quoted(naive=True), quoted(trim=True)]),
    Task("pretty", "formats",
         "Read one JSON value from standard input. It contains only objects, arrays, strings, integers, true, false and "
         "null, and its strings hold only ASCII characters and the escapes \\\" \\\\ \\n \\t. Print it with an indentation of two "
         "spaces per level: every member of an object and every element of an array on its own line, a colon and one "
         "space after each key, commas at the ends of the lines, and empty objects and arrays as {} and []. Print the "
         "members of each object sorted by key. Keep strings and integers as they are. If the input is not valid JSON, "
         "exit with a non-zero status. Nesting is at most 50 deep.",
         pretty(), [b'{"b":[1,2],"a":{}}', b'[true,\n'],
         [b"null\n", b' [ ] ', b'"x\\ny"', b"[1,2,]", b'{"a":1 "b":2}', b"tru", b"", b'{"k":[{"z":null,"a":[[]]},-5,"\\"\\\\"]}',
          *(json.dumps(tree(5)).encode() for _ in range(12))],
         [pretty(kept=True), pretty(spaces=4)]),
    Task("roman", "formats",
         "Read words separated by whitespace. A word of decimal digits is a number: print it as a Roman numeral if it is "
         "from 1 to 3999. Any other word is a Roman numeral in upper-case letters: print its value in decimal if it is "
         "written in the standard way, such as XIV but not XIIII or IC. In all other cases print the word invalid. Print "
         "one line for each word.",
         roman(), [b"1994 XIV XIIII\n", b"0 MMMCMXCIX iv\n"],
         [b"", b"4000 3999 IC VX LL IVI MMMM\n", b"12a I 1 007\n", " ".join(str(i) for i in range(1, 4000, 7)).encode(),
          b"CDXLIV DCCCXC XLIX IXX CMC\n"],
         [roman(loose=True), roman(old=True)]),
    Task("route", "graphs",
         "The first line of standard input has the names of two places. Every further line has the names of two places "
         "and the length of the road between them, an integer from 1 to 1000000. Roads go both ways, and there can be "
         "several between two places. Print the length of the shortest way from the first place to the second, or: no "
         "route. There are at most 20000 places and 200000 roads.",
         route(), [b"a d\na b 1\nb d 5\na c 2\nc d 1\n", b"x y\ny z 4\n"],
         [b"q q\n", b"a b\nb a 7\na b 3\n", graph(50, 90), graph(900, 2600, 10**6), graph(3000, 9000)],
         [route(hops=True), route(oneway=True)]),
    Task("islands", "graphs",
         "Standard input is a map of lines with equal length, made of # for land and . for water, at most 1000 lines of "
         "1000 characters. Two pieces of land belong to the same island if they touch on a side, not only on a corner. "
         "Print the number of islands, a space and the size of the largest one. Without land print: 0 0",
         islands(), [b"##.\n..#\n#.#\n", b"..\n"],
         [b"#\n", b"", b"#.#\n.#.\n#.#\n", grid(40, 60, .55), grid(300, 300, .6), grid(200, 500, 1)],
         [islands(diagonal=True), islands(count=True)]),
    Task("edits", "graphs",
         "Standard input has two lines of at most 2000 printable ASCII characters each, and both can be empty. Print the "
         "smallest number of single-character insertions, deletions and replacements that turn the first line into the "
         "second.",
         edits(), [b"kitten\nsitting\n", b"abc\n\n"],
         [b"\n\n", b"ab\nba\n", b"same\nsame\n", b"intention\nexecution", lines("".join(R.choice("abcd") for _ in range(700))
                                                                                  for _ in range(2))],
         [edits(swap=True), edits(free=True)]),
    Task("huffman", "graphs",
         "Read all bytes of standard input, at most 10 MiB. Print the total number of bits that an optimal prefix code "
         "(a Huffman code) for these bytes needs for the whole input, without the code table, a space and the number of "
         "different bytes. If all bytes are equal, each needs one bit. Empty input gives: 0 0",
         huffman(), [b"abracadabra", b"zzz"],
         [b"", b"ab", bytes(range(256)) * 3, " ".join(WORDS[:2000]).encode(), b"a" * 1000 + b"b" * 10 + b"c" * 9 + b"d"],
         [huffman(fixed=True), huffman(lone=True)]),
    Task("order", "changes",
         "Each line of standard input names a task, followed by a colon and the names of the tasks that must be done "
         "before it, separated by spaces. A task that is only named after a colon needs nothing. Every task has at most "
         "one line. Print all tasks, one per line, in an order that respects these rules. Whenever several tasks are "
         "possible, take the one whose name comes first in ASCII order. If the tasks depend on each other in a circle, "
         "print only the word cycle. There are at most 20000 tasks.",
         order(False), [b"cake: eggs oven\noven:\neggs: shop\n", b"a: b\nb: a\n"],
         [b"x:\n", b"b: a\nc: a\nd: b c\n", b"a: a\n", b"z: y y\nq:\n",
          lines(f"{w}: {' '.join(R.sample(WORDS[:i], min(i, R.randint(0, 3))))}" for i, w in enumerate(dict.fromkeys(WORDS[:900])))],
         [order(False, late=True), order(False, partial=True)], then=(
             "Change the program. Any number of tasks can now be done at the same time. Print the tasks in rounds, one "
             "line per round, names separated by single spaces in ASCII order: the first round has all tasks that need "
             "nothing, each further round all tasks that became possible through the round before it.",
             order(True), [b"cake: eggs oven\noven:\neggs: shop\n", b"a: b\nb: a\n"],
             [b"x:\n", b"b: a\nc: a\nd: b c\n", b"a: b\nb: a\nc:\n",
              lines(f"{w}: {' '.join(R.sample(WORDS[:i], min(i, R.randint(0, 2))))}" for i, w in enumerate(dict.fromkeys(WORDS[:700])))],
             [order(False), order(True, partial=True)])),
    Task("bank", "changes",
         "Read commands from standard input, one per line. open NAME creates an account with 0, or prints exists NAME if "
         "there is one. pay NAME N adds N to it. move FROM TO N moves N between two accounts, or prints refused FROM and "
         "changes nothing if FROM has less than N. pay and move print unknown NAME for the first account that does not "
         "exist, and change nothing. report prints every account as a name, a space and the amount, sorted by name. N is "
         "an integer from 1 to 1000000. All lines are valid.",
         bank(False), [b"open ann\npay ann 50\nopen bob\nmove ann bob 20\nreport\n", b"move a b 1\nopen a\nmove a b 1\nopen a\nmove a a 1\n"],
         [b"", b"report\n", b"open x\npay x 5\nmove x x 5\nmove x y 9\nreport\n", accounts(300, False), accounts(3000, False)],
         [bank(False, overdraw=True)], then=(
             "Change the program. A new command history NAME prints the last three payments that changed the account, oldest "
             "first, fewer if there are fewer. Each is a line with two spaces, then +N for money that came in or -N for "
             "money that went out, then for a move a space and the name of the other account. A move from an account to "
             "itself counts once, as +N and its own name. Without any payment print two spaces and the word empty. For an "
             "account that does not exist print unknown NAME.",
             bank(True), [b"open a\nopen b\npay a 9\nmove a b 4\nhistory a\nhistory b\n", b"open c\nhistory c\nhistory d\n"],
             [b"open a\npay a 1\npay a 2\npay a 3\npay a 4\nhistory a\nreport\n", b"open a\npay a 5\nmove a a 2\nmove a z 2\nhistory a\n",
              accounts(300, True), accounts(2000, True)],
             [bank(True, silent=True), bank(True, overdraw=True)])),
    Task("cache", "changes",
         "Simulate a cache that holds at most N entries. The first line of standard input is N, from 1 to 10000. Then "
         "follow commands. put KEY VALUE stores a value and replaces an earlier one. If there are then more than N "
         "entries, the one that was not used for the longest time is removed. get KEY prints the value, or the word miss. "
         "Both put and a successful get use the entry. Keys and values are words without spaces. There are at most 200000 "
         "commands.",
         cache(False), [b"2\nput a 1\nput b 2\nget a\nput c 3\nget b\nget a\n", b"1\nget x\n"],
         [b"1\nput a 1\nput a 2\nget a\nput b 3\nget a\nget b\n", requests(5, 400, 12, False), requests(100, 20000, 180, False),
          requests(1, 100, 3, False)],
         [cache(False, fifo=True)], then=(
             "Change the program. When an entry is removed, print the word drop, a space and its key. A new command stats "
             "prints four values separated by spaces: the number of successful gets so far, the number of misses, the "
             "number of removed entries, and the share of successful gets among all gets in percent, rounded down, with a "
             "percent sign, or 0% if there was no get.",
             cache(True), [b"1\nput a 1\nput b 2\nget b\nget a\nstats\n", b"3\nstats\n"],
             [requests(5, 400, 12, True), requests(50, 9000, 90, True), b"2\nput a 1\nput a 2\nput b 1\nstats\nget b\nstats\n"],
             [cache(True, fifo=True), cache(True, every=True)])),
    Task("life", "changes",
         "Conway's Game of Life. The first line of standard input is the number of steps, from 0 to 200. The rest is the "
         "start, lines of equal length made of # for living and . for dead cells, at most 100 lines of 100 cells. In each "
         "step a cell lives if it has exactly three living neighbours among the eight around it, or if it lives and has "
         "exactly two. Cells outside the field are always dead. Print the field after the last step.",
         life(False), [b"1\n.....\n..#..\n..#..\n..#..\n.....\n", b"2\n##\n##\n"],
         [b"0\n#.\n", b"3\n#\n", b"5\n" + grid(12, 9, .4), b"40\n" + grid(30, 41, .35), b"1\n###\n###\n###\n"],
         [life(False, seven=True), life(False, edge=True)], then=(
             "Change the program. The field now has no border: the cells at the left edge are neighbours of those at the "
             "right edge, and the top of the bottom. The field has at least 3 lines and 3 columns. After the field print "
             "one more line with the number of living cells.",
             life(True), [b"4\n.#...\n..#..\n###..\n.....\n.....\n", b"0\n...\n.#.\n...\n"],
             [b"7\n" + grid(5, 6, .4), b"30\n" + grid(20, 33, .3), b"1\n###\n...\n...\n"],
             [life(True, seven=True), lambda d: life(False)(d) + b"%d\n" % life(False)(d).count(b"#")])),
    Task("machine", "changes",
         "Run a program for a small machine with the registers a, b, c and d, which start at 0. Standard input has one "
         "instruction per line. X is a register, V a register or an integer. set X V, add X V and mul X V change X. mod X V "
         "sets X to the remainder after division by the absolute value of V, never negative. jump V goes V instructions "
         "forward, or back if V is negative. jpos V W does so by W if V is greater than 0. out V prints V on its own line. "
         "The machine stops when it leaves the program. If V is 0 in mod, or if an instruction is not one of these, exit "
         "with a non-zero status when it is executed. All values fit a signed 64-bit integer. A run has at most 3000000 "
         "steps.",
         machine(False), [COUNT, b"set b 7\nmod b 0\n"],
         [b"", b"jump 2\nbad\nout 5\n", b"out 3\nret\n", b"out 1\nbad\n", b"set a -7\nmod a -3\nout a\njump -99\n", b"set c 700000\nadd d c\nmod d 1000\nadd c -1\njpos c -3\nout d\n",
          b"set a 3\njpos a 2\nout 1\nout 2\nset a 0\njpos a -3\nmul a a\nout a\n"],
         [machine(False, eager=True), machine(True)], then=(
             "Change the program. call V goes to instruction number V of the program, counted from 1, and remembers the "
             "place after the call. ret goes back to the place remembered last and forgets it. If there is none, ret stops "
             "the machine normally. At most 1000 calls can be open. One more exits with a non-zero status.",
             machine(True), [NESTED, b"out 1\nret\nout 2\n"],
             [b"call 1\n", b"set a 900\ncall 4\nret\njpos a 2\nret\nadd a -1\ncall 4\nret\n", b"call 99\n",
              b"set a 60\ncall 4\nret\nout a\nadd a -1\njpos a 2\nret\ncall 4\nret\n", b"bad\n"],
             [machine(True, shallow=True), machine(False)])),
    Task("shapes", "changes",
         "Each line of standard input is a shape: circle R, rect A B or triangle A B C with the lengths of its sides. "
         "Lengths are positive decimal numbers up to 1000, and every triangle is possible. For each shape print its kind, "
         "its area and its perimeter, separated by spaces. Then print largest and the kind of the first shape with the "
         "largest area, and last total and the sum of all areas. Print all numbers with exactly 3 decimals. Without any "
         "shape print only the line total 0.000.",
         shapes(False), [b"rect 2 3.5\ncircle 1\n", b"triangle 3 4 5\n"],
         [b"", b"rect 2 3\nrect 3 2\ncircle 0.5\n", figures(40, False), figures(900, False)],
         [shapes(False, bare=True), shapes(False, first=True)], then=(
             "Change the program. Two new commands act on all shapes read so far: scale K multiplies every length by K, and "
             "sort puts the shapes into the order of their areas, smallest first, keeping the order of equal ones. Print "
             "the shapes after all input is read, as before.",
             shapes(True), [b"rect 2 3\nscale 2\ncircle 1\nsort\n", b"circle 1\nrect 1 1\n"],
             [figures(60, True), figures(700, True), b"rect 2 2\nrect 1 4\nsort\n", b"sort\nscale 3\n"],
             [shapes(True, bare=True), lambda d: shapes(True)(d.replace(b"sort", b"scale 1"))])),
    Task("events", "changes",
         "Each line of standard input is a busy time of one day as HH:MM-HH:MM, from 00:00 to 23:59, and the end is later "
         "than the start. Merge times that overlap or touch. Print the merged times in order, each as HH:MM-HH:MM, a space "
         "and its length in minutes. There are at most 10000 lines.",
         events(False), [b"09:00-10:00\n09:30-11:00\n13:00-13:05\n", b"10:00-11:00\n08:00-10:00\n"],
         [b"", b"00:00-23:59\n05:00-06:00\n", busy(5), busy(12), busy(40)],
         [events(False, strict_end=True), events(False, unsorted=True)], then=(
             "Change the program. After the merged times print free and the number of minutes of the day, 00:00 to 24:00, "
             "that are not covered. If there is free time, print one more line: longest and the longest free time as "
             "HH:MM-HH:MM. On a tie take the earliest. The end of the day is 24:00.",
             events(True), [b"09:00-10:00\n09:30-11:00\n", b"00:00-12:00\n"],
             [b"", b"01:00-23:00\n", b"12:00-13:00\n08:00-12:00\n", busy(4), busy(9), b"06:00-12:00\n18:00-23:59\n"],
             [events(True, strict_end=True), events(True, unsorted=True)])),
]


if __name__ == "__main__":
    prove(HELDOUT2)
