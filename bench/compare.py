"""Build matched Windows x64 kernels and record independent process samples."""
import argparse
import ctypes as ct
import json
import os
from pathlib import Path
import platform
from statistics import median
import subprocess as sp
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "out" / "bench"
ZIG = os.getenv("LARP_ZIG", "zig")
LARP = ROOT / "larp.exe"
if not LARP.exists():
    LARP = ROOT / "target/release/larp.exe"
if os.name != "nt":
    raise SystemExit("The process counters in this benchmark require Windows.")

import winreg

class Memory(ct.Structure):
    _fields_ = [
        ("cb", ct.c_uint32), ("faults", ct.c_uint32),
        ("peak_ws", ct.c_size_t), ("ws", ct.c_size_t),
        ("peak_paged", ct.c_size_t), ("paged", ct.c_size_t),
        ("peak_nonpaged", ct.c_size_t), ("nonpaged", ct.c_size_t),
        ("commit", ct.c_size_t), ("peak_commit", ct.c_size_t),
    ]


def api(dll, name, *types):
    fn = getattr(ct.WinDLL(dll, use_last_error=True), name)
    fn.argtypes = types
    fn.restype = ct.c_int
    return fn


u64ptr = ct.POINTER(ct.c_uint64)
get_memory = api("psapi", "GetProcessMemoryInfo", ct.c_void_p, ct.POINTER(Memory), ct.c_uint32)
get_times = api("kernel32", "GetProcessTimes", ct.c_void_p, *([u64ptr] * 4))
get_cycles = api("kernel32", "QueryProcessCycleTime", ct.c_void_p, u64ptr)


def peak_memory(handle):
    # Windows retains the high-water marks until the last process handle closes.
    mem = Memory()
    mem.cb = ct.sizeof(mem)
    if not get_memory(handle, ct.byref(mem), mem.cb):
        raise ct.WinError(ct.get_last_error())
    if not mem.peak_ws:
        raise RuntimeError("no peak working set recorded")
    return {"peak_working_set_bytes": mem.peak_ws, "peak_commit_bytes": mem.peak_commit}


def sample(exe, src, answer):
    src.seek(0)
    start = time.perf_counter_ns()
    with sp.Popen([str(exe)], stdin=src, stdout=sp.PIPE, stderr=sp.PIPE) as p:
        handle = int(p._handle)
        # Each workload emits one short line. Wait on the process handle so
        # periodic memory polling doesn't preempt the benchmark on a shared core.
        try:
            p.wait(timeout=20)
        except sp.TimeoutExpired:
            p.kill()
            raise RuntimeError(f"{exe} timed out") from None
        wall = (time.perf_counter_ns() - start) / 1e6
        out, err = p.communicate()
        if p.returncode or out != answer or err:
            raise RuntimeError(f"{exe} returned {p.returncode}, stdout={out!r}, stderr={err!r}")
        times = [ct.c_uint64() for _ in range(4)]
        cycles = ct.c_uint64()
        if not get_times(handle, *(ct.byref(t) for t in times)) or not get_cycles(handle, ct.byref(cycles)):
            raise ct.WinError(ct.get_last_error())
        return {"cpu_ms": (times[2].value + times[3].value) / 10000,
                "cycles": cycles.value, **peak_memory(handle),
                "wall_ms": round(wall, 4)}


def build(name, source):
    larp, c = [OUT / f"{name}-{lang}.exe" for lang in ("larp", "c")]
    report = json.loads(sp.check_output([LARP, "build", source, "--json", "--native", "-o", larp], cwd=ROOT))
    sp.run([ZIG, "cc", "-std=c11", "-ffp-contract=off", "-fno-math-errno",
            "-O3", "-march=native", "-nostdlib", "-ffreestanding", "-fno-stack-protector",
            "-s", "-Wl,--subsystem,console", "-Wl,--entry,mainCRTStartup", "-lkernel32",
            f"bench/{name}.c", "-o", c], check=True, cwd=ROOT)
    return {"larp": larp, "c": c}, report["buffer_bytes"]


def run(n, output):
    OUT.mkdir(parents=True, exist_ok=True)
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
        cpu = winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
    doc = {"cpu": cpu, "os": platform.platform(), "rounds": n,
           "larp": sp.check_output([LARP, "--version"], text=True).strip(),
           "zig": sp.check_output([ZIG, "version"], text=True).strip(),
           "config": "Zig cc -O3 -march=native, same C runtime and entry, 1 warmup per language, alternating order",
           "cases": {}}
    with tempfile.TemporaryFile(dir=OUT) as src:
        for name, source, answer in [
            ("steps", "bench/steps.larp", b"131434424\n"),
            ("lines", "examples/lines.larp", b"1048576\n"),
        ]:
            if name == "lines":
                chunk = bytes(range(256)) * 4096
                for _ in range(256):
                    src.write(chunk)
                src.flush()
            exes, storage = build(name, source)
            results = {"source": source, "expected": answer.decode().strip(),
                       "input_bytes": os.fstat(src.fileno()).st_size, "larp_buffer_bytes": storage}
            samples = {k: [] for k in exes}
            for exe in exes.values():
                sample(exe, src, answer)
            for i in range(n):
                for lang in list(exes)[::1 if i % 2 == 0 else -1]:
                    samples[lang].append(sample(exes[lang], src, answer))
            for lang, rows in samples.items():
                med = {key: median(r[key] for r in rows) for key in rows[0]}
                med["binary_bytes"] = exes[lang].stat().st_size
                results[lang] = {"median": med, "samples": rows}
                print(name, lang, med)
            doc["cases"][name] = results
    output.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--rounds", default=9, type=int)
    cli.add_argument("--output", type=Path, default=OUT / "results.json")
    args = cli.parse_args()
    if args.rounds < 1:
        cli.error("--rounds must be positive")
    run(args.rounds, args.output)
