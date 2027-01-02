"""Time a checked change to one of 1,000 functions in a warm Windows server."""
import argparse
from pathlib import Path
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release06 import LARP, Server, p95, program  # noqa: E402


def measure(compilers, rounds):
    source = program(1000)
    modes = ("put", "replace", "cases")
    servers = {name: Server(path) for name, path in compilers.items()}
    try:
        for mode in modes:
            samples = {name: [] for name in servers}
            rev = {name: s.ask(op="open", source=source, reply="brief")[2]["result"]["rev"]
                   for name, s in servers.items()}
            prior = source.splitlines()[-2]
            for i in range(rounds + 20):
                k = i % 199
                fn = f"(fn step999 ((x u64) (y u64)) u64 (if (> x y) (+ x {k}) y))"
                edit = {"put": fn} if mode == "put" else {"replace": [prior, fn]}
                # The boundary moves on every edit. Reusing the last result would fail.
                data = f"{199 - k} {200 - k} 500"
                cases = [{"stdin": data, "stdout": "2\n"}, {"stdin": "", "stdout": "0\n"}]
                for name in (servers if i % 2 else reversed(servers)):
                    server = servers[name]
                    req = dict(op="apply", base=rev[name], edits=[edit])
                    if mode == "cases":
                        req["cases"] = cases
                    took, _, reply = server.ask(**req)
                    result = reply["result"]
                    assert result["rev"] != rev[name] and result["changed"] == ["step999"]
                    rev[name] = result["rev"]
                    if mode == "cases":
                        assert result["cases"] == {"passed": 2}
                    else:
                        assert server.ask(op="run", cases=cases)[2]["result"] == {"passed": 2}
                    if i >= 20:
                        samples[name].append(took)
                prior = fn
            for name, times in samples.items():
                print(mode, name, f"median {median(times):.3f} ms, p95 {p95(times):.3f} ms")
    finally:
        for server in servers.values():
            server.close()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--compiler", type=Path, default=LARP)
    cli.add_argument("--baseline", type=Path, help="another build with replace and cases")
    cli.add_argument("--rounds", type=int, default=100)
    opt = cli.parse_args()
    if opt.rounds < 1:
        cli.error("--rounds must be positive")
    compilers = {"current": opt.compiler.resolve()}
    if opt.baseline:
        compilers["baseline"] = opt.baseline.resolve()
    measure(compilers, opt.rounds)
