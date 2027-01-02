"""Compile the runtime objects in src/ir, which larp.exe embeds.

    python tools/host.py            rewrite the object
    python tools/host.py --test     compare both x64 CPU paths with eval
    python tools/host.py --check    fail when the stored object is out of date
"""
import os
import pathlib
import re
import shutil
import struct
import tempfile
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "src/ir/host.c"


def strip_coff(obj):
    """Keep external symbols and relocation targets. Larp links each section
    independently and never reads file records or auxiliary symbol records."""
    sections, table, count = struct.unpack_from("<H4xII", obj, 2)
    out = bytearray(obj[:table])
    out[4:8] = bytes(4)  # Timestamp
    refs = {}
    for i in range(sections):
        start, n = struct.unpack_from("<I4xH", obj, 20 + 40 * i + 24)
        for j in range(n):
            at = start + 10 * j + 4
            index, = struct.unpack_from("<I", obj, at)
            refs.setdefault(index, []).append(at)

    i = kept = 0
    while i < count:
        at = table + 18 * i
        kind, extra = obj[at + 16:at + 18]
        if kind == 2 or i in refs:
            for at_ref in refs.pop(i, ()):
                struct.pack_into("<I", out, at_ref, kept)
            out.extend(obj[at:at + 17])
            out.append(0)
            kept += 1
        i += 1 + extra
    if refs or i != count:
        sys.exit("invalid COFF symbol reference")
    struct.pack_into("<I", out, 12, kept)
    out.extend(obj[table + 18 * count:])  # String table
    return bytes(out)


def compile_host(source, *flags):
    zig = shutil.which("zig")
    if not zig:
        sys.exit("zig is not on PATH")
    lib = pathlib.Path(zig).resolve().parent / "lib/include"
    sdk = ["-fgnuc-version=4.2.1", "-internal-isystem", str(lib.parent / "libc/include/any-windows-any")]
    arm = "-DL_ARM" in flags
    arch = "aarch64" if arm else "x86_64"
    fast = source == SOURCE and not arm and "-DL_MAC_X64" not in flags
    # MSVC COFF gives vector constants separate sections. Otherwise any
    # one vector loop pulls in the whole runtime's constant pool.
    abi = "msvc" if fast else "gnu"
    done = subprocess.run(
        [zig, "clang", "-cc1", "-triple", f"{arch}-unknown-windows-{abi}", "-emit-obj",
         "-mrelocation-model", "pic", "-pic-level", "2", "-mframe-pointer=none",
         "-ffp-contract=off", "-std=c11", "-fms-extensions", "-ffreestanding", "-DNDEBUG",
         "-nostdsysteminc", "-internal-isystem", str(lib), "-target-cpu", "generic" if arm else "x86-64",
         "-tune-cpu", "generic",
         *(["-O2", "-vectorize-loops", "-vectorize-slp"] if fast else ["-Oz"]),
         "-ffunction-sections", "-fdata-sections", "-main-file-name", source.name,
         *(["-fno-unroll-loops"] if source == SOURCE else []),
         *(sdk if source.name == "windows.c" else []), *flags, "-x", "c", source.name, "-o", "-"],
        cwd=source.parent, capture_output=True)
    if done.returncode:
        sys.exit(done.stderr.decode(errors="replace"))
    return strip_coff(done.stdout)


def compile_wasi():
    wasi = subprocess.check_output(["zig", "cc", "-target", "wasm32-freestanding",
                                    "-E", "-P", "-ffreestanding", "-DL_WASI", SOURCE.name],
                                   cwd=SOURCE.parent, text=True)
    exports = [s for s in re.findall(r"\b(host_\w+)\(", wasi) if "worker" not in s] + ["host_more"]
    folder = ROOT / "target"
    folder.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=folder) as work:
        dest = pathlib.Path(work) / "host.wasm"
        subprocess.run(["zig", "cc", "-target", "wasm32-freestanding", "-Oz", "-ffreestanding",
                        "-std=c11", "-mbulk-memory", "-ffp-contract=off", "-DL_WASI",
                        "-Wl,--no-entry", "-Wl,--export-memory", "-Wl,--strip-all",
                        *["-Wl,--export=" + s for s in exports], SOURCE.name, "-o", dest],
                       cwd=SOURCE.parent, check=True)
        return dest.read_bytes()


