"""Validate the full matrix locally. Only --execute calls the paid model CLI."""
import argparse
import json
from pathlib import Path
import subprocess as sp
import sys
from extended import TASKS, verify


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--models", nargs="+", required=True)
    cli.add_argument("--langs", nargs="+", choices=["larp","rust","zig","blood"], default=["larp","rust","zig"])
    cli.add_argument("--card", choices=["full", "short"], default="full")
    cli.add_argument("--samples", type=int, default=2)
    cli.add_argument("--jobs", type=int, choices=range(1,5), default=2)
    cli.add_argument("--output", type=Path, default=Path("target/agent-matrix"))
    cli.add_argument("--execute", action="store_true", help="spend account credits and run generated programs locally")
    opt = cli.parse_args()
    if len(set(opt.models)) != len(opt.models) or opt.samples < 1:
        cli.error("provide distinct models and a positive sample count")
    if len(set(opt.langs)) != len(opt.langs):
        cli.error("provide distinct languages")
    verify()
    if "larp" in opt.langs:
        guide = "docs/card.md" if opt.card == "full" else "bench/agents/short.md"
        print(guide, (Path(__file__).resolve().parents[2] / guide).stat().st_size, "bytes per prompt")
    count = sum(1+bool(t.then) for t in TASKS)*len(opt.langs)*len(opt.models)*opt.samples
    print(count, "planned stages before repairs")
    if not opt.execute:
        print("local validation only")
        return
    opt.output.mkdir(parents=True,exist_ok=False)
    summary = {}
    for i,model in enumerate(opt.models):
        out = opt.output / f"model-{i}.json"
        sp.run([sys.executable, Path(__file__).with_name("run.py"), "--suite", "extended", "--model", model,
                "--card", opt.card, "--samples", str(opt.samples), "--jobs", str(opt.jobs), "--langs", *opt.langs, "--output", out], check=True)
        summary[model] = json.loads(out.read_text(encoding="utf-8"))["summary"]
        (opt.output / "summary.json").write_text(json.dumps(summary,indent=2)+"\n", encoding="utf-8")


if __name__ == "__main__":
    main()
