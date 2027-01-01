"""Verify Windows x64 file sections, directory RVAs and unwind ranges."""
from pathlib import Path
import struct
import sys
import subprocess as sp
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def verify(path):
    data = path.read_bytes()

    def unpack(fmt, offset):
        return struct.unpack_from("<" + fmt, data, offset)

    pe, = unpack("I", 60)
    assert unpack("4sH", pe) == (b"PE\0\0", 0x8664)
    count, = unpack("H", pe + 6)
    optional_size, = unpack("H", pe + 20)
    header = pe + 24
    assert unpack("H", header) == (0x20B,)
    align, = unpack("I", header + 36)
    headers, = unpack("I", header + 60)
    assert align == 512 and headers == ((header+optional_size+count*40+511)//512)*512
    assert unpack("II", header+112+4*8) == (0,0)
    sections = {}
    for i in range(count):
        at = header + optional_size + i * 40
        name, size, base, raw, start = unpack("8s4I", at)
        flags, = unpack("I", at + 36)
        assert start + raw <= len(data)
        assert start % align == 0 and raw % align == 0
        assert not raw or start >= headers
        sections[name.rstrip(b"\0")] = (base, size, raw, start, flags)
    assert sections[b".text"][3] == headers
    assert b".buildid" not in sections and b".pdata" not in sections
    code, length, _, _, flags = sections[b".text"]
    assert flags & 0xE0000000 == 0x60000000
    base, size, raw, start, flags = sections[b".rdata"]
    assert flags & 0xE0000000 == 0x40000000

    def offset(rva, n):
        assert base <= rva and rva + n <= base + min(raw, size), (path, rva, n)
        return start + rva - base

    def directory(index, stride):
        rva, n = unpack("II", header + 112 + index * 8)
        assert n and n % stride == 0
        return offset(rva, n), n // stride

    # Only LLD adds a debug directory. The built-in linker needs none.
    debug, entries = directory(6, 28) if any(unpack("II", header + 160)) else (0, 0)
    for i in range(entries):
        n, rva, file_offset = unpack("3I", debug + 28 * i + 16)
        if n:
            assert offset(rva, n) == file_offset
    at, functions = directory(3, 12)
    previous_end = code
    for i in range(functions):
        first, end, unwind = unpack("3I", at + 12 * i)
        assert previous_end <= first < end <= code + length
        previous_end = end
        info = offset(unwind, 4)
        assert data[info] & 7 in (1, 2)
        offset(unwind, 4 + data[info + 2] * 2)
    return functions


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        exe = Path(tmp) / "check.exe"
        count = functions = 0
        for src in sorted((ROOT / "examples").glob("*.larp")):
            if src.name == "library.larp":
                # Standalone library has no entry point. imports.larp links it.
                continue
            modes = [[], ["--native"], ["--opt", "size"]]
            if "--fast" in sys.argv:
                modes.append(["--backend", "fast"])
            for flags in modes:
                sp.check_output([ROOT / "larp.exe", "build", src, "--fresh", *flags, "-o", exe])
                if flags == ["--backend", "fast"] and src.stem in ("hello", "scale", "imports", "ratio"):
                    assert exe.stat().st_size == 1536, src
                if flags == ["--backend", "fast"] and src.stem in ("add", "pipe", "words"):
                    assert (b"GetConsoleMode" in exe.read_bytes()) == (src.stem != "add"), src
                    if src.stem == "words":
                        assert exe.stat().st_size <= 7680
                functions += verify(exe)
                count += 1
        print(f"Checked {count} PE images and {functions} unwind ranges")
