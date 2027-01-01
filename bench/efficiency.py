"""Reproduce Larp 0.2 vs 0.3 measurements on Windows x64."""
import argparse
import json
import os
from pathlib import Path
import platform
from statistics import median
import subprocess as sp
import sys
import tempfile
import winreg

from agent_check import FILES, measure
from compare import ROOT, LARP, ZIG, sample
from race import round_order


OLD = ROOT / "target/baseline/larp-0.2.0.exe"
SCOPE = """(do (buf b u8 4194304) (let n (read b))
    (set total (+ total (count_eq (slice b 0 n) 10))))"""
MEMORY = "(fn main () i32 (var total 0)" + SCOPE * 4 + "(print total) 0)"
INNER = "(for i 0 (len b) (set total (+ total (u64 (get b i)))))"
INIT = """(buf b u8 65536) (assert (== (read b) 65536))
    (var total 0) (for k 0 8192 (put b k (u8 (+ k 1))) """
BYTES = "(fn main () i32 " + INIT + INNER + ") (print total) 0)"
SHORT = INIT + "(+= total (sum b))) (print total)"


def example(name):
    return (ROOT / "examples" / f"{name}.larp").read_text(encoding="utf-8")


def run_rounds(rounds, cpus, variants, run):
    results = {key: [] for key in variants}
    for key in round_order(0, cpus, list(variants)):
        run(key)
    for i in range(rounds):
        for key in round_order(i, cpus, list(variants)):
            results[key].append(run(key))
    result = {}
    for key, rows in results.items():
        med = {k: median(s[k] for s in rows) for k in rows[0]}
        result[key] = {"median": med, "samples": rows}
        print(key, med, flush=True)
    return result


def agent(args, large=False):
    count = 1 if large else args.requests
    programs = (["(fn main () i32 " + "".join(f"(let item{i} {i})" for i in range(40000))
                 + "(print item39999) 0)"] if large else list(map(example, FILES)))
    variants = {"old_check": (args.old, "check"), "new_check": (LARP, "check"),
                "new_validate": (LARP, "validate")}
    streams = {op: b"".join((json.dumps({"op": op, "source": programs[i % len(programs)],
                                        "id": i}) + "\n").encode() for i in range(count))
               for op in ("check", "validate")}

    def run(key):
        compiler, op = variants[key]
        return measure(compiler, streams[op], count, minimal=op == "validate")

    return {"files": ["40000 scalar bindings"] if large else FILES, "requests": count,
            "input_bytes": {k: len(v) for k, v in streams.items()},
            **run_rounds(args.rounds, args.cpus, variants, run)}


def tokenizer():
    # Optional, kept out of the compiler and runtime.
    sys.path.insert(0, str(ROOT / "target/metrics-deps"))
    os.environ.setdefault("TIKTOKEN_CACHE_DIR", str(ROOT / "target/tokens"))
    import tiktoken
    print("tiktoken", tiktoken.__version__)
    return tiktoken.get_encoding("o200k_base")


def lengths(old, enc, tmp):
    cases = {
        "hello": ('(fn main () i32 (print "larp") 0)', '(print "larp")', b"", b"larp\n"),
        "add": ("""(fn main () i32 (buf b u8 8192) (var n 0)
                  (for_u64 x b (set n (+ n x))) (print n) 0)""",
                example("add"), b"10 11 21", b"42\n"),
        "pipe": ("""(fn main () i32 (buf b u8 16384)
                   (while true (let n (read b)) (if (== n 0) (break)) (write b n)) 0)""",
                 example("pipe"), b"abc\0\xff", b"abc\0\xff"),
        "lf": ("""(fn main () i32 (buf b u8 65536) (var n 0)
                  (while true (let k (read b)) (if (== k 0) (break))
                    (set n (+ n (count_eq (slice b 0 k) 10)))) (print n) 0)""",
               example("lf"), b"one\ntwo\nthree", b"2\n"),
        "squares": ("""(fn main () i32 (var n 0)
                      (for i 1 101 (set n (+ n (* i i)))) (print n) 0)""",
                    "(print (sum i 1 101 (* i i)))", b"", b"338350\n"),
    }
    data = {}
    for task, (before, after, stdin, answer) in cases.items():
        data[task] = {}
        for key, compiler, src in [("old", old, before), ("new", LARP, after)]:
            compact = sp.check_output([compiler, "compact", "-"], input=src.encode()).strip()
            exe = tmp / f"{task}-{key}.exe"
            sp.check_output([compiler, "build", "-", "-o", exe], input=compact)
            if sp.check_output([exe], input=stdin, timeout=10) != answer:
                raise RuntimeError(f"wrong output on {task} for {key}")
            info = {"compact": compact.decode(), "bytes": len(compact)}
            if enc:
                info["tokens"] = len(enc.encode_ordinary(compact.decode()))
            data[task][key] = info
    return data


