"""Check src/float.c against Python's exact decimal conversions.

    python tools/test_float.py [--count 400000] [--seed 1]

Covers shortest output for f64 and f32, fixed decimals, and parsing, including
halfway cases that only exact integer arithmetic can settle.
"""
import argparse
import ctypes as ct
from fractions import Fraction
import math
import os
from pathlib import Path
import random
import struct
import subprocess as sp
import sys
import tempfile

from reference import nearest

ROOT = Path(__file__).resolve().parents[1]
HARNESS = r"""
#include <stdint.h>
#include "float.c"
#ifdef _WIN32
#define API __declspec(dllexport)
#else
#define API __attribute__((visibility("default")))
#endif
/* Results are packed with a length byte pair in front of each text. */
static uint64_t pack(uint8_t *out, unsigned n) { out[0] = (uint8_t)n; out[1] = (uint8_t)(n >> 8); return n + 2; }
API uint64_t show_all(const uint64_t *in, uint64_t n, int single, uint8_t *out) {
    uint64_t at = 0;
    for (uint64_t i = 0; i < n; ++i) at += pack(out + at, l_show(out + at + 2, in[i], single));
    return at;
}
API uint64_t fixed_all(const double *in, const uint8_t *digits, uint64_t n, uint8_t *out) {
    uint64_t at = 0;
    for (uint64_t i = 0; i < n; ++i) at += pack(out + at, l_fixed(out + at + 2, in[i], digits[i]));
    return at;
}
API void parse_all(const uint8_t *text, const uint32_t *ends, uint64_t n, int single, uint8_t *status, uint64_t *out) {
    uint32_t at = 0;
    for (uint64_t i = 0; i < n; ++i) {
        out[i] = 0;
        status[i] = (uint8_t)l_parse_float(text + at, ends[i] - at, single, out + i);
        at = ends[i];
    }
}
"""


def load(folder):
    zig = os.environ.get("LARP_ZIG", "zig")
    source, lib = folder / "harness.c", folder / ("float.dll" if os.name == "nt" else "float.so")
    source.write_text(HARNESS)
    sp.run([zig, "cc", "-O2", "-shared", "-ffp-contract=off", "-I", ROOT / "src", source, "-o", lib], check=True)
    api = ct.CDLL(str(lib))
    api.show_all.restype = api.fixed_all.restype = ct.c_uint64
    return api


def unpack(raw):
    out, at = [], 0
    while at < len(raw):
        n = raw[at] | raw[at + 1] << 8
        out.append(raw[at + 2:at + 2 + n].decode())
        at += n + 2
    return out


def bits(v, single=False):
    return struct.unpack("<I" if single else "<Q", struct.pack("<f" if single else "<d", v))[0]


def layout(digits, top, minus):
    """Larp's notation for digits with their first one at 10**top."""
    if top < -4 or top >= 17:
        text = digits[0] + ("." + digits[1:] if len(digits) > 1 else "")
        text += f"e{'-' if top < 0 else '+'}{abs(top):02}"
    elif top < 0:
        text = "0." + "0" * (-top - 1) + digits
    elif len(digits) <= top + 1:
        text = digits + "0" * (top + 1 - len(digits))
    else:
        text = digits[:top + 1] + "." + digits[top + 1:]
    return "-" * minus + text


def shortest(v, single=False):
    """repr() is the shortest text for a double. Search for singles."""
    if math.isnan(v):
        return "nan"
    if math.isinf(v):
        return "inf" if v > 0 else "-inf"
    minus = math.copysign(1, v) < 0
    if v == 0:
        return "-0" if minus else "0"
    if not single:
        text = f"{abs(v)!r}"
        mantissa, _, exp = text.partition("e")
        whole, _, part = mantissa.partition(".")
        digits = (whole + part).lstrip("0")
        top = int(exp or 0) + (len(whole) - 1 if whole != "0" else len(digits) - len(part) - 1)
    else:
        for n in range(1, 10):
            text = f"{abs(v):.{n - 1}e}"
            mantissa, exp = text.split("e")
            if nearest(Fraction(text), 24, -149, 128) == abs(v):
                break
        # Another text of this length may be nearer to an irregular boundary.
        digits, top = mantissa.replace(".", ""), int(exp)
    return layout(digits.rstrip("0"), top, minus)


