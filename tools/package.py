"""Bundle the local release, reference, examples and sources for Windows x64."""
import argparse
import json
from pathlib import Path
import subprocess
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
with zipfile.ZipFile(root / "out/larp-language.vsix") as extension:
    if json.loads(extension.read("extension/package.json"))["version"] != version:
        raise SystemExit("rebuild the editor extension for this release")
target = root / "out" / f"larp-{version}-windows-x64.zip"
files = [root / name for name in (
    "README.md", "CHANGELOG.md", "Cargo.toml", "Cargo.lock", "build.rs", "larp.exe",
    ".gitignore", ".vscode/tasks.json", "out/larp-language.vsix",
)]
# Build the shipped applications directly from the packaged sources.
for stem, suffix, mode in [("counter", "", "speed"), ("fingerprint", "", "speed"),
                           ("dashboard", "", "speed"), ("studio", "", "speed"),
                           ("fingerprint", "-small", "size")]:
    app = root / "out" / f"{stem}{suffix}.exe"
    subprocess.run([compiler, "build", root / "examples" / f"{stem}.larp", "--opt", mode,
                    "--fresh", "-o", app], check=True)
    files.append(app)

for folder in ("assets", "src", "src/lower", "src/ir", "tests", "docs", "bench", "bench/peers", "bench/agents", "examples", "tools", "editors/vscode"):
    files.extend(f for f in (root / folder).iterdir() if f.is_file() and f.suffix not in (".pyc", ".pdb"))

cli = root / "out" / f"larp-{version}-cli-windows-x64.zip"
packages = [(target, files, compiler), (cli, [compiler], compiler)]
if args.small_cli:
    small = root / "target/small/larp.exe"
    small_zip = root / "out" / f"larp-{version}-small-cli-windows-x64.zip"
    assert json.loads(subprocess.check_output([small, "spec"])) == spec
    packages.append((small_zip, [small], small))
for path, entries, binary in packages:
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as package:
        for source in sorted(entries):
            package.write(source, "larp.exe" if source == binary else source.relative_to(root))
    with zipfile.ZipFile(path) as package:
        assert package.testzip() is None
        assert package.read("larp.exe") == binary.read_bytes()
        print(f"{path} | {len(package.namelist())} files | {path.stat().st_size} bytes")
