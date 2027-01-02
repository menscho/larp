"""Twelve small programs with independent graders.

Every task has one brief for all languages, two public examples, hidden cases
and wrong variants of its model. `python bench/agents/tasks.py` proves that the
hidden cases reject each wrong variant. A model returns the exact output, or
None if the program must exit with a non-zero status.
"""
import math
import random
import re

BIG = 2**64 - 1


def lines(rows):
    return "".join(f"{r}\n" for r in rows).encode()


def whole(token, low=0, high=BIG):
    if not re.fullmatch(rb"-?[0-9]+", token):
        raise ValueError
    v = int(token)
    if not low <= v <= high or token.startswith(b"-") and low == 0:
        raise ValueError
    return v


def strict(f):
    """A model that raises ValueError for input it must refuse."""
    def go(data):
        try:
            return f(data)
        except ValueError:
            return None
    return go


# --- numeric ----------------------------------------------------------------
def collatz_model(last=False, base=0):
    def go(data):
        n, best, steps = int(data), 1, base
        for start in range(1, n + 1):
            x, k = start, base
            while x != 1:
                x = x // 2 if x % 2 == 0 else 3 * x + 1
                k += 1
            if k > steps or last and k == steps:
                best, steps = start, k
        return b"%d %d\n" % (best, steps)
    return go


def moments(sample=False, cut=False):
    @strict
    def go(data):
        xs = []
        for t in data.split():
            if not re.fullmatch(rb"-?[0-9]+(\.[0-9]+)?([eE][-+]?[0-9]+)?", t):
                raise ValueError
            xs.append(float(t))
        if not xs:
            return b"no data\n"
        mean = math.fsum(xs) / len(xs)
        size = max(len(xs) - sample, 1)
        dev = math.sqrt(math.fsum((x - mean) ** 2 for x in xs) / size)
        for v in (mean, dev):
            assert abs(abs(v) * 1000 % 1 - .5) > 1e-6, "a case rounds on a tie"
        if cut:
            return b"%d\n%s\n%s\n" % (len(xs), *(str(int(v * 1000) / 1000).encode() for v in (mean, dev)))
        return b"%d\n%.3f\n%.3f\n" % (len(xs), mean, dev)
    return go


# --- streams ----------------------------------------------------------------
def latency(strictly=False, zeros=False, lenient=False):
    @strict
    def go(data):
        xs = []
        for t in data.split():
            try:
                xs.append(whole(t))
            except ValueError:
                if not lenient:
                    raise
        if not xs and not zeros:
            return b"no samples\n"
        return lines([len(xs), sum(x > 200 if strictly else x >= 200 for x in xs), max(xs, default=0)])
    return go


def longest(last=False, keep=False):
    def go(data):
        rows = data.split(b"\n")
        if rows[-1] == b"":
            rows.pop()
        best, where = 0, 0
        for i, row in enumerate(rows, 1):
            n = len(row) if keep else len(row.removesuffix(b"\r"))
            if n > best or where == 0 or last and n == best:
                best, where = n, i
        return b"%d %d\n" % (best, where)
    return go


