"""Compare Windows PE sizes and process cycles with Clang, from the pinned Larp 0.6.

    python tools/sizes.py --json bench/sizes.json

Runs get empty stdin. Console cycles include all work through exit (including fixed workloads like
sort). GUI programs run hidden until input idle, then receive WM_CLOSE.
library.larp has no entry point and is compiled via imports.larp.
"""
import argparse
import ctypes as ct
import json
from pathlib import Path
from statistics import median, mean
import subprocess as sp
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
from codegen import reference
from compare import LARP, get_cycles
from race import pin
from test_ui import callback, enum, owner, post, win, w

idle = win("WaitForInputIdle", w.DWORD, w.HANDLE, w.DWORD)


def close_windows(p):
    if idle(int(p._handle), 15000):
        raise RuntimeError(f"{p.args} did not reach input idle")

    @callback
    def visit(h, _):
        pid = w.DWORD()
        owner(h, ct.byref(pid))
        if pid.value == p.pid:
            post(h, 16, 0, 0)
        return True

    enum(visit, 0)


def sample(path, gui):
    info = sp.STARTUPINFO()
    if gui:
        info.dwFlags |= sp.STARTF_USESHOWWINDOW
        info.wShowWindow = sp.SW_HIDE
    with sp.Popen([path], stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.PIPE, startupinfo=info) as p:
        try:
            if gui:
                close_windows(p)
            out, err = p.communicate(timeout=30)
        finally:
            if p.poll() is None:
                p.kill()
        if p.returncode or err:
            raise RuntimeError((path, p.returncode, err))
        cycles = ct.c_uint64()
        if not get_cycles(int(p._handle), ct.byref(cycles)):
            raise ct.WinError(ct.get_last_error())
        return out, cycles.value


def measure(paths, gui, rounds, random):
    runs = {k: [] for k in paths}
    for i in range(rounds + 1):
        output = {}
        for k in (paths if i % 2 else reversed(paths)):
            output[k], cycles = sample(paths[k], gui)
            if i:
                runs[k].append(cycles)
        if random:
            for data in output.values():
                assert len(data) == 65 and len(bytes.fromhex(data.decode())) == 32
        elif len(set(output.values())) != 1:
            raise RuntimeError((paths, output))
    row = {}
    for k in paths:
        row[k + "_bytes"] = paths[k].stat().st_size
        row[k + "_cycles"] = int(median(runs[k]))
    row["cycle_ratio"] = round(median(a / b for a, b in zip(runs["fast"], runs["cc"])), 4)
    return row


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("-r", "--rounds", type=int, default=7)
    cli.add_argument("--cpu", type=int, default=4)
    cli.add_argument("--json", type=Path)
    opt = cli.parse_args()
    if opt.rounds < 1:
        cli.error("need at least one measured round")
    rows = {}
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        programs = {}
        for folder in ("examples", "bench"):
            for src in sorted((ROOT / folder).glob("*.larp")):
                if src.name == "library.larp":
                    continue
                paths = {}
                for mode, compiler in (("fast", LARP), ("cc", reference())):
                    dest = Path(tmp) / f"{folder}-{src.stem}-{mode}.exe"
                    report = json.loads(sp.check_output([compiler, "build", src, "--backend", mode,
                                                         "--opt", "speed", "--json", "--fresh", "-o", dest]))
                    assert report["backend"] == mode
                    paths[mode] = dest
                programs[src.relative_to(ROOT).as_posix()] = paths, report.get("subsystem") == "windows"
        pin(opt.cpu)
        print(f"{'source':28} {'fast B':>7} {'cc B':>7} {'fast cycles':>12} {'cc cycles':>12} {'ratio':>7}")
        for name, (paths, gui) in programs.items():
            r = rows[name] = measure(paths, gui, opt.rounds, name == "examples/token.larp")
            print(f"{name:28} {r['fast_bytes']:7} {r['cc_bytes']:7} {r['fast_cycles']:12}"
                  f" {r['cc_cycles']:12} {r['cycle_ratio']:7.3f}", flush=True)
    stats = {k: sum(r[k] for r in rows.values()) for k in ("fast_bytes", "cc_bytes")}
    stats["mean_size_ratio"] = round(mean(r["fast_bytes"] / r["cc_bytes"] for r in rows.values()), 4)
    stats["mean_cycle_ratio"] = round(mean(r["cycle_ratio"] for r in rows.values()), 4)
    print(stats)
    if opt.json:
        doc = {"rounds": opt.rounds, "cpu": opt.cpu, **stats, "programs": rows}
        opt.json.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