def doubles(r, count):
    edges = [0.0, -0.0, 1.0, 0.1, 0.2, 0.3, 1 / 3, 5e-324, 2.2250738585072014e-308, 2.225073858507201e-308,
             1.7976931348623157e308, math.inf, -math.inf, math.nan, 1e16, 1e17, 1e22, 1e23, 9007199254740993.0,
             123456789012345680.0, 1e-4, 1e-5, 0.00012345, 4.35, 2.675, 1.005, 0.5, 1.5, 2.5]
    edges += [math.ldexp(1, e) for e in range(-1074, 1024)]
    edges += [math.nextafter(math.ldexp(1, e), d) for e in range(-1074, 1024) for d in (0, math.inf)]
    edges += [float(f"1e{e}") for e in range(-323, 309)]
    for _ in range(count):
        k = r.random()
        if k < .5:
            edges.append(struct.unpack("<d", struct.pack("<Q", r.getrandbits(64)))[0])
        elif k < .8:
            edges.append(round(r.uniform(-1e6, 1e6), r.randrange(8)))
        else:
            edges.append(float(r.randrange(10**r.randrange(1, 19))) / 10**r.randrange(20))
    return edges


def texts(r, count):
    out = ["0", "-0", "1", "1.0", "0.1", "1e5", "1E5", "1e+5", "1e-5", "", "-", ".", "1.", ".5", "1e", "1e+", "e5", "+1",
           " 1", "1 ", "0x10", "1.2.3", "1e5.5", "--1", "nan", "inf", "1e400", "-1e400", "1e-400", "0e999999999999",
           "1e999999999999999999999", "1e-999999999999999999999", "9007199254740993", "9007199254740992.999999999999999",
           "9007199254740993.00000000000000000000000000000000000000000000000001", "2.4703282292062327e-324",
           "2.4703282292062328e-324", "1.7976931348623158e308", "1.7976931348623159e308", "3.4028235677973366e38",
           "3.4028235677973365e38", "1.000000059604644775390625", "1.000000059604644775390625000001",
           "0." + "0" * 400 + "1e400", "1" + "0" * 400 + "e-400", "9" * 900, "9" * 900 + "e-700", "0" * 500 + "7"]
    for _ in range(count):
        k = r.random()
        if k < .35:
            digits = str(r.randrange(10**r.randrange(1, 25)))
            cut = r.randrange(len(digits) + 1)
            text = (digits[:cut] or "0") + ("." + digits[cut:] if cut < len(digits) else "")
            out.append("-" * (r.random() < .3) + text + (f"e{r.randrange(-345, 312)}" if r.random() < .6 else ""))
        elif k < .7:
            # A decimal at, just below or just above the middle of two floats.
            single = r.random() < .5
            width, low, high = (24, -149, 104) if single else (53, -1074, 971)
            m, e = r.getrandbits(width - 1) | r.getrandbits(1) << (width - 1), r.randrange(low, high)
            if r.random() < .8:
                e = r.randrange(-90, 90) if single else r.randrange(-140, 140)
            half = (2 * m + 1) * Fraction(2) ** (e - 1)
            scale = max(0, 1 - e)
            whole = half * 10**scale
            assert whole.denominator == 1
            digits = str(whole.numerator)
            if r.random() < .4 and len(digits) > 25:
                digits = digits[:r.randrange(20, len(digits))] + "1"
                scale = scale - (len(str(whole.numerator)) - len(digits))
                out.append(f"{digits}e{-scale}")
            else:
                tail = r.choice(["", "", "0", "0000000001", "1"])
                out.append(f"{digits}{tail}e{-scale - len(tail)}" if r.random() < .8 else
                           f"{digits}.{tail or 0}e{-scale}")
        else:
            out.append(repr(struct.unpack("<d", struct.pack("<Q", r.getrandbits(64)))[0]))
    return out


