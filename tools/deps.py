"""Pin single-file libraries. Ordinary Larp builds never fetch code."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, build_opener

LIMIT = 4 << 20


def package(root, name):
    if not re.fullmatch(r"[a-zA-Z][a-zA-Z0-9_-]{0,62}", name):
        raise ValueError("expected a short package name")
    path = root / "packages" / (name + ".larp")
    if path.resolve() != path or getattr(os.path, "isreserved", lambda p: False)(path):
        raise ValueError("package paths must be regular local paths")
    return path


def digest(data):
    return hashlib.sha256(data).hexdigest()


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("use the final HTTPS URL for the pinned file")


def read(root, source, expected):
    if expected is not None and not re.fullmatch("[a-f0-9]{64}", expected):
        raise ValueError("expected a SHA-256 digest in lowercase hex")
    url = urlsplit(source)
    if url.scheme:
        if url.scheme != "https" or not url.hostname or url.username or url.password or url.fragment:
            raise ValueError("expected an HTTPS URL without credentials or fragment")
        if not expected:
            raise ValueError("remote sources require --sha256")
        with build_opener(NoRedirect).open(source, timeout=30) as reply:
            data = reply.read(LIMIT + 1)
    else:
        path = (root / source).resolve()
        if not path.is_relative_to(root) or path.suffix != ".larp" or Path(source).is_absolute():
            raise ValueError("local sources must be relative .larp files inside the project")
        with path.open("rb") as f:
            data = f.read(LIMIT + 1)
    if len(data) > LIMIT:
        raise ValueError("source exceeds 4 MiB")
    data.decode("utf-8")
    if expected and digest(data) != expected:
        raise ValueError("SHA-256 mismatch")
    return data


def write(path, data):
    path.parent.mkdir(exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        temp = Path(f.name)
        try:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        except BaseException:
            f.close()
            temp.unlink(missing_ok=True)
            raise
    try:
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--root", type=Path, default=Path.cwd())
    commands = cli.add_subparsers(dest="cmd", required=True)
    add = commands.add_parser("add")
    add.add_argument("name")
    add.add_argument("source")
    add.add_argument("--sha256")
    commands.add_parser("sync")
    commands.add_parser("check")
    args = cli.parse_args()
    root = args.root.resolve()
    lock = root / "larp.lock"
    if lock.is_symlink():
        cli.error("a symlink cannot be the lockfile")
    pins = json.loads(lock.read_text(encoding="utf-8")) if lock.exists() else {}
    if not isinstance(pins, dict) or not all(isinstance(pin, dict) and
            isinstance(pin.get("source"), str) and isinstance(pin.get("sha256"), str) for pin in pins.values()):
        cli.error("invalid larp.lock")
    if len({name.lower() for name in pins}) != len(pins):
        cli.error("package names must differ by more than case")
    if args.cmd == "add":
        if any(name.lower() == args.name.lower() and name != args.name for name in pins):
            cli.error("package names must differ by more than case")
        path = package(root, args.name)
        data = read(root, args.source, args.sha256)
        if path.exists() and digest(path.read_bytes()) != pins.get(args.name, {}).get("sha256"):
            cli.error("refusing to overwrite an untracked or modified package")
        pins[args.name] = {"source": args.source, "sha256": digest(data)}
        write(path, data)
        write(lock, (json.dumps(pins, sort_keys=True, indent=2) + "\n").encode())
        print(f'(import "packages/{args.name}.larp")')
        return
    if not lock.is_file():
        cli.error("no larp.lock in this project")
    for name, pin in pins.items():
        path = package(root, name)
        expected = pin["sha256"]
        if not re.fullmatch("[a-f0-9]{64}", expected):
            cli.error(f"invalid digest for {name}")
        if args.cmd == "sync" and not path.exists():
            write(path, read(root, pin["source"], expected))
        if not path.is_file() or digest(path.read_bytes()) != expected:
            cli.error(f"{name} missing or modified")
        print("ok", name)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit(str(error))
