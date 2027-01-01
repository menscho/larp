"""Twenty-four held-out programs, written before the language was tuned.

Same structure as tasks.py. Nobody tunes the language, its card or its messages
on these. They are only for the comparison at a milestone.
`python bench/agents/heldout.py` proves that the hidden cases reject each wrong
variant.
"""
from collections import deque
from itertools import permutations
import random
import re
import zlib

from tasks import Task, lines, prove, strict, whole

I64 = (-2**63, 2**63 - 1)


def text_lines(data):
    rows = data.split(b"\n")
    if rows[-1] == b"":
        rows.pop()
    return rows


# --- numbers ----------------------------------------------------------------
def primes(one=False, below=False):
    def go(data):
        n = int(data)
        top = n if below else n + 1
        mark = bytearray([1]) * max(top, 2)
        mark[0] = 0
        mark[1] = one
        for i in range(2, int(top**.5) + 1):
            if mark[i]:
                mark[i * i::i] = bytes(len(range(i * i, len(mark), i)))
        mark = mark[:max(top, 0)]
        return b"%d %d\n" % (sum(mark), mark.rfind(1)) if any(mark) else b"0 none\n"
    return go


def coins(greedy=False, once=False):
    def go(data):
        amount, *values = map(int, data.split())
        best = [0] + [None] * amount
        if greedy:
            left, n = amount, 0
            for v in sorted(values, reverse=True):
                n, left = n + left // v, left % v
            return b"impossible\n" if left else b"%d\n" % n
        if once:
            for v in values:
                for a in range(amount, v - 1, -1):
                    if best[a - v] is not None and (best[a] is None or best[a - v] + 1 < best[a]):
                        best[a] = best[a - v] + 1
        else:
            for a in range(1, amount + 1):
                best[a] = min((best[a - v] + 1 for v in values if v <= a and best[a - v] is not None), default=None)
        return b"impossible\n" if best[amount] is None else b"%d\n" % best[amount]
    return go


def rebase(upper=False, lenient=False):
    digits = "0123456789abcdefghijklmnopqrstuvwxyz"

    def go(data):
        out = []
        for row in data.decode().splitlines():
            number, a, b = row.split()
            try:
                if not lenient and any(digits.find(c) < 0 for c in number):
                    raise ValueError
                v = int(number, int(a))
            except ValueError:
                out.append("invalid")
                continue
            s = ""
            while v or not s:
                v, d = divmod(v, int(b))
                s = digits[d] + s
            out.append(s.upper() if upper else s)
        return lines(out)
    return go


# --- streams ----------------------------------------------------------------
def climb(equal=False, last=False):
    @strict
    def go(data):
        xs = [whole(t, *I64) for t in data.split()]
        if not xs:
            return b"empty\n"
        best, first, size, start = 0, 0, 0, 0
        for i, x in enumerate(xs):
            if i and (x > xs[i - 1] or equal and x == xs[i - 1]):
                size += 1
            else:
                size, start = 1, x
            if size > best or last and size == best:
                best, first = size, start
        return b"%d %d\n" % (best, first)
    return go


def window(early=False, whole_sum=False):
    def go(data):
        k, *xs = data.split()
        k, xs = int(k), [float(x) for x in xs]
        out = []
        for i in range(0 if early else k - 1, len(xs)):
            part = xs[max(0, i - k + 1):i + 1]
            v = sum(part) / (1 if whole_sum else len(part))
            assert abs(abs(v) * 100 % 1 - .5) > 1e-6 and (abs(v) >= .005 or v == 0), "a case rounds on a tie"
            out.append("%.2f" % v)
        return lines(out)
    return go


def checksum(swapped=False, short=False):
    def go(data):
        v = zlib.adler32(data)
        if swapped:
            v = (v & 65535) << 16 | v >> 16
        return b"%d %s\n" % (len(data), (b"%x" if short else b"%08x") % v)
    return go


# --- text -------------------------------------------------------------------
def wrap(tight=False, cut=False):
    def go(data):
        head, _, body = data.partition(b"\n")
        width, out, row = int(head), [], b""
        for w in body.split():
            if cut:
                w = w[:width]
            if row and len(row) + 1 + len(w) > width - tight:
                out.append(row)
                row = w
            else:
                row = row + b" " + w if row else w
        return b"".join(r + b"\n" for r in out + [row] * bool(row))
    return go


