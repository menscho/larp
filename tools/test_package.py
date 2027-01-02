"""Smoke-test both Windows archives using only their extracted executables."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]
SPEC = json.loads((ROOT / "docs/spec.json").read_text(encoding="utf-8"))
VERSION = SPEC["version"]


def stale_extension(root):
    # A previous build can have the same version but lack the language server.
    for folder in ("tools", "docs", "editors/vscode", "out"):
        (root / folder).mkdir(parents=True)
    for file in ("larp.exe", "docs/spec.json", "tools/package.py", "editors/vscode/server.js"):
        shutil.copyfile(ROOT / file, root / file)
    for stale in (False, True):
        with zipfile.ZipFile(root / "out/larp-language.vsix", "w") as extension:
            extension.writestr("extension/package.json", json.dumps({"version": VERSION}))
            if stale:
                extension.writestr("extension/server.js", b"old")
        p = sp.run([sys.executable, root / "tools/package.py"], cwd=root, capture_output=True, timeout=30)
        assert p.returncode and b"rebuild the editor extension" in p.stderr and b"server.js" in p.stderr, p
        assert not list((root / "out").glob("*.zip"))


def verify(kind, path):
    archive = ROOT / "out" / f"larp-{VERSION}{kind}-windows-x64.zip"
    with zipfile.ZipFile(archive) as package:
        assert package.testzip() is None
        assert all(i.date_time == (1980, 1, 1, 0, 0, 0) for i in package.infolist())
        assert len(set(package.namelist())) == len(package.namelist())
        if kind:
            assert package.namelist() == ["larp.exe"]
        package.extractall(path)
    exe = path / "larp.exe"
    master = ROOT / ("target/small/larp.exe" if kind == "-small-cli" else "larp.exe")
    assert exe.read_bytes() == master.read_bytes()

    def cli(*args, data=b""):
        return sp.check_output([exe, *args], input=data, cwd=path, timeout=30)

    assert json.loads(cli("spec")) == SPEC
    src = b"(print (sum (ints)))"
    request = json.dumps({"id": 1, "op": "validate", "source": src.decode()})
    assert json.loads(cli("serve", data=request.encode())) == {"id": 1, "ok": True}
    batch = {"op": "run", "source": src.decode(), "cases": [
        {"stdin": "10 32", "stdout": "42\n"}, {"stdin": "", "stdout": "0\n"}]}
    assert json.loads(cli("serve", data=json.dumps(batch).encode()))["result"] == {"passed": 2}
    cli("build", "-", "--fresh", "-o", "add.exe", "--max-storage", "65600", data=src)
    assert sp.check_output([path / "add.exe"], input=b"10 20 12", cwd=path, timeout=10) == b"42\n"
    if kind:
        print(f"{kind[1:]} archive passed")
        return
    for app in ("counter.exe","fingerprint.exe","dashboard.exe","studio.exe"):
        assert (path / "out" / app).read_bytes() == (ROOT / "out" / app).read_bytes()
    for folder in ("src", "src/check", "src/ir", "src/ir/build", "src/ir/opt", "tests", "docs", "bench", "bench/peers", "bench/agents", "bench/held", "bench/kernels", "examples", "examples/extern", "std", "std/linux", "tools"):
        for file in (ROOT / folder).iterdir():
            if file.is_file() and file.suffix not in (".pyc", ".pdb"):
                assert (path / folder / file.name).read_bytes() == file.read_bytes(), file
    with zipfile.ZipFile(path / "out/larp-language.vsix") as extension:
        assert json.loads(extension.read("extension/package.json"))["version"] == VERSION
        for name in ("extension.js", "server.js"):
            assert extension.read("extension/" + name) == (path / "editors/vscode" / name).read_bytes()
        for name in ("snippets.json", "larp.tmLanguage.json", "language-configuration.json"):
            assert json.loads(extension.read("extension/" + name)) == json.loads(
                (path / "editors/vscode" / name).read_bytes())
    sources = [*path.glob("examples/**/*.larp"), *path.glob("bench/*.larp")]
    for file in sources:
        src = file.read_bytes()
        compact = cli("compact", str(file))
        assert cli("compact", "-", data=compact) == compact
        original = json.loads(cli("check", str(file), "--json"))
        original["file"] = "-"
        assert original == json.loads(cli("check", "-", "--json", data=compact)), file
    assert cli("run", "examples/lf.larp", data=b"\n\0abc\n") == b"2\n"
    assert cli("run", "examples/bytes.larp", data=b"\xff\0\x01") == b"256\n"
    assert cli("run", "examples/pipe.larp", data=b"\xff\0\x01") == b"\xff\0\x01"
    assert cli("run", "examples/range.larp") == b"338350\n"
    assert cli("run", "examples/csv.larp", data=b'"x\ny",z,\r\n') == b'"x\ny",z,""\n'
    assert cli("run", "examples/sealed.larp") == b"abc"
    assert cli("run", "examples/filter.larp", data=b"8firstA.2") == b"FIRST"
    assert cli("run", "examples/sha256.larp", data=b"abc") == b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n"
    cli("build", "examples/fingerprint.larp", "--fresh", "-o", "ui.exe")
    assert b"Microsoft.Windows.Common-Controls" in (path / "ui.exe").read_bytes()
    print(f"Full archive passed, {len(sources)} sources round-tripped")


if __name__ == "__main__":
    options = argparse.ArgumentParser(description=__doc__)
    options.add_argument("--small-cli",action="store_true")
    args = options.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        stale_extension(Path(tmp) / "Stale editor")
        if args.small_cli:
            verify("-small-cli", Path(tmp) / "Small CLI")
        verify("-cli", Path(tmp) / "CLI")
        verify("", Path(tmp) / "Full package")
