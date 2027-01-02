"""Sixty new tasks. Keep the original pilot separate from these grades."""
from collections import Counter, deque
from itertools import accumulate, groupby
from math import gcd
import random
import re
from tasks import Task

TASKS = []


def show(values):
    return " ".join(map(str, values))


def family(kind, spec, inputs, parse, jobs):
    data = [s.encode() for s in inputs]
    for name, question, solve, *change in jobs:
        def stage(question, solve):
            def model(raw):
                return (str(solve(parse(raw.decode()))) + "\n").encode()
            return (spec + " " + question + " End the output with LF.", model, data[:2], data[2:], [])
        brief, model, examples, hidden, wrong = stage(question, solve)
        follow = stage(*change) if change else None
        TASKS.append(Task(name, kind, brief, model, examples, hidden, wrong, follow))


def best_sum(nums):
    total = best = 0
    for v in nums:
        total = max(0, total + v)
        best = max(best, total)
    return best


def pivot(nums):
    left, total = 0, sum(nums)
    for i, n in enumerate(nums):
        if left * 2 + n == total:
            return i
        left += n
    return -1


def streak(values):
    return max((len(list(group)) for _, group in groupby(values)), default=0)


rng = random.Random(46523)
family("sequence", "Read 1 to 10000 space-separated signed integers in [-10000,10000].",
       ["3 -1 -2 2 3\n", "7\n", "-7 -9 -7", "0 0 0 0 0", "2 4 2 6 2 0",
        "5 1 4 6 2 4 3", "-5 -5 -5 1 1 2 2 1", show(rng.randint(-10000, 10000) for _ in range(10000))],
       lambda s: list(map(int, s.split())), [
    ("balance", "Print the first zero-based index with equal sums strictly before and after it, or -1.", pivot),
    ("recover", "Print the largest contiguous sum, allowing the empty segment.", best_sum),
    ("changes", "Print the number of adjacent pairs that have opposite nonzero signs.",
     lambda a: sum(x*y < 0 for x, y in zip(a, a[1:]))),
    ("runsize", "Print the length of the longest run of identical numbers.", streak),
    ("divisor", "Print the nonnegative greatest common divisor, 0 if all are zero.", lambda a: gcd(*a)),
    ("runner_up", "Print the second largest distinct number, or none if absent.",
     lambda a: sorted(set(a))[-2] if len(set(a)) > 1 else "none"),
    ("central", "Print the value closest to zero, breaking ties towards the smaller value.",
     lambda a: min(a, key=lambda x: (abs(x), x))),
    ("outside", "Print the running maximum after each number, space separated.",
     lambda a: show(accumulate(a, max)),
     "Now print the running range (maximum minus minimum) instead, space separated.",
     lambda a: show(x-y for x, y in zip(accumulate(a, max), accumulate(a, min)))),
    ("smooth", "For every complete sliding window of three, print its median. Separate outputs with spaces.",
     lambda a: show(sorted(a[i:i+3])[1] for i in range(len(a)-2))),
    ("opposites", "Count pairs of indices i<j whose values sum to zero. Print the count.",
     lambda a: sum(n*(n-1)//2 if x == 0 else n*c[-x] for c in [Counter(a)] for x, n in c.items() if x >= 0)),
])


def nesting(s):
    level = high = 0
    for ch in s:
        level += (ch == "(") - (ch == ")")
        if level < 0:
            return -1
        high = max(high, level)
    return -1 if level else high


family("text", "Read one ASCII line of up to 20000 printable characters, excluding the optional LF.",
       ["Ab b12_Aba!\n", "(a(b)c)  003\n", "\n", "   A a  ", ")(", "((","A!b!A", "AaAa123456789",
        "!!aaaaa! AazZ" * 1000, "x" * 20000], lambda s: s.rstrip("\n"), [
    ("squash", "Replace each run of spaces by one space, retaining a leading or trailing space.", lambda s: re.sub(" +"," ",s)),
    ("depth", "Print maximum parentheses nesting depth, ignoring all other characters. Print -1 if unbalanced.", nesting),
    ("mirror", "Ignoring case and all nonletters, print yes if palindromic, otherwise no. Empty is palindromic.",
     lambda s: "yes" if (v := re.sub("[^a-z]", "", s.lower())) == v[::-1] else "no"),
    ("rotate_letters", "Apply ROT13 to letters preserving case. Leave other characters unchanged.",
     lambda s: s.translate(str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
                                       "NOPQRSTUVWXYZABCDEFGHIJKLMnopqrstuvwxyzabcdefghijklm"))),
    ("digits", "Print the sum of all individual decimal digits.", lambda s: sum(int(c) for c in s if c.isdigit())),
    ("initials", "Print the first character of each run of ASCII letters, joined with no separator.",
     lambda s: "".join(w[0] for w in re.findall("[a-zA-Z]+",s)),
     "Change the program to print the uppercase last letter of each such run, joined with no separator.",
     lambda s: "".join(w[-1].upper() for w in re.findall("[a-zA-Z]+",s))),
    ("unpaired", "Print the zero-based index of the first character appearing once, case sensitive, or -1.",
     lambda s: next((i for counts in [Counter(s)] for i,c in enumerate(s) if counts[c] == 1), -1)),
    ("runs", "Print each run as decimal ASCII code then a colon then run length. Separate runs by spaces.",
     lambda s: show(f"{ord(k)}:{len(list(v))}" for k,v in groupby(s))),
    ("tabs", "Replace spaces by %20 and percent signs by %25. Leave other characters unchanged.", lambda s: s.replace("%","%25").replace(" ","%20")),
    ("distinct_substrings", "Print the count of distinct contiguous three-character substrings, case sensitive.",
     lambda s: len({s[i:i+3] for i in range(len(s)-2)})),
])


def common(words):
    if not words:
        return ""
    a,b = min(words),max(words)
    return a[:next((i for i,(x,y) in enumerate(zip(a,b)) if x!=y),len(a))]


family("words", "Read 0 to 5000 case-sensitive ASCII words (letters only, length 1 to 30) separated by whitespace. Separate output items by spaces on one line.",
       ["red red Blue blue\n", "aa ab abc ab\n", "", "ab\nba\taB ba", "Z", "ab ab ab", "a A a A b b",
        "one two three four five", show(rng.choice(["aa","xy","yx","Z","x","y","xx"]) for _ in range(5000))],
       str.split, [
    ("once", "Print words that appear exactly once, in input order.",
     lambda a: show(x for c in [Counter(a)] for x in a if c[x]==1)),
    ("prefix", "Print their longest common prefix, or an empty line if no words.", common),
    ("alphabet", "Print distinct words in ascending ASCII order.", lambda a: show(sorted(set(a))),
     "Now treat words as case insensitive and print lowercase distinct words in ascending ASCII order.",
     lambda a: show(sorted(set(map(str.lower,a))))),
    ("anagrams", "Print the number of groups of words having identical multisets of letters.", lambda a: len({tuple(sorted(x)) for x in a})),
    ("recent", "Print each distinct word once in order of last occurrence, earliest last occurrence first.",
     lambda a: show(reversed(dict.fromkeys(reversed(a))))),
    ("chain", "Count adjacent word pairs where the last letter of the first equals the first letter of the second.",
     lambda a: sum(x[-1] == y[0] for x,y in zip(a,a[1:]))),
    ("reverse_pairs", "Print how many distinct words have their reversal present, counting palindromes too.",
     lambda a: sum(x[::-1] in w for w in [set(a)] for x in w)),
    ("histogram", "Print 30 counts for word lengths 1 through 30 inclusive.", lambda a: show(c[i] for c in [Counter(map(len,a))] for i in range(1,31))),
    ("stable", "Print words in increasing order of length preserving input order for ties.", lambda a: show(sorted(a,key=len))),
    ("bigrams", "Print the count of distinct ordered pairs of consecutive words.", lambda a: len(set(zip(a,a[1:])))),
])


def covered(a):
    end = total = 0
    for l,r in sorted(a):
        total += max(0,r-max(end,l))
        end = max(end,r)
    return total


def rooms(a):
    events = [(l,1) for l,r in a]+[(r,-1) for l,r in a]
    return max(accumulate(v for _,v in sorted(events)),default=0)


def schedule(a):
    end = count = 0
    for l,r in sorted(a,key=lambda p:p[1]):
        if l >= end:
            count += 1
            end = r
    return count


def components(a):
    total, end = 0, -1
    for l,r in sorted(a):
        if l > end:
            total += 1
        end = max(end,r)
    return total


def rows(a):
    return "".join(f"{x} {y}\n" for x,y in a)


family("intervals", "Read 0 to 2000 lines, each two integers L R with 0 <= L < R <= 10000 representing [L,R).",
       ["1 4\n2 3\n6 9\n", "0 3\n3 7\n", "", "7 9", "2 9\n1 2\n0 10\n", "0 9\n0 9\n0 9\n",
        "4 6\n5 12\n1 4\n4 5\n", rows(sorted(rng.sample(range(10001),2)) for _ in range(2000))],
       lambda s: [tuple(map(int,row.split())) for row in s.splitlines()], [
    ("union", "Print the length of their union.", covered),
    ("concurrency", "Print peak simultaneous coverage, 0 for no intervals.", rooms),
    ("calendar", "Print the maximum number of mutually non-overlapping intervals.", schedule),
    ("gaps", "Print how many connected groups remain after merging touching or overlapping intervals.", components),
    ("intersection", "Print the length common to all intervals. No intervals gives 0.",
     lambda a: max(0,min(r for _,r in a)-max(l for l,_ in a)) if a else 0),
    ("durations", "Print the sum of lengths, counting overlaps multiple times.", lambda a: sum(r-l for l,r in a),
     "Now print the length contributed redundantly, sum of lengths minus union length.",lambda a: sum(r-l for l,r in a)-covered(a)),
    ("inside", "Print how many contain the coordinate 5.", lambda a: sum(l<=5<r for l,r in a)),
    ("touch", "Count ordered pairs of intervals where the first ends at the second one's start.",
     lambda a: sum(c[r] for c in [Counter(l for l,_ in a)] for _,r in a)),
    ("widest", "Print the earliest zero-based input index of a longest interval, or -1 if empty.",
     lambda a: max(range(len(a)),key=lambda i:a[i][1]-a[i][0],default=-1)),
    ("overlap", "Print how many unordered pairs of intervals overlap by positive length.",
     lambda a: sum(x<r and l<y for i,(l,r) in enumerate(a) for x,y in a[:i])),
])


def cells(grid):
    return {(r,c) for r,row in enumerate(grid) for c,ch in enumerate(row) if ch=="#"}


def neighbors(r,c):
    return ((r-1,c),(r+1,c),(r,c-1),(r,c+1))


def groups(g):
    pending = cells(g)
    while pending:
        stack, n = [pending.pop()],0
        while stack:
            n += 1
            for neighbor in neighbors(*stack.pop()):
                if neighbor in pending:
                    pending.remove(neighbor)
                    stack.append(neighbor)
        yield n


def walk(g):
    q = deque([(0,0,0)])
    seen = set()
    while q:
        r,c,n = q.popleft()
        if (r,c) in seen or not (0<=r<len(g) and 0<=c<len(g[0])) or g[r][c]=="#":
            continue
        if r==len(g)-1 and c==len(g[0])-1:
            return n
        seen.add((r,c))
        q.extend((x,y,n+1) for x,y in neighbors(r,c))
    return -1


family("grid", "Read a rectangular grid of 1..100 lines of 1..100 characters, # or dot. Neighbors share an edge.",
       ["#..\n##.\n", ".#.\n...\n#..\n", ".", "#\n", "###\n###\n", ".#\n#.", ".#.#.\n","...\n.#.\n...\n",
        "\n".join("".join(rng.choices("#.",k=88)) for _ in range(100))],str.splitlines,[
    ("islands", "Print the number of connected groups of #.",lambda g:len(list(groups(g))),
     "Now print the area of the largest such group, or 0.", lambda g:max(groups(g),default=0)),
    ("coast", "Print the total perimeter of # cells, including holes and edges facing outside.",
     lambda g:sum(v not in s for s in [cells(g)] for point in s for v in neighbors(*point))),
    ("distance", "Print minimum moves from top left to bottom right using only dots, or -1 if impossible.",walk),
    ("turn", "Print the grid rotated clockwise by 90 degrees.",lambda g:"\n".join("".join(x) for x in zip(*g[::-1]))),
    ("empty_columns", "Print the count of columns with no #.",lambda g:sum("#" not in col for col in zip(*g))),
    ("solitary", "Print the number of # cells that have no # neighbors.",
     lambda g:sum(s.isdisjoint(neighbors(*p)) for s in [cells(g)] for p in s)),
    ("gravity", "Print the grid after all # fall as far down their column as possible without crossing.",
     lambda g:"\n".join("".join(row) for row in zip(*(sorted(col,reverse=True) for col in zip(*g))))),
    ("squares", "Print the count of filled 2 by 2 squares, including overlapping ones.",
     lambda g:sum({(r+1,c),(r,c+1),(r+1,c+1)}<=s for s in [cells(g)] for r,c in s)),
    ("diagonal", "Print the number of # cells whose zero-based row equals their column.",lambda g:sum(r==c for r,c in cells(g))),
    ("border", "Print the count of # on the outer border, counting corners once.",
     lambda g:sum(r in (0,len(g)-1) or c in (0,len(g[0])-1) for r,c in cells(g))),
])


def cache(a):
    order, misses = [],0
    for x in a:
        if x in order:
            order.remove(x)
        else:
            misses += 1
        order = order[-2:]+[x]
    return misses


def simulate(a, queue):
    q, out = deque(),[]
    for x in a:
        if x:
            q.append(x)
        else:
            out.append((q.popleft() if queue else q.pop()) if q else -1)
    return show(out)


def missing(a):
    values = set(a)
    return next(i for i in range(len(a)+1) if i not in values)


def unique(a):
    seen, start, best = {},0,0
    for i,x in enumerate(a):
        start = max(start,seen.get(x,-1)+1)
        seen[x],best = i,max(best,i-start+1)
    return best


family("state", "Read 0 to 10000 whitespace-separated integers from 0 to 255. Separate multiple outputs by spaces on one line.",
       ["1 2 0 3 0 0 0\n", "5 5 1 4 2 5 0\n", "", "0","0 0 0 0", "1 2 1 3 4 2",show(range(256)),
        show(rng.randrange(9) for _ in range(10000))],lambda s:list(map(int,s.split())),[
    ("fifo", "Enqueue every nonzero number. Each zero removes and prints the oldest queued number or -1 if empty.",lambda a:simulate(a,True),
     "Change to a stack. On zero remove and print the newest remaining number or -1 if empty.",lambda a:simulate(a,False)),
    ("cache", "Count cache misses for an initially empty LRU cache holding three distinct values. Every number is an access.",cache),
    ("mex", "Print the smallest nonnegative integer absent from the input.",missing),
    ("unique", "Print the length of the longest contiguous segment without repeated values.",unique),
    ("ranks", "Replace each number by its rank among distinct numbers, smallest rank 1, preserving input order.",
     lambda a: show(rank[x] for rank in [{v:i+1 for i,v in enumerate(sorted(set(a)))}] for x in a)),
    ("peaks", "Print indices of numbers strictly greater than both immediate neighbors, zero based, excluding endpoints.",
     lambda a:show(i for i in range(1,len(a)-1) if a[i-1]<a[i]>a[i+1])),
    ("deltas", "Print consecutive differences, next minus previous, with no output item for the first number.",
     lambda a:show(y-x for x,y in zip(a,a[1:]))),
    ("parity", "Treat numbers as switch indices, initially all off. Toggle each in turn. Print the final count of on switches.",
     lambda a:sum(n%2 for n in Counter(a).values())),
    ("stairs", "Print the longest strictly increasing contiguous run length, zero when empty.",
     lambda a:stairs(a)),
    ("filter_sum", "Sum each block between zeros. Print a sum for every zero, including empty blocks, then one final sum.",
     lambda a:blocks(a)),
])


def blocks(a):
    sums = [0]
    for x in a:
        if x:
            sums[-1] += x
        else:
            sums.append(0)
    return show(sums)


def stairs(a):
    high = current = 0
    for i,v in enumerate(a):
        current = current+1 if i and v>a[i-1] else 1
        high = max(high,current)
    return high


# Hand-calculated answers for the first public example of each stage.
ANSWERS = {
    "balance": "1", "recover": "5", "changes": "2", "runsize": "1", "divisor": "1",
    "runner_up": "2", "central": "-1", "outside": "3 3 3 3 3", "outside.edit": "0 4 5 5 5",
    "smooth": "-1 -1 2", "opposites": "1",
    "squash": "Ab b12_Aba!", "depth": "0", "mirror": "no", "rotate_letters": "No o12_Non!",
    "digits": "3", "initials": "AbA", "initials.edit": "BBA", "unpaired": "2",
    "runs": "65:1 98:1 32:1 98:1 49:1 50:1 95:1 65:1 98:1 97:1 33:1",
    "tabs": "Ab%20b12_Aba!", "distinct_substrings": "9",
    "once": "Blue blue", "prefix": "", "alphabet": "Blue blue red", "alphabet.edit": "blue red",
    "anagrams": "3", "recent": "red Blue blue", "chain": "0", "reverse_pairs": "0",
    "histogram": "0 0 2 2" + " 0" * 26, "stable": "red red Blue blue", "bigrams": "3",
    "union": "6", "concurrency": "2", "calendar": "2", "gaps": "2", "intersection": "0",
    "durations": "7", "durations.edit": "1", "inside": "0", "touch": "0", "widest": "0", "overlap": "1",
    "islands": "1", "islands.edit": "3", "coast": "8", "distance": "-1", "turn": "##\n#.\n..",
    "empty_columns": "1", "solitary": "0", "gravity": "#..\n##.", "squares": "0", "diagonal": "2", "border": "3",
    "fifo": "1 2 3 -1", "fifo.edit": "2 3 1 -1", "cache": "4", "mex": "4", "unique": "4",
    "ranks": "2 3 1 4 1 1 1", "peaks": "1 3", "deltas": "1 -2 3 -3 0 0",
    "parity": "3", "stairs": "2", "filter_sum": "3 3 0 0 0",
}


def verify():
    assert len({t.name for t in TASKS}) == len(TASKS) == 60
    total = 0
    checked = set()
    for t in TASKS:
        stages = [(t.brief, t.model, t.examples, t.hidden)]
        if t.then:
            stages.append(t.then[:4])
        for i, (brief, model, examples, hidden) in enumerate(stages):
            name = t.name + (".edit" if i else "")
            checked.add(name)
            assert len(examples)==2 and len(hidden)>=5 and not set(examples).intersection(hidden),t.name
            results = [model(data) for data in examples+hidden]
            assert results[0] == (ANSWERS[name] + "\n").encode(), (name, results[0])
            assert len(set(results[2:])) > 1, name
            assert all(v.endswith(b"\n") for v in results) and len(set(results))>1,t.name
            assert any(r not in results[:2] for r in results[2:]) or len(set(results))==2,t.name
            total += len(results)
    assert checked == ANSWERS.keys()
    print("ok", len(TASKS), "tasks", total, "cases")


if __name__ == "__main__":
    verify()
