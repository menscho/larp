"""Matched single-process comparison of native Rust, Zig, Blood and Larp on
Windows. Every peer compiler is pinned. A missing or different one stops the
run instead of falling back to whatever PATH offers."""
import argparse
import collections
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import shutil
import statistics
import subprocess as sp
import tempfile
import winreg
from compare import ROOT, LARP, sample

OUT = ROOT / "out" / "compare"
WORK = ROOT / "target" / "compare"
PEERS = ROOT / "bench" / "peers"


def toolchains():
    """The pinned compilers. Extra checkouts use those of the first one."""
    if path := os.environ.get("LARP_TOOLCHAINS"):
        return Path(path)
    here = ROOT / "target/toolchains"
    if not here.exists() and (ROOT / ".git").is_file():
        common = (ROOT / ".git").read_text().partition("gitdir:")[2].strip()
        return Path(common).parents[2] / "target/toolchains"
    return here


TOOLS = toolchains()
BLOOD = Path(os.environ.get("BLOOD_EXE", TOOLS / "blood028/bin/blood.exe")).resolve()
ZIG_PEER = Path(os.environ.get("ZIG_EXE", TOOLS / "zig0171/zig-x86_64-windows-0.17.1/zig.exe")).resolve()
RUST_HOME = Path(os.environ.get("RUST_PEER_HOME", TOOLS / "rustup")).resolve()
PINNED = {"blood": "0.0.28", "zig": "0.17.1", "rust": "1.101.0"}
BASE = Path(os.environ.get("LARP_BASE", ROOT / "target/baseline/larp-0.1.0.exe"))
SOURCES = {"steps": "bench/steps.larp", "lines": "examples/lines.larp",
           "sieve": "bench/sieve.larp", "sum": "examples/sum.larp",
           "steps_fast": "bench/steps_fast.larp", "sieve_fast": "bench/sieve_fast.larp",
           "sum_fast": "examples/add.larp", "lines_fast": "bench/lines_fast.larp",
           "steps_batch": "bench/steps_fast.larp", "sieve_words": "bench/sieve_fast.larp",
           "sum_simd": "examples/add.larp", "sort": "bench/sort.larp",
           "words": "bench/words.larp", "words_fast": "bench/words.larp",
           "ledger": "bench/held/ledger.larp"}


def blood_env():
    env = dict(os.environ, BLOOD_CPU="native")
    clang = Path(os.environ.get("LOCALAPPDATA", "")) / "Programs/llvm-23/bin/clang.exe"
    if clang.exists():
        env.setdefault("BLOOD_CC", str(clang))
    if "BLOOD_CC" in env:
        env["PATH"] = str(Path(env["BLOOD_CC"]).parent) + os.pathsep + env["PATH"]
    return env


def rust_env():
    return dict(os.environ, RUSTUP_HOME=str(RUST_HOME), RUSTFLAGS="-C target-cpu=native")


def version(lang):
    if lang == "rust":
        return command(["rustc", "--version"], env=rust_env(), cwd=PEERS)
    return command([BLOOD, "--version"] if lang == "blood" else [ZIG_PEER, "version"])


def require(langs):
    """Stop unless every peer compiler is the pinned release."""
    for lang in PINNED.keys() & set(langs):
        found = version(lang)
        if PINNED[lang] not in found:
            raise SystemExit(f"{lang} {PINNED[lang]} is required, found {found}")


def available(lang, name):
    folder = {"rust": "rs", "blood": "blood", "zig": "zig"}
    return lang not in folder or (PEERS / f"{name}.{folder[lang]}").is_file()


def exe(name, lang):
    return OUT / f"{name}-{lang}.exe"


def pin(cpu):
    """Pin this worker after compilation. Windows children inherit the mask."""
    if cpu is None:
        return
    if not 0 <= cpu < 8 * ct.sizeof(ct.c_size_t):
        raise ValueError("logical processor is outside this processor group")
    set_mask = ct.WinDLL("kernel32", use_last_error=True).SetProcessAffinityMask
    set_mask.argtypes = [ct.c_void_p, ct.c_size_t]
    set_mask.restype = ct.c_int
    if not set_mask(-1, 1 << cpu):
        raise ct.WinError(ct.get_last_error())


def schedule(cli):
    group = cli.add_mutually_exclusive_group()
    group.add_argument("--cpu", type=int, help="pin all programs to one logical processor")
    group.add_argument("--cpus", nargs="+", type=int, help="rotate processors between matched rounds")


