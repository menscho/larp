"""Bundle the local release, reference, examples and sources for Windows x64."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import zipfile

options = argparse.ArgumentParser(description=__doc__)
options.add_argument("--small-cli", action="store_true", help="also ship the optional Cargo small profile")
args = options.parse_args()
root = Path(__file__).resolve().parents[1]
spec = json.loads((root / "docs/spec.json").read_text(encoding="utf-8"))
version = spec["version"]
compiler = root / "larp.exe"
if (subprocess.check_output([compiler, "--version"], text=True).strip() != f"larp {version}"
        or json.loads(subprocess.check_output([compiler, "spec"])) != spec):
    raise SystemExit("rebuild larp.exe to match docs/spec.json")
editor = root / "editors/vscode"
try:
    with zipfile.ZipFile(root / "out/larp-language.vsix") as extension:
        if json.loads(extension.read("extension/package.json"))["version"] != version:
            raise ValueError("version mismatch")
        for path in sorted(editor.iterdir()):
            if path.suffix in (".js", ".json", ".png", ".md"):
                name = "readme.md" if path.name == "README.md" else path.name
                if extension.read("extension/" + name) != path.read_bytes():
                    raise ValueError(f"stale {name}")
except (KeyError, OSError, ValueError, zipfile.BadZipFile) as e:
    raise SystemExit(f"rebuild the editor extension for this release ({e})") from e
target = root / "out" / f"larp-{version}-windows-x64.zip"
files = [root / name for name in (
    "README.md", "CHANGELOG.md", "Cargo.toml", "Cargo.lock", "build.rs", "larp.exe",
    ".gitignore", ".vscode/tasks.json", "out/larp-language.vsix",
)]
# Build the shipped applications directly from the packaged sources.
for stem in ("counter", "fingerprint", "dashboard", "studio"):
    app = root / "out" / f"{stem}.exe"
    subprocess.run([compiler, "build", root / "examples" / f"{stem}.larp", "-o", app], check=True)
    files.append(app)

for folder in ("assets", "src", "src/check", "src/ir", "src/ir/build", "src/ir/opt", "tests", "docs", "bench", "bench/peers", "bench/agents", "bench/held", "bench/kernels", "examples", "examples/extern", "std", "std/linux", "tools", "editors/vscode"):
    files.extend(f for f in (root / folder).iterdir() if f.is_file() and f.suffix not in (".pyc", ".pdb"))

cli = root / "out" / f"larp-{version}-cli-windows-x64.zip"
packages = [(target, files, compiler), (cli, [compiler], compiler)]
if args.small_cli:
    small = root / "target/small/larp.exe"
    small_zip = root / "out" / f"larp-{version}-small-cli-windows-x64.zip"
    assert json.loads(subprocess.check_output([small, "spec"])) == spec
    packages.append((small_zip, [small], small))
(root / "target").mkdir(exist_ok=True)
for path, entries, binary in packages:
    with tempfile.NamedTemporaryFile(dir=root / "target", delete=False) as f:
        temp = Path(f.name)
    try:
        with zipfile.ZipFile(temp, "w") as package:
            for source in sorted(entries):
                name = "larp.exe" if source == binary else source.relative_to(root).as_posix()
                # ZipInfo's fixed epoch keeps local modification times out of releases.
                info = zipfile.ZipInfo(name)
                info.create_system = 0
                info.external_attr = 0x20
                package.writestr(info, source.read_bytes(), zipfile.ZIP_DEFLATED, compresslevel=9)
        with zipfile.ZipFile(temp) as package:
            if package.testzip() is not None or package.read("larp.exe") != binary.read_bytes():
                raise ValueError(f"invalid package {path.name}")
            count = len(package.namelist())
        temp.replace(path)
        print(f"{path} | {count} files | {path.stat().st_size} bytes")
    finally:
        temp.unlink(missing_ok=True)
