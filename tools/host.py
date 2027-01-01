"""Compile src/ir/host.c to src/ir/host.obj, which larp.exe embeds.

    python tools/host.py            rewrite the object
    python tools/host.py --check    fail when the stored object is out of date
"""
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "src/ir/host.c"
OBJECT = SOURCE.with_suffix(".obj")


def compile_host(*flags):
    zig = shutil.which("zig")
    if not zig:
        sys.exit("zig is not on PATH")
    lib = pathlib.Path(zig).resolve().parent / "lib/include"
    done = subprocess.run(
        [zig, "clang", "-cc1", "-triple", "x86_64-unknown-windows-gnu", "-emit-obj",
         "-mrelocation-model", "pic", "-pic-level", "2", "-mframe-pointer=none",
         "-ffp-contract=off", "-std=c11", "-fms-extensions", "-ffreestanding", "-DNDEBUG",
         "-nostdsysteminc", "-internal-isystem", str(lib), "-target-cpu", "x86-64",
         "-tune-cpu", "generic", "-O2", "-vectorize-loops", "-vectorize-slp",
         "-ffunction-sections", "-fdata-sections", "-main-file-name", "host.c",
         *flags, "-x", "c", SOURCE.name, "-o", "-"],
        cwd=SOURCE.parent, capture_output=True)
    if done.returncode:
        sys.exit(done.stderr.decode(errors="replace"))
    # The header holds the only time stamp.
    return done.stdout[:4] + bytes(4) + done.stdout[8:]


if __name__ == "__main__":
    for path, new in [(OBJECT, compile_host()),
                      (SOURCE.with_name("linux.obj"), compile_host("-DL_LINUX", "-U_WIN32", "-U_WIN64"))]:
        if "--check" in sys.argv[1:]:
            if path.read_bytes() != new:
                sys.exit(f"{path.name} is out of date, run python tools/host.py")
            print("ok ", path.name)
        else:
            path.write_bytes(new)
            print(f"{len(new)} bytes  {path}")