def round_order(i, cpus, languages):
    # All languages in a round share one processor. Change the starting
    # language on each visit so order is balanced on each processor.
    pin(cpus[i % len(cpus)])
    offset = (i % len(cpus) + i // len(cpus)) % len(languages)
    return languages[offset:] + languages[:offset]


def command(args, **kw):
    return sp.check_output(args, text=True, **kw).strip()


def build(langs, names):
    if "blood" in langs:
        dst = WORK / "blood"
        dst.mkdir(parents=True, exist_ok=True)
        for file in PEERS.glob("*.blood"):
            shutil.copyfile(file, dst / file.name)
        for name in filter(lambda n: available("blood", n), names):
            sp.run([BLOOD, "build", f"peers.{name}.main", "--release", "--opt", "3",
                    "--lto", "full", "-o", exe(name, "blood")],
                   check=True, cwd=dst, env=blood_env())
    if "rust" in langs:
        dst = WORK / "rust"
        sp.run(["cargo", "build", "--release", "--locked", "--target-dir", dst],
               cwd=PEERS, env=rust_env(), check=True)
        for name in filter(lambda n: available("rust", n), names):
            shutil.copyfile(dst / "release" / f"{name}.exe", exe(name, "rust"))
    if "zig" in langs:
        for name in filter(lambda n: available("zig", n), names):
            sp.run([ZIG_PEER, "build-exe", PEERS / f"{name}.zig", "-O", "ReleaseFast", "-mcpu", "native",
                    "-fstrip", f"-femit-bin={exe(name, 'zig')}", "--cache-dir", WORK / "zig"], check=True)
    for lang, compiler in (("base", BASE), ("larp", LARP)):
        if lang not in langs:
            continue
        for name in names:
            source = ROOT / SOURCES[name]
            sp.run([compiler, "build", source, "--native", "-o", exe(name, lang)], check=True)


def inputs(name, f):
    name = name.partition("_")[0]
    if name == "steps":
        return 131434424
    if name == "sieve":
        return 1077871
    if name == "lines":
        block = bytes(range(256)) * 4096
        for _ in range(256):
            f.write(block)
        return block.count(b"\n") * 256
    if name == "sum":
        rng = random.Random(360)
        vals = [rng.randrange(10 ** rng.randint(1, 10)) for _ in range(65536)]
        block = b"".join(str(v).encode() + b" \t\r\n"[i % 4:i % 4 + 1] for i, v in enumerate(vals))
        for _ in range(128):
            f.write(block)
        f.write(b"19")
        return (sum(vals) * 128 + 19) % 2**64
    if name == "sort":
        return 414145520239819391
    if name == "ledger":
        rng = random.Random(6811)
        balances = collections.Counter()
        for _ in range(1000000):
            key = f"merchant{rng.randrange(8192):04}"
            cents = rng.randint(-50000, 100000)
            f.write(f"{key} {cents}\n".encode())
            balances[key] += cents
        # Counter retains the first merchant seen in a tie.
        winner, amount = balances.most_common(1)[0]
        return f"{winner} {amount}"
    if name == "words":
        rng = random.Random(7)
        vocabulary = set()
        while len(vocabulary) < 50000:
            vocabulary.add("".join(rng.choices("etaoinshrdlucmfwypvbgkjqxz", k=rng.randint(2, 12))))
        vocabulary = sorted(vocabulary)
        weights = [1 / (i + 10) for i in range(len(vocabulary))]
        rng.shuffle(vocabulary)
        text = rng.choices(vocabulary, weights, k=500000)
        block = " ".join(text).encode() + b"\n"
        for _ in range(8):
            f.write(block)
        counts = collections.Counter(text)
        return f"{len(counts)} {8 * max(counts.values())}"
    raise ValueError(name)


def check_streams(langs, names):
    rng = random.Random(80)
    if "ledger" in names:
        for data, want in [(b"b 25\na 12\nb -13\n", b"b 12\n"),
                           (b"x -9\ny -8", b"y -8\n"), (b"a 1\na 9\nb 7\n", b"a 10\n")]:
            for lang in filter(lambda lang: available(lang, "ledger"), langs):
                out = sp.check_output([exe("ledger", lang)], input=data, timeout=10)
                if out != want:
                    raise RuntimeError(f"mismatch for ledger {lang}, expected {want!r}, got {out!r}")
    for name in sorted(set(names).intersection({"sum", "lines", "lines_fast", "sum_fast", "sum_simd"})):
        sizes = (0, 1, 31, 32, 63, 64, 65, 8191, 8192, 8193, 65535, 65536, 65537, 196789)
        if name == "lines_fast":
            sizes += (524287, 524288, 524289, 1100000)
        for size in sizes:
            if name.startswith("lines"):
                data = rng.randbytes(size)
                expected = data.count(b"\n")
            else:
                data = bytes(rng.choice(b"0123456789 \r\n\t") for _ in range(size))
                expected = sum(map(int, data.split())) % 2**64
            for lang in filter(lambda lang: available(lang, name), langs):
                out = sp.check_output([exe(name, lang)], input=data, timeout=10)
                if out != f"{expected}\n".encode():
                    raise RuntimeError(f"mismatch for {name} {lang} {size} bytes, got {out!r}")


def run(opt):
    OUT.mkdir(exist_ok=True, parents=True)
    names = opt.cases
    langs = opt.langs
    require(langs)
    if not opt.reuse:
        build(langs, names)
    cpus = opt.cpus or [opt.cpu]
    pin(cpus[0])
    check_streams(langs, names)
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
        cpu = winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
    doc = {"cpu": cpu, "os": platform.platform(), "rounds": opt.rounds, "warmups": 1,
           "order": "rotate processor per round, rotate starting language on each visit",
           "logical_processors": cpus,
           "versions": {}, "cases": {}}
    for lang, tool in (("larp", LARP), ("base", BASE)):
        if lang in langs:
            doc["versions"][lang] = command([tool, "--version"])
    for lang in PINNED.keys() & set(langs):
        doc["versions"][lang] = version(lang)
    if "blood" in langs:
        doc["versions"]["blood_sha256"] = hashlib.sha256(BLOOD.read_bytes()).hexdigest()
    if "blood" in langs:
        env = blood_env()
        doc["versions"]["clang"] = command([env.get("BLOOD_CC","clang"), "--version"]).splitlines()[0]
    everyone = langs
    for name in names:
        langs = [lang for lang in everyone if available(lang, name)]
        with tempfile.TemporaryFile(dir=OUT) as src:
            expected = inputs(name, src)
            src.flush()
            answer = f"{expected}\n".encode()
            results = {"expected": expected, "input_bytes": src.tell(), "builds": {}}
            samples = {lang: [] for lang in langs}
            pin(cpus[0])
            for lang in langs:
                sample(exe(name, lang), src, answer)
            for i in range(opt.rounds):
                for lang in round_order(i, cpus, langs):
                    samples[lang].append(sample(exe(name, lang), src, answer))
            for lang, rows in samples.items():
                binary = exe(name, lang).read_bytes()
                med = {key: statistics.median(r[key] for r in rows) for key in rows[0]}
                stats = {"median": med, "samples": rows, "binary_bytes": len(binary),
                         "sha256": hashlib.sha256(binary).hexdigest()}
                results["builds"][lang] = stats
                print(f"{name:11s} {lang:6s} {med['cycles']/1e6:7.1f} Mcycles  {med['cpu_ms']:8.3f} CPU ms  "
                      f"{med['wall_ms']:7.2f} wall ms  {med['peak_working_set_bytes']/1024:8.1f} KiB  {len(binary):6} B",
                      flush=True)
            doc["cases"][name] = results
    opt.output.parent.mkdir(exist_ok=True, parents=True)
    opt.output.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--rounds", default=12, type=int)
    schedule(cli)
    cli.add_argument("--langs", nargs="+", choices=("larp", "base", "blood", "rust", "zig"),
                     default=["larp", "rust", "zig", "blood"])
    cli.add_argument("--cases", nargs="+", choices=tuple(SOURCES), default=list(SOURCES))
    cli.add_argument("--reuse", action="store_true", help="use existing binaries for local iteration only")
    cli.add_argument("--output", type=Path, default=OUT / "results.json")
    opts = cli.parse_args()
    if opts.rounds < 1:
        cli.error("--rounds must be positive")
    if "base" in opts.langs and any("_" in s for s in opts.cases):
        cli.error("0.1 comparisons require --cases steps lines sieve sum")
    run(opts)