# --- buffers ----------------------------------------------------------------
def middle(upper=False, count=False):
    @strict
    def go(data):
        xs = sorted(whole(t, -2**63, 2**63 - 1) for t in data.split())
        if not xs:
            raise ValueError
        return b"%d %d\n" % (xs[len(xs) // 2 if upper else (len(xs) - 1) // 2], len(xs) if count else len(set(xs)))
    return go


def life(wrap=True, place=False):
    def go(data):
        head, *rows = data.decode().split("\n")
        w, h, n = map(int, head.split())
        grid = [list(r[:w]) for r in rows[:h]]
        for _ in range(n):
            old = [r[:] for r in grid]
            read = grid if place else old
            for y in range(h):
                for x in range(w):
                    k = 0
                    for dy in (-1, 0, 1):
                        for dx in (-1, 0, 1):
                            if (dx or dy) and (wrap or 0 <= x + dx < w and 0 <= y + dy < h):
                                k += read[(y + dy) % h][(x + dx) % w] == "#"
                    grid[y][x] = "#" if k == 3 or k == 2 and old[y][x] == "#" else "."
        return lines("".join(r) for r in grid)
    return go


# --- keys -------------------------------------------------------------------
def frequent(alphabetic=False, fold=False):
    def go(data):
        counts = {}
        for w in data.split():
            w = w.lower() if fold else w
            counts[w] = counts.get(w, 0) + 1
        rows = sorted(counts.items(), key=(lambda p: (-p[1], p[0])) if alphabetic else lambda p: -p[1])
        return b"".join(b"%s %d\n" % r for r in rows[:5])
    return go


def totals(order=False, lenient=False):
    @strict
    def go(data):
        sums = {}
        for row in data.splitlines():
            parts = row.split()
            if not parts:
                continue
            if len(parts) != 2:
                if lenient:
                    continue
                raise ValueError
            sums[parts[0]] = sums.get(parts[0], 0) + whole(parts[1], -2**63, 2**63 - 1)
        rows = sorted(sums.items()) if order else sums.items()
        return b"".join(b"%s %d\n" % r for r in rows) + b"total %d\n" % sum(sums.values())
    return go


# --- changes ----------------------------------------------------------------
def machine(undo, redo=False, silent=False):
    @strict
    def go(data):
        v, past, out = 0, [], []
        for row in data.splitlines():
            p = row.split()
            if not p:
                continue
            if undo and p == [b"undo"]:
                if past:
                    v = past[0] if redo else past.pop()
            elif len(p) == 2 and p[0] in (b"add", b"sub", b"mul"):
                x = whole(p[1], -2**31, 2**31 - 1)
                past.append(v)
                v = v + x if p[0] == b"add" else v - x if p[0] == b"sub" else v * x
                if undo and not -2**63 <= v < 2**63:
                    if silent:
                        v = (v + 2**63) % 2**64 - 2**63
                    else:
                        raise ValueError
            else:
                raise ValueError
            out.append(v)
        return lines(out)
    return go


def stock(second, negative=False, unknown=False):
    def go(data):
        have, out = {}, []
        for row in data.splitlines():
            p = row.split()
            if p[0] == b"in":
                have[p[1]] = have.get(p[1], 0) + int(p[2])
            elif p[0] == b"out":
                n = have.get(p[1], 0) - int(p[2])
                if second and n < 0 and not negative:
                    out.append(b"short %s" % p[1])
                    if unknown:
                        have.setdefault(p[1], 0)
                else:
                    have[p[1]] = n
            elif p[0] == b"show":
                out.append(b"%s %d" % (p[1], have.get(p[1], 0)))
            elif p[0] == b"list":
                out += [b"%s %d" % kv for kv in have.items()]
        return b"".join(r + b"\n" for r in out)
    return go


# --- hard for a language without recursion or a heap ------------------------
def formula(flat=False, right=False):
    @strict
    def go(data):
        t = re.findall(rb"\d+|[-+*()]|\S", data)
        pos = 0

        # An explicit stack: 1000 levels exceed Python's default recursion.
        def prec(op):
            return 1 if flat or op in b"+-" else 2
        nums, ops, need = [], [], True

        def reduce():
            op, b, a = ops.pop(), nums.pop(), nums.pop()
            nums.append(a + b if op == b"+" else a - b if op == b"-" else a * b)
        for x in t:
            if x.isdigit():
                if not need:
                    raise ValueError
                nums.append(int(x))
                need = False
            elif x == b"(":
                if not need:
                    raise ValueError
                ops.append(x)
            elif x == b")":
                if need:
                    raise ValueError
                while ops and ops[-1] != b"(":
                    reduce()
                if not ops:
                    raise ValueError
                ops.pop()
            elif x in (b"+", b"-", b"*"):
                if need:
                    raise ValueError
                while ops and ops[-1] != b"(" and (prec(ops[-1]) > prec(x) or prec(ops[-1]) == prec(x) and not right):
                    reduce()
                ops.append(x)
                need = True
            else:
                raise ValueError
        if need:
            raise ValueError
        while ops:
            if ops[-1] == b"(":
                raise ValueError
            reduce()
        return b"%d\n" % nums[0]
    return go


def backwards(drop=False, glue=False):
    def go(data):
        rows = data.split(b"\n")
        if rows[-1] == b"":
            rows.pop()
        if drop:
            rows = [r for r in rows if r]
        out = b"\n".join(reversed(rows))
        return out + b"\n" * bool(rows and not glue)
    return go


class Task:
    def __init__(self, name, kind, brief, model, examples, hidden, wrong, then=None):
        self.name, self.kind, self.brief, self.model = name, kind, brief, model
        self.examples, self.hidden, self.wrong, self.then = examples, hidden, wrong, then


def integers(seed, n, low, high):
    rng = random.Random(seed)
    return lines(rng.randint(low, high) for _ in range(n))


def words(seed, n, pool):
    r = random.Random(seed)
    names = ["".join(r.choices("abcdefgh", k=r.randint(1, 9))) for _ in range(pool)]
    return r, names, [r.choice(names) for _ in range(n)]


def formulas():
    r = random.Random(5)
    def make(d):
        if d == 0 or r.random() < .2:
            return str(r.randrange(20))
        a, b = make(d - 1), make(d - 1)
        text = f"{a}{r.choice(['+', '-', '*', ' + ', ' - '])}{b}"
        return f"({text})" if r.random() < .5 else text
    return [make(4).encode() + b"\n" for _ in range(12)]


def grids():
    r = random.Random(9)
    out = []
    for w, h, n in ((5, 4, 1), (8, 8, 7), (64, 64, 20), (3, 7, 2)):
        rows = ["".join(r.choice(".#.") for _ in range(w)) for _ in range(h)]
        out.append(f"{w} {h} {n}\n".encode() + "\n".join(rows).encode() + b"\n")
    return out


def commands(seed, n, kind):
    r = random.Random(seed)
    if kind == "undo":
        return lines(r.choice(["undo", "undo", f"add {r.randint(-99, 99)}", f"sub {r.randint(0, 99)}",
                               f"mul {r.randint(-3, 3)}"]) for _ in range(n))
    names = ["nut", "bolt", "gear", "cog", "pin"]
    return lines(r.choice([f"in {r.choice(names)} {r.randrange(9)}", f"out {r.choice(names)} {r.randrange(9)}",
                           f"show {r.choice(names)}"] + ["list"] * (kind == "list")) for _ in range(n))


R, NAMES, TEXT = words(3, 40000, 3000)
TASKS = [
    Task("collatz", "numeric",
         "Read one integer n from standard input, 1 <= n <= 1000000. The Collatz rule turns an even x into x/2 and an "
         "odd x into 3x+1. Among the starting values 1 to n, find the one that needs the most steps to reach 1. Print "
         "that starting value and its number of steps, separated by one space. On a tie take the smallest start.",
         collatz_model(), [b"10\n", b"1\n"], [b"2\n", b"19\n", b"27\n", b"1000", b"20000\n"],
         [collatz_model(last=True), collatz_model(base=1)]),
    Task("deviation", "numeric",
         "Read whitespace-separated decimal numbers from standard input. They can have a minus sign, a fraction and an "
         "exponent, such as -2.5e3. Print three lines: how many there are, their mean and their population standard "
         "deviation, the last two with exactly 3 decimals. Without any number print the line: no data. If a token is "
         "not a number, exit with a non-zero status.",
         moments(), [b"1 2 3 4\n", b""],
         [b"5", b"2.5 -2.5 1e1\n", b"0.1 0.2 0.3 0.7\r\n", b"1 two 3", b" \n", b"1e2 -1E2 3.25 4 4 4 9\n",
          lines(f"{i * .37:.2f}" for i in range(999))],
         [moments(sample=True), moments(cut=True)]),
    Task("latency", "stream",
         "Read whitespace-separated unsigned 64-bit decimal integers from standard input. If there are none, print the "
         "line: no samples. Otherwise print three lines: how many there were, how many are at least 200, and the "
         "largest. If any token is malformed or too large, exit with a non-zero status.",
         latency(), [b"199 200 200 201\n", b""],
         [b" \r\n\t", b"200", b"0", b"00200", b"%d" % BIG, b"%d" % (BIG + 1), b"-1", b"12x", b"1 2 3 x",
          b"7\r\n900\r\n", b"5 " * 5000 + b"200"],
         [latency(strictly=True), latency(zeros=True), latency(lenient=True)]),
    Task("longest", "stream",
         "Read text from standard input. Lines end with LF or CRLF, the last one may have no ending. Print the length "
         "in bytes of the longest line, without its ending, and its number counted from 1, separated by one space. On "
         "a tie take the first. For empty input print: 0 0. Lines have at most 60000 bytes.",
         longest(), [b"ab\nabcd\nxyz\n", b""],
         [b"\n", b"\n\n", b"a\r\nbb\r\ncc\n", b"abc", b"abc\r\nabcd", "é\nab\nx\n".encode(), b"q" * 60000 + b"\nq\n",
          b"a\n" * 30000 + b"bcd"],
         [longest(last=True), longest(keep=True)]),
    Task("median", "buffer",
         "Read whitespace-separated signed 64-bit integers from standard input, at most 200000 of them. Print the "
         "median and the number of distinct values, separated by one space. For an even count the median is the lower "
         "of the two middle values. Exit with a non-zero status if there is no number or a token is malformed.",
         middle(), [b"5 1 3 3\n", b"-7\n"],
         [b"", b"2 1", b"-1 -2 -3 -4 -4", b"9223372036854775807 -9223372036854775808", b"1 2 z",
          integers(1, 20001, -500, 500), integers(2, 200000, -2**63, 2**63 - 1),
          b"-363\n" * 20001, b"-8180183305176764472\n" * 200000],
         [middle(upper=True), middle(count=True)]),
    Task("life", "buffer",
         "Conway's Game of Life on a torus. The first line of standard input has three integers W H N, with W and H "
         "from 3 to 64 and N up to 100. Then follow H lines of W characters, # for a live and . for a dead cell. The "
         "grid wraps around at all edges. A live cell with 2 or 3 live neighbors lives on, a dead cell with exactly 3 "
         "becomes alive, all others are dead. Print the H lines of the grid after N generations.",
         life(), [b"5 5 1\n.....\n..#..\n..#..\n..#..\n.....\n", b"4 3 0\n#..#\n....\n.##.\n"], grids(),
         [life(wrap=False), life(place=True)]),
    Task("frequent", "keys",
         "Read words separated by spaces and line feeds from standard input. Print the 5 most frequent words, one per "
         "line, each followed by a space and its count, highest count first. Words with equal counts appear in the "
         "order of their first occurrence in the input. With fewer than 5 distinct words print all. Upper and lower "
         "case differ. There are at most 100000 distinct words of at most 64 bytes.",
         frequent(), [b"b a b c a b\n", b"one\n"],
         [b"", b"z y x w v u t\n", b"A a A b B b a\n", " ".join(TEXT).encode(),
          " ".join(f"w{i % 70001}" for i in range(150000)).encode()],
         [frequent(alphabetic=True), frequent(fold=True)]),
    Task("totals", "keys",
         "Each line of standard input has a name and a signed 64-bit integer, separated by spaces. Ignore empty lines. "
         "Print each name once, in order of first appearance, followed by a space and the sum of its numbers. Then "
         "print a last line with the word total and the sum of all numbers. If a line does not have exactly two fields "
         "or its second field is not an integer, exit with a non-zero status. There are at most 50000 names of at most "
         "40 bytes and no sum overflows.",
         totals(), [b"ann 5\nbob -2\nann 1\n", b"x 1\ny\n"],
         [b"", b"\n\na 1\n\n", b"zed 4\nann 6\n", b"a 1 2\n", b"a 1x\n", b"a  7  \nb 0",
          lines(f"{w} {len(w) * 7 - 30}" for w in TEXT[:20000])],
         [totals(order=True), totals(lenient=True)]),
    Task("undo", "change",
         "An accumulator starts at 0. Each line of standard input is a command: add X, sub X or mul X, where X is a "
         "signed 32-bit integer. After every command print the accumulator on its own line. Ignore empty lines. Exit "
         "with a non-zero status for any other line.",
         machine(False), [b"add 5\nmul -3\nsub 1\n", b"div 2\n"],
         [b"", b"add 1\nundo\n", b"add 1\n\nadd 2", b"add\n", b"add 1 2\n", b"mul x\n", b"sub -2147483648\n"],
         [machine(True, redo=True)], then=(
             "Change the program. A new command undo, without a number, restores the accumulator to its value before "
             "the last command that has not been undone, and has no effect if there is none. It also prints the "
             "accumulator. There are at most 10000 commands. In addition, if a result does not fit a signed 64-bit "
             "integer, exit with a non-zero status.",
             machine(True), [b"add 5\nmul 2\nundo\nundo\nundo\n", b"add 2147483647\nmul 2147483647\nmul 2147483647\n"],
             [commands(1, 200, "undo"), commands(2, 9000, "undo"), b"undo\nadd 4\nundo 1\n", b"undo\n",
              b"add 2147483647\nmul -2147483648\nmul 2\nsub 1\n", b"add 3\nundo\nmul 9\nadd 1\nundo\n"],
             [machine(True, redo=True), machine(True, silent=True)])),
    Task("stock", "change",
         "A warehouse program reads commands from standard input, one per line: in NAME N adds N pieces, out NAME N "
         "removes N pieces, show NAME prints the name, a space and the current number. Unknown names have 0 pieces. "
         "Numbers can become negative. N is from 0 to 1000000. There are at most 20000 different names of at most 30 "
         "letters. All lines are valid.",
         stock(False), [b"in nut 5\nout nut 7\nshow nut\n", b"show bolt\n"],
         [commands(3, 300, "stock"), b"", lines(f"in {w} 2\nshow {w}" for w in TEXT[:3000])],
         [stock(True)], then=(
             "Change the program. An out command that would make a number negative must leave it unchanged and print "
             "the word short, a space and the name. A new command list prints every name that ever had a successful in "
             "or out command, in the order of its first one, each on a line with a space and the number.",
             stock(True), [b"in nut 5\nout nut 7\nlist\n", b"out bolt 1\nout cog 0\nlist\n"],
             [commands(4, 400, "list"), commands(5, 50, "list"), b"list\n", b"out a 2\nin b 1\nin a 1\nlist\n"],
             [stock(True, negative=True), stock(True, unknown=True)])),
    Task("formula", "adverse",
         "Read one line with an arithmetic expression of non-negative decimal integers, the operators + - * with the "
         "usual precedence, left to right, parentheses nested up to 1000 deep, and optional spaces. There is no unary "
         "minus. Print its value. All intermediate values fit a signed 64-bit integer. Exit with a non-zero status if "
         "the expression is malformed or empty. The line has at most 100000 bytes.",
         formula(), [b"2*(3+4)-5\n", b"(1+\n"],
         [*formulas(), b"10-3-2\n", b"7", b"\n", b"()\n", b"1 2\n", b"2 * 3 )\n", b"*3\n", b"4+-1\n", b"1a\n",
          b"(" * 1000 + b"5" + b"+1)" * 1000 + b"\n", b"1+" * 30000 + b"1\n"],
         [formula(flat=True), formula(right=True)]),
    Task("backwards", "adverse",
         "Print the lines of standard input in reverse order. The last line may have no line feed. End every printed "
         "line with a line feed. The input has at most 16 MiB and 1000000 lines. Lines can be empty and can have any "
         "length.",
         backwards(), [b"a\nbb\nc\n", b"x\n\ny"],
         [b"", b"\n", b"\n\n", b"one", b"q" * 100000 + b"\nz\n", lines(f"{i} " + "v" * (i % 50) for i in range(200000))],
         [backwards(drop=True), backwards(glue=True)]),
]


def prove(tasks):
    for task in tasks:
        for model, cases, wrong in [(task.model, task.examples + task.hidden, task.wrong)] + (
                [(task.then[1], task.then[2] + task.then[3], task.then[4])] if task.then else []):
            right = [model(c) for c in cases]
            for i, bad in enumerate(wrong):
                assert any(bad(c) != r for c, r in zip(cases, right)), f"{task.name}: wrong variant {i} passes"
        print(f"{task.name:10} {len(task.examples) + len(task.hidden):3} cases, {len(task.wrong)} wrong variants rejected")


if __name__ == "__main__":
    cases = next(t.hidden for t in TASKS if t.name == "median")
    assert len(set(cases[5].split())) == 1001
    assert len(set(cases[6].split())) > 199000
    prove(TASKS)
