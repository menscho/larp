"""Counters of one Windows process: cycles, time and peak memory."""
import ctypes as ct
import os
from pathlib import Path
import subprocess as sp
import time

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / "larp.exe"
if not LARP.exists():
    LARP = ROOT / "target/release/larp.exe"
if os.name != "nt":
    raise SystemExit("The process counters in this benchmark require Windows.")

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