def squeeze(ones=False, across=False):
    def go(data):
        out = []
        for row in text_lines(data):
            runs = re.findall(rb"((.)\2*)", row) if not across else [(r[:9], c) for r, c in re.findall(rb"((.)\2*)", row)]
            out.append(b"".join(b"%d%s" % (len(r), c) if ones or len(r) > 1 else c for r, c in runs))
        return b"".join(r + b"\n" for r in out)
    return go


def mirror(case=False, digits=False):
    def go(data):
        out = []
        for row in text_lines(data):
            s = bytes(c for c in row if chr(c).isascii() and (chr(c).isalpha() or not digits and chr(c).isdigit()))
            s = s if case else s.lower()
            out.append("yes" if s == s[::-1] else "no")
        return lines(out)
    return go


# --- tables -----------------------------------------------------------------
def column(first=False, blank=False):
    @strict
    def go(data):
        want, head, *rows = text_lines(data)
        names = head.split(b",")
        if want not in names:
            raise ValueError
        at = 0 if first else names.index(want)
        xs = []
        for r in rows:
            cell = r.split(b",")[at]
            if cell or blank:
                xs.append(whole(cell or b"0", *I64))
        if not xs:
            return b"no values\n"
        return b"%d %d %d %d\n" % (len(xs), sum(xs), min(xs), max(xs))
    return go


def regions(order=False, rows_only=False):
    def go(data):
        sums = {}
        for row in text_lines(data):
            region, product, amount = row.split(b",")
            n, total, seen = sums.get(region, (0, 0, set()))
            sums[region] = n + 1, total + int(amount), seen | {product}
        return b"".join(b"%s: %d products, %d\n" % (k, n if rows_only else len(seen), total)
                        for k, (n, total, seen) in (sums.items() if order else sorted(sums.items())))
    return go


def ranking(dense=False, stable=False):
    def go(data):
        rows = [(r.split()[0], int(r.split()[1])) for r in text_lines(data)]
        rows.sort(key=(lambda r: -r[1]) if stable else lambda r: (-r[1], r[0]))
        out, rank = [], 0
        for i, (name, score) in enumerate(rows):
            if i == 0 or score != rows[i - 1][1]:
                rank = rank + 1 if dense else i + 1
            out.append(b"%d %s %d" % (rank, name, score))
        return b"".join(r + b"\n" for r in out)
    return go


# --- simulation -------------------------------------------------------------
def robot(ends=False, mirrored=False):
    def go(data):
        x, y, dx, dy, seen = 0, 0, 0, 1, {(0, 0)}
        for t in data.split():
            if t == b"L" or mirrored and t == b"R":
                dx, dy = -dy, dx
            elif t == b"R":
                dx, dy = dy, -dx
            else:
                for _ in range(int(t)):
                    x, y = x + dx, y + dy
                    if not ends:
                        seen.add((x, y))
                seen.add((x, y))
        return b"%d %d %d\n" % (x, y, len(seen))
    return go


def scheduler(front=False, late=False):
    def go(data):
        first, *rows = text_lines(data)
        quantum, queue, now, out = int(first), deque(), 0, []
        for r in rows:
            name, need = r.split()
            queue.append((name, int(need)))
        while queue:
            name, need = queue.popleft()
            now += quantum if late else min(quantum, need)
            if need > quantum:
                (queue.appendleft if front else queue.append)((name, need - quantum))
            else:
                out.append(b"%s %d\n" % (name, now))
        return b"".join(out)
    return go


def ant(swap=False, edge=False):
    def go(data):
        w, h, n = map(int, data.split())
        black, x, y, dx, dy = set(), w // 2, h // 2, 0, -1
        for _ in range(n):
            if ((x, y) in black) != swap:
                dx, dy = dy, -dx
            else:
                dx, dy = -dy, dx
            black ^= {(x, y)}
            x, y = x + dx, y + dy
            if edge:
                x, y = min(max(x, 0), w - 1), min(max(y, 0), h - 1)
            else:
                x, y = x % w, y % h
        return b"%d %d %d\n" % (len(black), x, y)
    return go


# --- parsing ----------------------------------------------------------------
def brackets(loose=False, opening=False):
    def go(data):
        out = []
        for row in text_lines(data):
            stack, bad = [], None
            for i, c in enumerate(row, 1):
                c = bytes([c])
                if c in b"([{":
                    stack.append((c, i))
                elif c in b")]}":
                    if not stack or not loose and b"([{".index(stack[-1][0]) != b")]}".index(c):
                        bad = i
                        break
                    stack.pop()
            if bad is None and stack:
                bad = stack[-1][1] if opening else stack[0][1]
            out.append("ok" if bad is None else f"error {bad}")
        return lines(out)
    return go