def test_host():
    larp = ROOT / "larp.exe"
    search = """(buf b u8 130) (put b 63 42)
            (for v 41 44
              (var at 999)
              (let key (u8 v))
              (for i 0 (len b)
                (if (== (get b i) key) (do (set at i) (break))))
              (print at))"""
    short = "(print 7) (buf b u8 5) (var n 0) (for i 0 6 (set n (+ n (u64 (get b i))))) (print n)"
    ramp = "(buf a u8 1027) (for j 0 1027 (put a j (u8 j))) (print (sum a))"
    cases = [
        ("""(buf a u64 257) (buf b u64 257)
            (for j 0 257 (put a j (* j 77777777777)) (put b j (- 0 j)))
            (print (sum x a (popcnt x)))
            (var total 7)
            (for k 1 257
              (for j k 257 (+= total (popcnt (^ (get a j) (get b (- j k))))))
              (print total))""", b""),
        ("""(buf a u8 256) (print 17)
            (for y 0 16 (for x 0 16 (put a (+ (* y 16) x 1) 7)))""", b""),
        ("""(buf a u8 256) (print 18)
            (for y 0 16 (for x 0 16 (put a (- (+ (* y 16) x) 1) 7)))""", b""),
        ("""(for l (lines 128)
              (for i 0 9 (print (word l i) "/" (part l ',' i))))""",
         b"".join(b" " * i + b"ab,,c  d\te\r  ,xx,,\n" for i in range(34))),
        ("""(for l (lines 32)
              (for i 0 19 (print (word l i) "/" (part l ',' i) "/" (part l 0 i))))""",
         b"".join((b"\t,a,,b c\x00,x\r,\t  y,z"[k:] + b"x"*18)[:n] + b"\n"
                  for n in range(7, 19) for k in range(18))),
        ("""(for b (chunks)
              (for i 0 256
                (let k (u8 i))
                (print (count x b (< x k)) " " (count x b (<= x k)) " "
                       (count x b (> x k)) " " (count x b (>= x k)) " "
                       (count x b (!= x k)) " " (count x b (== x k)))))""",
         bytes(range(256)) + b"abc"),
        ("""(buf a u8 65567) (for i 0 (len a) (put a i 255))
            (print (sum i 0 (len a) (* (& i 31) (u64 (get a i)))))""", b""),
        (search, b""), (short, b""), (ramp, b""),
        ("(print 17) (buf a bool 100) (var i 7) (while (< i 130) (put a i true) (set i (+ i 7)))", b""),
        ("""(for l (lines 512) (print (utf8_len l)))""",
         b"".join(b"a"*i + code + b"z"*35 + b"\n" for i in range(28, 67)
                  for code in (b"\xf0\x90\x80\x80", b"\xed\xa0\x80", b"\xc2\x80",
                               b"\xe0\x9f\xbf", b"\xf4\x90\x80\x80", b"\xe2\x82\xac"))),
        ("(print (sum b (chunks) (count_eq b 255)))", b"\xff"*65537+b"x"*130),
        ("""(buf a u8 1027) (buf b u8 1027)
            (for j 0 1027 (put a j 254))
            (map x a (+ x 3))
            (for j 0 1027 (put b j (get a j)))
            (print (sum b))""", b""),
        ("""(buf a f64 161) (buf b f64 161)
            (for i 0 161 (put a i (f64 i)) (put b i (f64 (% i 7))))
            (for k 0 7
              (let s (get a k))
              (for j 0 23
                (+= (get a (+ (* k 23) j)) (* s (get b (+ (* k 23) j))))))
            (print (sum a))""", b""),
        ("""(for step 1 133
              (buf a bool 26013)
              (var i (% (* step 13) 37))
              (while (< i (len a)) (put a i true) (set i (+ i step)))
              (var n 0)
              (for j 0 (len a)
                (if (get a j) (continue))
                (set n (+ n j)))
              (print i (count_eq a true) n))""", b""),
        ("(for x (lines 1024) (print (len x)))", b"x"*65 + b"\r\n" + b"z"*32),
        ("(for x (words 15) (print (len x)))",
         (b"abc de\txy\r\n" + b"k"*15 + b" ")*320 + b"q"*16 + b" end"),
        ("(for x (words 1024) (print (len x)))", b"x"*63 + b"\t" + b"z"*32),
        ("(print (sum (ints)))", b"42 111111111111111 1 "*100),
        ("""(buf b u8 256) (buf c u8 256) (let n (read b)) (copy b c)
            (for i 0 64
              (let s (slice c i (- n i)))
              (print (find_eq s 10) (sum s) (count_eq s 97) (utf8_valid s)))""",
         b"a"*96 + b"\n" + b"a"*33 + b"\xf0\x9f\x90\x88" + b"x"*64 + b"\xff"),
        ("""(fn digit ((x u8)) u8 (if (< x 10) (+ x '0') (+ x 87)))
            (buf src u8 256) (buf dst u8 512)
            (for n (chunks 256)
              (for i 0 (len n)
                (let b (get n i))
                (put dst (* i 2) (digit (>> b 4)))
                (put dst (+ (* i 2) 1) (digit (& b 15))))
              (print (sum (slice dst 0 (* (len n) 2)))))""",
         bytes(range(256)) + bytes(range(17))),
        ("""(buf image u8 1024) (buf out u8 1024)
            (for i 0 1024 (put image i (u8 (* i 7))))
            (for y 1 15
              (for x 1 63
                (let p (+ (* y 64) x))
                (var total 0)
                (for row 0 3
                  (let j (+ (- p 64) (* row 64)))
                  (+= total (+ (u64 (get image (- j 1))) (u64 (get image j)) (u64 (get image (+ j 1))))))
                (put out p (u8 (/ total 9)))))
            (print (sum v out (u64 v)))""",
         b""),
        ("""(buf out u8 256) (var hash 0)
            (for line (lines 256)
              (let n (len line))
              (for i 0 n (put out i (get line (- (- n 1) i))))
              (for v (slice out 0 n) (set hash (+ (* hash 31) (u64 v)))))
            (print hash)""",
         b"short\n0123456789abcdef\n0123456789abcdefghijklmnop\n" + b"x"*97 + b"\n"),
    ]
    for ty in ("u32", "u64", "f32", "f64"):
        cases.append((f"""(buf a {ty} 263)
            (for j 0 263 (put a j 9))
            (map x a (+ x 1)) (map x a (* x 3)) (map x a (- x 2))
            (put a 249 7)
            (for i 0 263
              (let b (slice a 1 (+ i 1)))
              (print (sum b) " " (count_eq b 28) " " (find_eq b 7) " " (find_eq b 2)))""", b""))
    for ty, top in (("u32", 2**32-1), ("u64", 2**64-1)):
        cases.append((f"""(buf a {ty} 257)
            (for j 0 257 (put a j {top}))
            (print (sum a))
            (map x a (+ x 2))
            (print (sum a) " " (find_eq a 1) " " (count_eq a 1))
            (print 17)
            (for j 0 258 (put a j 42))""", b""))
    cases.append(("""(buf a f64 259)
        (put a 0 1.0e20) (put a 1 1.0) (put a 2 -1.0e20) (put a 3 2.0)
        (var total 3.0) (for x (slice a 3 259) (+= total x))
        (print (sum a) " " total)
        (put a 15 -0.0) (put a 16 (sqrt -1.0))
        (print (find_eq a -0.0) " " (count_eq a 0.0) " " (find_eq a (get a 16)))""", b""))

    def run(cmd, data):
        result = subprocess.run(cmd, input=data, capture_output=True, timeout=15)
        assert result.returncode in (0, 101), result
        return result.returncode, result.stdout, result.stderr

    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        src = pathlib.Path(tmp) / "host.larp"
        for code, data in cases:
            src.write_text(code)
            want = run([larp, "eval", src], data)
            paths = [src.with_suffix(f".{i}.exe") for i in range(2)]
            env = os.environ.copy()
            env.pop("LARP_NO_AVX2", None)
            for path in paths:
                subprocess.check_output([larp, "build", src, "--backend", "fast",
                                         "--fresh", "-o", path], env=env)
                assert run([path], data) == want, (code, path)
                env["LARP_NO_AVX2"] = "1"
            assert paths[0].read_bytes() != paths[1].read_bytes()
    print("ok  host dispatch")