def model(text, single):
    body = text[1:] if text.startswith("-") else text
    mantissa, mark, exp = body.replace("E", "e").partition("e")
    whole, dot, part = mantissa.partition(".")
    plain = exp[1:] if exp[:1] in ("+", "-") else exp
    ok = whole.isdigit() and (part.isdigit() if dot else not part) and (plain.isdigit() if mark else not plain)
    if not ok or not text.isascii():
        return 1, 0
    minus = text.startswith("-")
    if not (whole + part).strip("0"):
        v = 0.0
    elif abs(int(exp or 0)) > 5000:
        v = math.inf if int(exp) > 0 else 0.0
    else:
        x = Fraction(int(whole + part)) * Fraction(10) ** (int(exp or 0) - len(part))
        v = nearest(x, *((24, -149, 128) if single else (53, -1074, 1024)))
    return (2, 0) if math.isinf(v) else (0, bits(-v if minus else v, single))


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--count", type=int, default=100_000)
    a.add_argument("--seed", type=int, default=1)
    a = a.parse_args()
    r = random.Random(a.seed)
    bad = 0

    def check(name, got, want, source):
        nonlocal bad
        miss = [(s, g, w) for s, g, w in zip(source, got, want, strict=True) if g != w]
        print(f"{name}: {len(source)} cases, {len(miss)} differ")
        for m in miss[:5]:
            print("   ", *m)
        bad += len(miss)

    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        api = load(Path(folder))
        values = doubles(r, a.count)
        room = ct.create_string_buffer(len(values) * 340)
        packed = (ct.c_uint64 * len(values))(*map(bits, values))
        n = api.show_all(packed, ct.c_uint64(len(values)), 0, room)
        check("show f64", unpack(room.raw[:n]), [shortest(v) for v in values], values)

        small = [struct.unpack("<f", struct.pack("<I", r.getrandbits(32)))[0] for _ in range(a.count // 4)]
        small += [math.ldexp(1, e) for e in range(-149, 128)] + [0.1, 0.2, 0.3, 1.1, 16777216.0, 3.4028234663852886e38]
        small = [struct.unpack("<f", struct.pack("<f", v))[0] for v in small]
        packed = (ct.c_uint64 * len(small))(*(bits(v, True) for v in small))
        n = api.show_all(packed, ct.c_uint64(len(small)), 1, room)
        got = unpack(room.raw[:n])
        # A text that is no longer and reads back exactly is a shortest one. Below a
        # power of two it need not be the nearest decimal of that length.
        want = [g if len(g) <= len(w) and g not in ("nan",) and not math.isinf(v) and
                nearest(Fraction(g), 24, -149, 128) == v else w
                for v, g, w in zip(small, got, (shortest(v, True) for v in small))]
        check("show f32", got, want, small)

        digits = bytes(r.randrange(18) if r.random() < .5 else r.randrange(5) for _ in values)
        packed = (ct.c_double * len(values))(*values)
        n = api.fixed_all(packed, digits, ct.c_uint64(len(values)), room)
        check("fixed", unpack(room.raw[:n]), [f"{v:.{d}f}" for v, d in zip(values, digits)], list(zip(values, digits)))

        cases = texts(r, a.count // 2)
        blob, ends = b"", []
        parts = [t.encode() for t in cases]
        for p in parts:
            ends.append((ends[-1] if ends else 0) + len(p))
        blob = b"".join(parts)
        marks = (ct.c_uint32 * len(cases))(*ends)
        for single in (0, 1):
            status, out = (ct.c_uint8 * len(cases))(), (ct.c_uint64 * len(cases))()
            api.parse_all(blob, marks, ct.c_uint64(len(cases)), single, status, out)
            check(f"parse f{32 if single else 64}", list(zip(status, out)), [model(t, single) for t in cases], cases)
        if os.name == "nt":
            ct.WinDLL("kernel32").FreeLibrary(ct.c_void_p(api._handle))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
