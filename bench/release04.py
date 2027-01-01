"""Reproduce Larp 0.3.0 vs 0.4.0 compile, cache, storage and CPU samples."""
import argparse
import json
import os
from pathlib import Path
import platform
from statistics import median
import subprocess as sp
import tempfile
from time import perf_counter_ns
import winreg

from compare import ROOT, ZIG, sample
from agent_check import FILES, measure
from race import round_order


SEARCH = """(var total 0)
(for b (chunks)
  (var pos (len b))
  (for i 0 (len b)
    (if (== (get b i) 255) (do (set pos i) (break))))
  (+= total pos))
(print total)"""
FLAT = "(var total 0)" + "".join(
    f"(buf b{i} u8 4194304)(let n{i} (read b{i}))(+= total (count_eq (slice b{i} 0 n{i}) 10))"
    for i in range(4)) + "(print total)"
COUNT = "(print(sum b(chunks)(count_eq b 10)))"


def stats(rows):
    return {"median": {k: median(r[k] for r in rows) for k in rows[0]}, "samples": rows}


def files(path):
    fs = [p for p in path.rglob("*") if p.is_file()]
    return {"files": len(fs), "obj": sum(p.suffix == ".obj" for p in fs),
            "bytes": sum(p.stat().st_size for p in fs)}


def run(args, work):
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as k:
        cpu = winreg.QueryValueEx(k, "ProcessorNameString")[0].strip()
    keys = ["old", "new"]
    compilers = dict(old=args.old.resolve(), new=args.new.resolve())
    res = {"cpu": cpu, "os": platform.platform(), "cpus": args.cpus, "rounds": args.rounds,
           "build_rounds": args.build_rounds, "zig": sp.check_output([ZIG,"version"],text=True).strip(),
           "compilers": {}, "disk": {}, "builds": {}, "cases": {}, "agent": {}}
    envs = {}
    for key, path in compilers.items():
        version = sp.check_output([path, "--version"], text=True).strip()
        assert version == {"old":"larp 0.3.0","new":"larp 0.4.0"}[key]
        res["compilers"][key] = dict(version=version, bytes=path.stat().st_size)
        cache = work / key
        envs[key] = dict(os.environ, ZIG_GLOBAL_CACHE_DIR=str(cache / "zig"),
                         LARP_CACHE_DIR=str(cache / "index"))
        envs[key].pop("ZIG_LOCAL_CACHE_DIR", None)

    def build(key, source, dest, flags=()):
        before = perf_counter_ns()
        raw = sp.check_output([compilers[key],"build","-","--json",*flags,"-o",dest],
                              input=source.encode(), env=envs[key], timeout=60)
        wall = (perf_counter_ns()-before)/1e6
        report = json.loads(raw)
        assert report["binary_bytes"] == dest.stat().st_size
        return report, round(wall,4)

    # No processor pinning for build times. Interleave first and repeated
    # builds, discard one warmup, and check output outside the timed interval.
    for stem, flags, answer in [("hello", [], b"larp\n144\n"), ("lf", [], b"1\n"),
                                ("add", ["--native"], b"64\n")]:
        src = (ROOT / f"examples/{stem}.larp").read_text()
        rows = {k: [] for k in keys}
        for i in range(args.build_rounds+1):
            for key in (keys if i%2 else keys[::-1]):
                dest = work / f"{stem}-{key}.exe"
                dest.unlink(missing_ok=True)
                first, a = build(key, src, dest, flags)
                again, b = build(key, src, dest, flags)
                assert not first.get("up_to_date") and bool(again.get("up_to_date")) == (key=="new")
                assert sp.check_output([dest],input=b"7 15 42\n",timeout=10) == answer
                if i: rows[key].append(dict(first_ms=a, repeat_ms=b, exe_bytes=dest.stat().st_size))
        res["builds"][stem] = {k: stats(rows[k]) for k in keys}
        print(stem, [res["builds"][stem][k]["median"] for k in keys], flush=True)

    for k in keys:
        res["disk"][k] = files(work / k)
        res["disk"][k]["index_bytes"] = files(work / k / "index")["bytes"]

    # All builds finish before setting process affinity for native samples.
    block = bytes(range(256))*256
    cases = {"search": (SEARCH, b"\x01"*65535+b"\xff", 2048, 65535*2048),
             "count": (COUNT, block, 2048, 256*2048),
             "flat": (FLAT, block, 256, 256*256)}
    for name, (src, data, copies, expected) in cases.items():
        case = res["cases"][name] = dict(bytes=len(data)*copies, answer=expected, images={})
        for key in keys:
            dest = work / f"{name}-{key}.exe"
            report, _ = build(key, src, dest)
            case["images"][key] = {k:report[k] for k in ("binary_bytes","buffer_bytes","storage_bytes")}

    def paired(fn):
        rows = {key: [] for key in keys}
        for key in round_order(0, args.cpus, keys):
            fn(key)
        for i in range(args.rounds):
            for key in round_order(i, args.cpus, keys):
                rows[key].append(fn(key))
        return {key:stats(rows[key]) for key in keys}

    for name, (src,data,copies,expected) in cases.items():
        with tempfile.TemporaryFile(dir=work) as inp:
            for _ in range(copies):
                inp.write(data)
            inp.flush()
            results = paired(lambda k: sample(work / f"{name}-{k}.exe", inp, f"{expected}\n".encode()))
        res["cases"][name].update(results)
        print(name,[results[k]["median"] for k in keys],flush=True)

    large = "".join(f"(let item{i} {i})" for i in range(40000)) + "(print item39999)"
    examples = [(ROOT/f"examples/{stem}.larp").read_text() for stem in FILES]
    for name, count, programs in [("large",1,[large]),("validate",2046,examples), ("check",2046,examples)]:
        op = "check" if name == "check" else "validate"
        payload = b"".join((json.dumps({"id":i,"op":op,"source":f"; request {i}\n"+programs[i%len(programs)]})+"\n").encode()
                           for i in range(count))
        results = paired(lambda k: measure(compilers[k],payload,count,minimal=op=="validate"))
        res["agent"][name] = dict(requests=count, **results)
        print(name,[results[k]["median"] for k in keys],flush=True)
    return res


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--old",type=Path,default=ROOT/"target/baseline/larp-0.3.0.exe")
    cli.add_argument("--new",type=Path,default=ROOT/"larp.exe")
    cli.add_argument("--rounds",type=int,default=12)
    cli.add_argument("--build-rounds",type=int,default=6)
    cli.add_argument("--cpus",nargs="+",type=int,default=[0,2,4,6,8,10])
    cli.add_argument("--output",type=Path,default=ROOT/"out/compare/release04.json")
    args = cli.parse_args()
    if min(args.rounds,args.build_rounds)<1: cli.error("rounds must be positive")
    with tempfile.TemporaryDirectory() as work:
        result = run(args, Path(work))
    args.output.parent.mkdir(exist_ok=True,parents=True)
    args.output.write_text(json.dumps(result,indent=2)+"\n",encoding="utf-8")
