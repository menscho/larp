"""Compile the runtime objects in src/ir, which larp.exe embeds.

    python tools/host.py            rewrite the object
    python tools/host.py --check    fail when the stored object is out of date
"""
import pathlib
import re
import shutil
import tempfile
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "src/ir/host.c"


def compile_host(source, *flags):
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
         "-tune-cpu", "generic",
         *(["-O2", "-vectorize-loops", "-vectorize-slp"] if source == SOURCE else ["-Oz"]),
         "-ffunction-sections", "-fdata-sections", "-main-file-name", source.name,
         *(sdk if source.name == "windows.c" else []), *flags, "-x", "c", source.name, "-o", "-"],
        cwd=source.parent, capture_output=True)
    if done.returncode:
        sys.exit(done.stderr.decode(errors="replace"))
    # The header holds the only time stamp.
    return done.stdout[:4] + bytes(4) + done.stdout[8:]


def compile_wasi():
    exports = [s for s in re.findall(r"\b(host_\w+)\(", SOURCE.read_text()) if "worker" not in s] + ["host_more"]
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


if __name__ == "__main__":
    for path, new in [(SOURCE.with_suffix(".obj"), compile_host(SOURCE)),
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
