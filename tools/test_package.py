"""Smoke-test both Windows archives using only their extracted executables."""
import argparse
import json
from pathlib import Path
import subprocess as sp
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]
SPEC = json.loads((ROOT / "docs/spec.json").read_text(encoding="utf-8"))
VERSION = SPEC["version"]


def verify(kind, path):
    archive = ROOT / "out" / f"larp-{VERSION}{kind}-windows-x64.zip"
    with zipfile.ZipFile(archive) as package:
        assert package.testzip() is None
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
    cli("build", "-", "--fresh", "-o", "add.exe", "--max-storage", "65600", data=src)
    assert sp.check_output([path / "add.exe"], input=b"10 20 12", cwd=path, timeout=10) == b"42\n"
    if kind:
        print(f"{kind[1:]} archive passed")
        return
    for app in ("counter.exe","fingerprint.exe","dashboard.exe","studio.exe"):
        assert (path / "out" / app).read_bytes() == (ROOT / "out" / app).read_bytes()
    for folder in ("src", "src/check", "src/ir", "src/ir/build", "src/ir/opt", "tests", "docs", "bench", "bench/peers", "bench/agents", "examples", "examples/extern", "std", "tools"):
        for file in (ROOT / folder).iterdir():
            if file.is_file() and file.suffix not in (".pyc", ".pdb"):
                assert (path / folder / file.name).read_bytes() == file.read_bytes(), file
    with zipfile.ZipFile(path / "out/larp-language.vsix") as extension:
        assert json.loads(extension.read("extension/package.json"))["version"] == VERSION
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
    with tempfile.TemporaryDirectory() as tmp:
        if args.small_cli:
            verify("-small-cli", Path(tmp) / "Small CLI")
        verify("-cli", Path(tmp) / "CLI")
        verify("", Path(tmp) / "Full package")