def settings(first=False, loose=False):
    def go(data):
        section, have, out = b"", {}, []
        for row in text_lines(data):
            row = row.strip(b" ")
            if not row or row[:1] == b"#":
                continue
            if row[:1] == b"[":
                section = row[1:-1]
            elif row[:1] == b"?":
                out.append(have.get(row[1:].strip(b" "), b"unset"))
            else:
                k, _, v = row.partition(b"=")
                k = b"%s.%s" % (section, k.strip(b" "))
                if not (first and k in have):
                    have[k] = v if loose else v.strip(b" ")
        return b"".join(r + b"\n" for r in out)
    return go


def duration(order=False, empty=False):
    def go(data):
        out = []
        for row in text_lines(data):
            m = re.fullmatch(rb"(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?", row)
            if order and not m and re.fullmatch(rb"(\d+[hms])+", row):
                out.append(sum(int(n) * {b"h": 3600, b"m": 60, b"s": 1}[u] for n, u in re.findall(rb"(\d+)([hms])", row)))
            elif not m or not row and not empty:
                out.append("bad")
            else:
                h, mi, s = (int(g or 0) for g in m.groups())
                out.append(h * 3600 + mi * 60 + s)
        return lines(out)
    return go


# --- recursion --------------------------------------------------------------
def orders(raw=False, double=False):
    def go(data):
        word = data.strip()
        rows = [bytes(p) for p in permutations(word if raw else sorted(word))]
        return b"".join(r + b"\n" for r in (rows if double else dict.fromkeys(rows)))
    return go


def queens(rooks=False, last=False):
    def go(data):
        n, found, at = int(data), [], []

        def place():
            if len(at) == n:
                found.append(list(at))
                return
            for c in range(n):
                if all(c != d and (rooks or abs(c - d) != len(at) - r) for r, d in enumerate(at)):
                    at.append(c)
                    place()
                    at.pop()
        place()
        if not found:
            return b"0\n"
        return b"%d\n%s\n" % (len(found), " ".join(str(c + 1) for c in found[-last]).encode())
    return go


def sizes(own=False, direct=False):
    def go(data):
        rows = [(a, b, int(c)) for a, b, c in (r.split() for r in text_lines(data))]
        kids = {}
        for name, parent, _ in rows:
            kids.setdefault(parent, []).append(name)
        size, total = {n: s for n, _, s in rows}, {}
        todo = list(kids.get(b"-", []))
        for n in todo:
            todo += kids.get(n, [])
        for n in reversed(todo):
            total[n] = size[n] + sum((size if direct else total)[k] for k in kids.get(n, []))
        return b"".join(b"%s %d\n" % (n, size[n] if own else total[n]) for n, _, _ in rows)
    return go


