"""Check historical Windows source archives with the current compiler."""
import argparse
import json
from pathlib import Path
import subprocess as sp
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SAMPLES = {
    "add": (b"10 20 12", b"42\n"),
    "bytes": (b"\xff\0\1", b"256\n"),
    "lf": (b"\n\0abc\n", b"2\n"),
    "pipe": (b"\xff\0\x01", b"\xff\0\x01"),
    "range": (b"", b"338350\n"),
}


def verify(compiler, spec, archive, version, folder):
    with zipfile.ZipFile(archive) as z:
        old = json.loads(z.read("docs/spec.json"))
        assert old["version"] == version
        assert set(old["serve"]["operations"]) <= set(spec["serve"]["operations"])
        # Only read sources. Never install or execute an archived compiler.
        sources = [p for p in z.namelist() if p.startswith("examples/") and p.endswith(".larp")]
        for name in sources:
            path = folder / name
            assert path.resolve().is_relative_to(folder)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(z.read(name))
    for name in sources:
        result = sp.run([compiler, "check", name, "--json"], cwd=folder, capture_output=True, timeout=30)
        assert result.returncode == 0 and json.loads(result.stdout)["ok"], (version, name, result)
    for name, (stdin, expected) in SAMPLES.items():
        result = sp.run([compiler, "eval", f"examples/{name}.larp"], cwd=folder, input=stdin,
                        capture_output=True, timeout=30)
        assert (result.returncode, result.stdout, result.stderr) == (0, expected, b""), (version, name, result)
    print(version, len(sources), "sources checked,", len(SAMPLES), "output fixtures passed")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--compiler", type=Path, default=ROOT / "larp.exe")
    cli.add_argument("--archives", type=Path, default=ROOT / "out")
    opt = cli.parse_args()
    compiler = opt.compiler.resolve()
    spec = json.loads(sp.check_output([compiler, "spec"], timeout=30))
    for version in ("0.4.0", "0.5.0", "0.6.0"):
        with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
            verify(compiler, spec, opt.archives / f"larp-{version}-windows-x64.zip", version, Path(tmp).resolve())