if __name__ == "__main__":
    if "--test" in sys.argv:
        sys.exit(test_host())
    arm = ("-DL_ARM", "-U_WIN32", "-U_WIN64", "-fno-jump-tables")
    io = SOURCE.with_name("unix_io.c")
    for path, new in [(SOURCE.with_name("mac.obj"), compile_host(SOURCE, "-DL_MAC_X64", *arm[1:])),
                      (SOURCE.with_name("arm.obj"), compile_host(SOURCE, *arm)),
                      (SOURCE.with_name("arm_linux.obj"), compile_host(io, *arm, "-DL_LINUX")),
                      (SOURCE.with_name("arm_mac.obj"), compile_host(io, *arm)),
                      (SOURCE.with_suffix(".obj"), compile_host(SOURCE)),
                      (SOURCE.with_name("linux.obj"), compile_host(SOURCE, "-DL_LINUX", "-U_WIN32", "-U_WIN64")),
                      (SOURCE.with_suffix(".wasm"), compile_wasi()),
                      *((SOURCE.with_name(f"{name}.obj"), compile_host(SOURCE.with_name(f"{name}.c")))
                        for name in ("system", "windows"))]:
        if "--check" in sys.argv[1:]:
            if path.read_bytes() != new:
                sys.exit(f"{path.name} is out of date, run python tools/host.py")
            print("ok ", path.name)
        else:
            path.write_bytes(new)
            print(f"{len(new)} bytes  {path}")