# --- changes ----------------------------------------------------------------
def polish(more, floor=False, swapped=False):
    def one(row):
        stack = []
        for t in row.split():
            if re.fullmatch(rb"-?\d+", t):
                stack.append(int(t))
            elif more and t == b"dup":
                stack.append(stack[-1])
            elif t in (b"+", b"-", b"*") or more and t == b"/":
                b, a = stack.pop(), stack.pop()
                if swapped:
                    a, b = b, a
                if t == b"/":
                    q = abs(a) // abs(b)
                    stack.append(a // b if floor else q if (a < 0) == (b < 0) else -q)
                else:
                    stack.append(a + b if t == b"+" else a - b if t == b"-" else a * b)
            else:
                raise IndexError
        if len(stack) != 1:
            raise IndexError
        return stack[0]

    def go(data):
        out = []
        for row in text_lines(data):
            try:
                out.append(one(row))
            except (IndexError, ZeroDivisionError):
                if not more:
                    return None
                out.append("error")
        return lines(out)
    return go


def todo(more, shift=False, mixed=False):
    def go(data):
        items, out = [], []
        for row in text_lines(data):
            op, _, rest = row.partition(b" ")
            if op == b"add":
                items.append([rest, False])
            elif op == b"done":
                n = int(rest)
                if 1 <= n <= len(items) and items[n - 1]:
                    items[n - 1][1] = True
                else:
                    out.append(b"no item %d" % n)
            elif op == b"remove" and more:
                n = int(rest)
                if 1 <= n <= len(items) and items[n - 1]:
                    if shift:
                        items.pop(n - 1)
                    else:
                        items[n - 1] = None
                else:
                    out.append(b"no item %d" % n)
            elif op == b"list":
                rows = [(i, x) for i, x in enumerate(items, 1) if x]
                if more and not mixed:
                    rows.sort(key=lambda r: r[1][1])
                out += [b"%d [%s] %s" % (i, b"x" if d else b" ", t) for i, (t, d) in rows]
        return b"".join(r + b"\n" for r in out)
    return go


def tally(more, strings=False, exact=False):
    def go(data):
        ws = data.split()
        out = [data.count(b"\n") + bool(strings and data and not data.endswith(b"\n")), len(ws), len(data)]
        if more:
            out += [len(set(ws) if exact else {w.lower() for w in ws}), max(map(len, ws), default=0)]
        return " ".join(map(str, out)).encode() + b"\n"
    return go


# --- cases ------------------------------------------------------------------
R = random.Random(77)
NAMES = ["".join(R.choices("abcdefghij", k=R.randint(2, 8))) for _ in range(900)]
LATIN = ["Lorem", "ipsum", "dolor", "sit", "amet,", "a", "to", "be", "consectetur", "elit.", "Zed", "x", "Sit", "TO"]


def prose(n, sep=" "):
    return sep.join(R.choice(LATIN) for _ in range(n)).encode()


def table(n):
    return lines(f"{R.choice(['north', 'south', 'east', 'Mid', 'west'])},{R.choice(NAMES[:40])},{R.randint(-90, 900)}"
                 for _ in range(n))


def forest(n):
    names = list(dict.fromkeys(NAMES))[:n]
    rows = [f"{x} {R.choice(names[:i]) if i and R.random() < .95 else '-'} {R.randrange(1000)}" for i, x in enumerate(names)]
    R.shuffle(rows)
    return lines(rows)


def rpn(n, ops):
    out = []
    for _ in range(n):
        depth, row = 0, []
        for _ in range(R.randint(1, 9)):
            if depth > 1 and R.random() < .6:
                row.append(R.choice(ops))
                depth -= row[-1] != "dup"
            else:
                row.append(str(R.randint(-9, 20)))
                depth += 1
        out.append(" ".join(row + ["+"] * (depth - 1)))
    return lines(out)


def chores(n, more):
    out, size = [], 1
    for _ in range(n):
        k = R.random()
        if k < .4:
            out.append("add " + prose(R.randint(1, 4)).decode())
            size += 1
        elif k < .8:
            out.append(f"{R.choice(['done', 'remove'] if more else ['done'])} {R.randint(0, size)}")
        else:
            out.append("list")
    return lines(out + ["list"])


HELDOUT = [
    Task("primes", "numbers",
         "Read one integer n from standard input, 0 <= n <= 5000000. Print how many prime numbers are at most n and "
         "the largest of them, separated by one space. If there is none, print: 0 none",
         primes(), [b"10\n", b"1\n"], [b"0\n", b"2\n", b"3", b"97\n", b"100000\n", b"5000000\n"],
         [primes(one=True), primes(below=True)]),
    Task("coins", "numbers",
         "The first integer on standard input is an amount from 0 to 100000. The integers after it, at least one and "
         "at most 50, are coin values from 1 to 100000. Every coin can be used any number of times. Print the smallest "
         "number of coins whose values add up to exactly the amount, or the word impossible.",
         coins(), [b"11\n1 5 6 9\n", b"7\n2 4\n"],
         [b"0 5\n", b"12 9 6 1\n", b"99999\n7 13 101 977\n", b"63 1 5 10 21 25\n", b"3 5", b"100000 2 50000\n"],
         [coins(greedy=True), coins(once=True)]),
    Task("rebase", "numbers",
         "Each line of standard input has three fields separated by single spaces: a number, the base it is written in "
         "and a target base, both bases in decimal from 2 to 36. Digits above 9 are the lower-case letters a to z. "
         "Print the number in the target base on its own line, without leading zeros. If the number has a character "
         "that is not a digit of its base, print the word invalid instead. All values fit an unsigned 64-bit integer.",
         rebase(), [b"ff 16 2\n102 2 10\n", b"zz 36 10\n0 2 3\n"],
         [lines([2**64 - 1]).replace(b"\n", b" 10 16\n"), b"00012 3 7\n", b"A 16 10\n", b"-5 10 2\n", b"1f 15 10\n",
          lines(f"{R.randrange(10**R.randint(1, 12))} 10 {R.randint(2, 36)}" for _ in range(300))],
         [rebase(upper=True), rebase(lenient=True)]),
    Task("climb", "streams",
         "Read whitespace-separated signed 64-bit integers from standard input. Find the longest run of consecutive "
         "numbers in which each is greater than the one before it. Print its length and its first number, separated by "
         "one space. On a tie take the first such run. Without any number print the word empty. If a token is not a "
         "valid integer, exit with a non-zero status.",
         climb(), [b"3 1 2 5 4 6\n", b""],
         [b"7", b"5 4 3\n", b"1 1 1", b"1 2 2 3 4\n9 10 11 12", b"1 2 x", b"-9223372036854775808 9223372036854775807",
          b"1 9223372036854775808", lines(R.randint(-50, 50) for _ in range(40000))],
         [climb(equal=True), climb(last=True)]),
    Task("window", "streams",
         "The first token on standard input is an integer k from 1 to 1000. Then follow decimal numbers, separated by "
         "whitespace, up to 200000 of them, each with an absolute value of at most 1000000. For every number from the "
         "k-th on print the average of the last k numbers, one per line, with exactly 2 decimals. If there are fewer "
         "than k numbers, print nothing.",
         window(), [b"2\n1 2 4.5 -3\n", b"3 1 2\n"],
         [b"1 5.25 -7\n", b"4 1 1 2 2 8 8\n", b"7\n" + lines(R.randrange(-5000, 5000) * 7 for _ in range(3000)),
          b"1000\n" + lines(R.randrange(1, 9000) / 4 for _ in range(1003)).replace(b"\n", b" ")],
         [window(early=True), window(whole_sum=True)]),
    Task("checksum", "streams",
         "Read all bytes of standard input, which can be binary and up to 50 MiB. Print the number of bytes, a space "
         "and the Adler-32 checksum as 8 lower-case hexadecimal digits. Adler-32 keeps two sums modulo 65521: A starts "
         "at 1 and adds every byte, B starts at 0 and adds the new A after every byte. The checksum is B * 65536 + A.",
         checksum(), [b"Wikipedia", b"a"],
         [b"", bytes(range(256)) * 9, b"\xff" * 300000, b"\r\n\0\x1a\n", b"z" * 70000],
         [checksum(swapped=True), checksum(short=True)]),
    Task("wrap", "text",
         "The first line of standard input has an integer W from 1 to 200. The rest is text. Split it into words at "
         "whitespace and print the words again, separated by single spaces, with as many words on each line as fit "
         "into W bytes. A word longer than W stands alone on its line. Print nothing if there are no words. A word has "
         "at most 1000 bytes.",
         wrap(), [b"10\nthe quick brown fox\njumps\n", b"3\nabcdef a b cd\n"],
         [b"5\n", b"1\na b c", b"11\nhello world again\n", b"40\n" + prose(900), b"23\n" + prose(500, "\n  ") + b"\n",
          b"6\nabc def gh\r\n\r\nabcdefghij k\n"],
         [wrap(tight=True), wrap(cut=True)]),
    Task("squeeze", "text",
         "Compress each line of standard input on its own: replace every run of two or more equal characters by the "
         "length of the run in decimal and the character. A single character stays as it is. Print each compressed "
         "line. Lines have at most 5000 printable ASCII characters and no digits. Lines can be empty.",
         squeeze(), [b"aaabcc\nx\n", b"  --->\n\nzz\n"],
         [b"", b"q" * 4321 + b"\n", b"aabb\nbb\n", b"abc", b"!!??  ..\n", lines(
             "".join(R.choice("ab ") * R.randint(1, 14) for _ in range(30)) for _ in range(50))],
         [squeeze(ones=True), squeeze(across=True)]),
    Task("mirror", "text",
         "For each line of standard input print yes if it is a palindrome and no if not. Only ASCII letters and digits "
         "count, all other characters are ignored, and upper and lower case are equal. A line without letters and "
         "digits is a palindrome. Lines have at most 10000 bytes.",
         mirror(), [b"Was it a car, or a cat I saw?\nhello\n", b"12 21\n12\n"],
         [b"", b"\n..\n", b"Aa\nAb\n", b"1a2\n", b"No lemon, no melon", b"ab" * 4000 + b"a\n" + b"ab" * 4000 + b"\n",
          b"a@b`a\n{[\n"],
         [mirror(case=True), mirror(digits=True)]),
    Task("column", "tables",
         "The first line of standard input is a column name. The second line has the names of the columns of a table, "
         "separated by commas. Every other line is a row with the same number of cells, separated by commas, without "
         "quotes. Cells of the wanted column are signed 64-bit integers or empty. Ignore the empty ones and print four "
         "numbers separated by spaces: how many cells there are, their sum, the smallest and the largest. Print: no "
         "values, if none is left. If the column does not exist or a cell is not an integer, exit with a non-zero "
         "status. The sum does not overflow. Lines have at most 10000 bytes.",
         column(), [b"age\nname,age,city\nann,31,ulm\nbob,,rom\ncy,-4,bonn\n", b"size\nname,age\nann,3\n"],
         [b"b\na,b\n", b"b\na,b\n1,\n2,\n", b"a\na\n5\n", b"a\na,ab\n1,2\n", b"ab\na,ab\n1,2\nx,7\n", b"b\na,b\n1,2x\n",
          b"c7\n" + lines([",".join(f"c{i}" for i in range(20))] + [",".join(str(R.randint(-999, 999)) for _ in range(20))
                                                               for _ in range(2000)])],
         [column(first=True), column(blank=True)]),
    Task("regions", "tables",
         "Each line of standard input has the form region,product,amount, where amount is a signed integer. For every "
         "region print one line of the form\nNAME: P products, T\nwhere P is the number of different products in that "
         "region and T is the sum of its amounts. Sort the lines by the bytes of the region name. There are at most "
         "1000 regions and 20000 lines. Names have at most 40 bytes, can contain spaces and have no commas.",
         regions(), [b"west,nut,5\neast,nut,2\nwest,nut,-1\nwest,cog,1\n", b""],
         [b"b,x,1\na b,y,2\na,x,3\n", table(50), table(5000), lines(f"{n},{n[:2]},{i}" for i, n in enumerate(NAMES))],
         [regions(order=True), regions(rows_only=True)]),
    Task("ranking", "tables",
         "Each line of standard input has a name and an integer score from -1000000 to 1000000, separated by one "
         "space. Print the lines sorted by score, highest first, and by the bytes of the name for equal scores. Put "
         "the rank and a space before each line. Equal scores share the same rank, and the next lower score has the "
         "rank that counts all lines before it, as in 1 2 2 4. There are at most 20000 lines and all names differ. "
         "Names have at most 30 bytes.",
         ranking(), [b"bob 5\nann 9\ncy 5\ndan 1\n", b"x -3\n"],
         [b"", b"b 1\na 1\nc 1\n", b"z 2\ny 2\nx 1\nw 1\nv 0\n",
          lines(f"{n} {R.randint(-200, 200)}" for n in dict.fromkeys(NAMES))],
         [ranking(dense=True), ranking(stable=True)]),
    Task("robot", "simulation",
         "A robot starts at position 0 0 and looks north, which is the direction of growing y. Standard input has "
         "commands separated by whitespace: L turns it left by 90 degrees, R turns it right by 90 degrees, and an "
         "integer from 0 to 1000 moves it forward by that many steps. It never gets farther than 1000 from the start "
         "in x or in y. Print the final x, the final y and the number of different positions it has been at, including "
         "the start, separated by spaces.",
         robot(), [b"2 R 3\n", b"L 1 L 1 L 1 L 1\n"],
         [b"", b"0", b"5 R R 5\n", b"1000 L L 2000\n".replace(b"2000", b"1000 1000"), " ".join(
             f"{R.choice('LR')} {R.randrange(12)}" for _ in range(2000)).encode()],
         [robot(ends=True), robot(mirrored=True)]),
    Task("scheduler", "simulation",
         "The first line of standard input has an integer Q from 1 to 1000. Each line after it has the name of a job "
         "and its work from 1 to 1000, separated by a space. The jobs wait in a queue in this order. A processor takes "
         "the first job and works on it for Q time units or until it is finished, whichever comes first. An unfinished "
         "job goes back to the end of the queue. Print each job when it finishes: its name, a space and the time that "
         "has passed since the start. There are at most 5000 jobs with names of at most 20 bytes.",
         scheduler(), [b"3\na 5\nb 2\nc 3\n", b"10\nonly 4\n"],
         [b"5\n", b"1\nx 3\ny 3\nz 1\n", b"7\n" + lines(f"{n} {R.randint(1, 99)}" for n in NAMES),
          b"1000\np 1000\nq 999\n"],
         [scheduler(front=True), scheduler(late=True)]),
    Task("ant", "simulation",
         "Langton's ant walks on a grid of W by H cells whose edges are connected, so it leaves on one side and enters "
         "on the opposite one. All cells are white. The ant starts at column W/2 and row H/2, both rounded down and "
         "counted from 0, and looks up, towards row 0. In each step it turns right by 90 degrees on a white cell and "
         "left on a black cell, changes the color of its cell and moves one cell forward. Standard input has the three "
         "integers W H N, with W and H from 1 to 500 and N up to 1000000. After N steps print the number of black "
         "cells and the column and the row of the ant, separated by spaces.",
         ant(), [b"5 5 3\n", b"3 4 0\n"], [b"11 9 200\n", b"1 1 7\n", b"100 80 12000\n", b"500 400 300000\n"],
         [ant(swap=True), ant(edge=True)]),
    Task("brackets", "parsing",
         "Each line of standard input is a text with brackets ( ) [ ] { } and other characters. Print ok if every "
         "bracket is closed by the matching one in the right order. Otherwise print the word error, a space and a "
         "position counted from 1 in bytes: the position of the first closing bracket that does not match, or if there "
         "is none, the position of the first opening bracket that is never closed. Lines have at most 10000 bytes.",
         brackets(), [b"a(b[c]{})\n(]\n", b"((x)\n\n"],
         [b"", b"([)]\n", b")\n", b"{{}\n[(\n", b"(" * 5000 + b")" * 5000 + b"\n", b"x" * 99 + b"}",
          lines("".join(R.choice("()[]a") for _ in range(R.randrange(7))) for _ in range(300))],
         [brackets(loose=True), brackets(opening=True)]),
    Task("settings", "parsing",
         "Standard input is a settings file mixed with queries. Ignore spaces at both ends of each line. Skip empty "
         "lines and lines that start with #. A line [NAME] starts a section. A line KEY = VALUE sets a key in the "
         "current section. The first = separates, and spaces around the key and the value do not belong to them. "
         "Setting a key again replaces its value. A line ? NAME.KEY prints the current value of that key in that "
         "section, or the word unset. There are at most 5000 keys. Names and keys have at most 50 bytes and no dots, "
         "values at most 200 bytes.",
         settings(), [b"[net]\nport = 80\n? net.port\n? net.host\n", b"# x\n[a]\nk=1 = 2\nk = b c\n? a.k\n"],
         [b"", b"  [s]  \n  a  =  b  \n ?  s.a \n", b"[a]\nk=1\n[b]\nk=2\n[a]\n? a.k\n? b.k\nk=3\n? a.k\n",
          b"[q]\nx=\n? q.x\ny = 1=2\n? q.y\n", lines(x for i, n in enumerate(NAMES) for x in (
              f"[{n[:2]}]", f"{n} = {i}", f"? {n[:2]}.{R.choice(NAMES[:i + 1])}"))],
         [settings(first=True), settings(loose=True)]),
    Task("duration", "parsing",
         "Each line of standard input should be a duration such as 2h30m5s: an optional number of hours with h, then "
         "an optional number of minutes with m, then an optional number of seconds with s, in this order, with at "
         "least one of them. Numbers are non-negative decimal integers of at most 9 digits and can be 60 or more. "
         "Print the duration in seconds for each line, or the word bad if the line does not have this form.",
         duration(), [b"2h30m5s\n90m\n5x\n", b"1s2m\n\n"],
         [b"", b"0s\n", b"h\n", b"10\n", b"1h1h\n", b"999999999h999999999m999999999s\n", b" 1s\n", b"1m 5s\n", b"3h7s",
          b"-1s\n1hm\n"],
         [duration(order=True), duration(empty=True)]),
    Task("orders", "recursion",
         "Read one word of 1 to 8 lower-case letters from standard input. Letters can repeat. Print all different "
         "arrangements of its letters in alphabetical order, one per line.",
         orders(), [b"cab\n", b"aba\n"], [b"z", b"zyxw\n", b"aaaa\n", b"hgfedcba\n", b"mississi\n"],
         [orders(raw=True), orders(double=True)]),
    Task("queens", "recursion",
         "Read an integer n from 1 to 10 from standard input. Place n queens on an n by n chess board so that no two "
         "share a row, a column or a diagonal. Print the number of ways to do this. If there is one, print a second "
         "line with the alphabetically first solution: the column of the queen in row 1, row 2 and so on, counted from "
         "1 and separated by spaces, where the smallest column in row 1 comes first, then the smallest in row 2 and so "
         "on.",
         queens(), [b"4\n", b"3\n"], [b"1\n", b"2", b"5\n", b"6\n", b"8\n", b"10\n"],
         [queens(rooks=True), queens(last=True)][1:] + [lambda d: queens(rooks=True)(d) if int(d) < 7 else b""]),
    Task("sizes", "recursion",
         "Each line of standard input describes a folder: its name, the name of its parent folder and the size of its "
         "own files, separated by single spaces. A parent of - means that the folder is at the top. A parent can appear "
         "after its children. For each folder, in the order of the input, print its name, a space and the total size "
         "of the folder with everything below it. There are at most 10000 folders, nested at most 500 deep. Names have "
         "at most 20 letters and sizes are from 0 to 1000000.",
         sizes(), [b"src lib 5\nlib - 1\nbin - 7\nold src 2\n", b"a - 0\n"],
         [b"", forest(5), forest(60), forest(700), lines(["n0 - 1"] + [f"n{i} n{i - 1} {i}" for i in range(1, 500)])],
         [sizes(own=True), sizes(direct=True)]),
    Task("polish", "changes",
         "Each line of standard input is an expression in reverse Polish notation: integers, which can have a minus "
         "sign, and the operators + - * separated by spaces. Print the value of each line. All values fit a signed "
         "64-bit integer. If a line is not a valid expression that leaves exactly one value, exit with a non-zero "
         "status. A line has at most 1000 tokens.",
         polish(False), [b"3 4 + 2 *\n-5\n", b"1 +\n"],
         [b"", b"5 3 -\n2 3 4 * -\n", b"1 2\n", b"1 2 x\n", b"\n", b"7 -\n", rpn(300, "+-*")],
         [polish(False, swapped=True)], then=(
             "Change the program. Add the operator / that divides and truncates toward zero, and the word dup that "
             "pushes the top value again. An invalid line, a division by zero included, now prints the word error, and "
             "the program continues with the next line and exits with status 0.",
             polish(True), [b"7 2 /\n1 0 /\n3 dup *\n", b"-7 2 /\n+\ndup\n"],
             [b"", b"\n4\n", b"1 2\n3 x\n9 3 /\n", b"-9 -2 /\n8 -3 /\n", rpn(300, ["+", "-", "*", "/", "dup"])],
             [polish(True, floor=True), polish(True, swapped=True)])),
    Task("todo", "changes",
         "A to-do list reads commands from standard input, one per line. add TEXT appends an item with that text. done "
         "N marks item N as done, counted from 1, and prints no item N if there is no such item. Marking an item twice "
         "is fine. list prints each item in order as a line N [ ] TEXT, or N [x] TEXT if it is done. There are at most "
         "2000 items with texts of at most 100 bytes. All lines are valid.",
         todo(False), [b"add buy milk\nadd sleep\ndone 2\nlist\n", b"done 1\n"],
         [b"", b"add a\ndone 0\ndone 2\ndone 1\ndone 1\nlist\n", chores(200, False), chores(900, False)],
         [lambda d: todo(False)(d).replace(b"[ ]", b"[]")], then=(
             "Change the program. A new command remove N deletes item N. The other items keep their numbers, and the "
             "number N is never used again: remove N and done N now print no item N for it. The command list now "
             "prints the items that are not done first and then the done ones, each group in the order of the numbers.",
             todo(True), [b"add a\nadd b\nadd c\ndone 1\nremove 2\nlist\n", b"add a\nremove 1\nremove 1\nadd b\nlist\n"],
             [chores(100, True), chores(900, True), b"remove 3\n", b"add x\nremove 1\ndone 1\nlist\n"],
             [todo(True, shift=True), todo(True, mixed=True)])),
    Task("tally", "changes",
         "Read text from standard input, up to 20 MiB. Print three numbers separated by spaces: the number of line "
         "feeds, the number of words and the number of bytes. Words are separated by spaces, tabs, carriage returns "
         "and line feeds.",
         tally(False), [b"to be or\nnot to be\n", b"a"],
         [b"", b"\n\n", b" x\ty \r\n", prose(9000), prose(5000, "\n")],
         [tally(False, strings=True)], then=(
             "Change the program. After the three numbers print two more on the same line: the number of different "
             "words, where upper and lower case ASCII letters are equal, and the length in bytes of the longest word, "
             "or 0 if there is no word. There are at most 100000 different words of at most 1000 bytes.",
             tally(True), [b"To be or\nnot to be\n", b""],
             [b"a A b\n", prose(9000), lines(NAMES), b"x" * 1000 + b" y\tX" + b"x" * 999 + b"\n"],
             [tally(True, strings=True), tally(True, exact=True)])),
]


if __name__ == "__main__":
    prove(HELDOUT)