def build(compiler, src, dest):
    report = json.loads(sp.check_output([compiler, "build", "-", "--json", "--native", "-o", dest],
                                        input=src.encode()))
    return {"exe_bytes": dest.stat().st_size, "declared": report["buffer_bytes"],
            "storage": report.get("storage_bytes", report["buffer_bytes"])}


def disk(old, tmp):
    sizes = {}
    for name in [*FILES, "numbers", "steps_fast"]:
        src = example(name) if name != "steps_fast" else (ROOT / "bench/steps_fast.larp").read_text()
        sizes[name] = {key: build(c, src, tmp / "disk.exe")["exe_bytes"]
                       for key, c in [("old", old), ("new", LARP)]}
    return sizes


def workloads(args, tmp):
    block = bytes(range(256)) * 256
    # Touch a different byte per pass so the sum cannot be loop-invariant.
    expected = 0
    current = sum(block)
    for k in range(8192):
        current += ((k + 1) & 255) - block[k]
        expected += current
    cases = {
        "byte_sum": (BYTES, SHORT, block, expected),
        "scopes": (MEMORY, None, block * 256, 65536),
        "numbers": (example("numbers"), example("add"), b"7 15 42\n" * (1 << 20), 64 << 20),
    }
    result = {}
    # Finish compilation before restricting the measuring process to one CPU.
    for key, (src, short, data, answer) in cases.items():
        variants = {"old": (args.old, src), "new": (LARP, src)}
        if short:
            variants["short"] = (LARP, short)
        builds = {v: build(c, code, tmp / f"{key}-{v}.exe") for v, (c, code) in variants.items()}
        result[key] = {"input_bytes": len(data), "answer": answer, "builds": builds}
    for key, (_, _, data, answer) in cases.items():
        print(key, flush=True)
        with tempfile.TemporaryFile(dir=tmp) as source:
            source.write(data)
            source.flush()
            output = f"{answer}\n".encode()
            rows = run_rounds(args.rounds, args.cpus, result[key]["builds"],
                              lambda v: sample(tmp / f"{key}-{v}.exe", source, output))
            result[key].update(rows)
    return result


def main(args):
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as k:
        cpu = winreg.QueryValueEx(k, "ProcessorNameString")[0].strip()
    versions = {key: {"version": sp.check_output([p, "--version"], text=True).strip(),
                      "exe_bytes": p.stat().st_size} for key, p in [("old", args.old), ("new", LARP)]}
    if versions["old"]["version"] != "larp 0.2.0":
        raise ValueError("use the released Larp 0.2.0 executable with --old")
    enc = tokenizer() if args.tokens else None
    result = {"cpu": cpu, "os": platform.platform(), "zig": sp.check_output([ZIG, "version"], text=True).strip(),
              "rounds": args.rounds, "cpus": args.cpus, "warmups": 1, "compilers": versions,
              "tokenizer": enc.name if enc else None, "build": "speed --native for disk and workloads"}
    with tempfile.TemporaryDirectory() as work:
        tmp = Path(work)
        result["source"] = lengths(args.old, enc, tmp)
        result["disk"] = disk(args.old, tmp)
        result["cases"] = workloads(args, tmp)
        result["agent"] = agent(args)
        result["large"] = agent(args, large=True)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--old", type=Path, default=OLD)
    cli.add_argument("--rounds", type=int, default=18)
    cli.add_argument("--cpus", nargs="+", type=int, default=[0])
    cli.add_argument("--requests", type=int, default=2046)
    cli.add_argument("--tokens", action="store_true", help="count o200k_base tokens with tiktoken")
    cli.add_argument("--output", type=Path, default=ROOT / "out/compare/efficiency.json")
    options = cli.parse_args()
    if options.requests < 1 or options.rounds < 1:
        cli.error("requests and rounds must be positive")
    main(options)
