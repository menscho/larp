"""Compile the runtime objects in src/ir, which larp.exe embeds.

    python tools/host.py            rewrite the object
    python tools/host.py --check    fail when the stored object is out of date
"""
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCES = ("host.c", "system.c", "windows.c")


def compile_host(source):
    zig = shutil.which("zig")
    if not zig:
        sys.exit("zig is not on PATH")
    lib = pathlib.Path(zig).resolve().parent / "lib/include"
    sdk = ["-fgnuc-version=4.2.1", "-internal-isystem", str(lib.parent / "libc/include/any-windows-any")]
    done = subprocess.run(
        [zig, "clang", "-cc1", "-triple", "x86_64-unknown-windows-gnu", "-emit-obj",
         "-mrelocation-model", "pic", "-pic-level", "2", "-mframe-pointer=none",
         "-ffp-contract=off", "-std=c11", "-fms-extensions", "-ffreestanding", "-DNDEBUG",
         "-nostdsysteminc", "-internal-isystem", str(lib), "-target-cpu", "x86-64",
         "-tune-cpu", "generic", "-O2", "-vectorize-loops", "-vectorize-slp",
         "-ffunction-sections", "-fdata-sections", "-main-file-name", source.name,
         *(sdk if source.name == "windows.c" else []), "-x", "c", source.name, "-o", "-"],
        cwd=source.parent, capture_output=True)
    if done.returncode:
        sys.exit(done.stderr.decode(errors="replace"))
    # The header holds the only time stamp.
    return done.stdout[:4] + bytes(4) + done.stdout[8:]


if __name__ == "__main__":
    for name in SOURCES:
        source = ROOT / "src/ir" / name
        obj = source.with_suffix(".obj")
        new = compile_host(source)
        if "--check" in sys.argv[1:]:
            if obj.read_bytes() != new:
                sys.exit(f"{obj.name} is out of date, run python tools/host.py")
            print(f"ok  {obj.name}")
        else:
            obj.write_bytes(new)
            print(f"{len(new)} bytes  {obj}")
