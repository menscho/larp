"""Run cross builds from Windows, even when WSL cannot mount the checkout."""
import subprocess as sp

LINUX = """
import os, subprocess, sys
f = sys.stdin.buffer
fd = os.memfd_create('larp')
with os.fdopen(os.dup(fd), 'wb') as out:
    out.write(f.read(int(f.readline())))
p = subprocess.run(['/proc/self/fd/%d' % fd, *sys.argv[1:]], pass_fds=(fd,),
                   input=f.read(), capture_output=True, timeout=20)
sys.stdout.buffer.write(('%d %d\\n' % (p.returncode, len(p.stdout))).encode() + p.stdout + p.stderr)
"""


def linux(exe, stdin, args):
    data = exe.read_bytes()
    result = sp.run(["wsl.exe", "--cd", "/tmp", "-e", "python3", "-c", LINUX, *args],
                    input=f"{len(data)}\n".encode() + data + stdin, capture_output=True, timeout=35)
    result.check_returncode()
    header, data = result.stdout.split(b"\n", 1)
    status, n = map(int, header.split())
    return status, data[:n], data[n:]

WASI = """
const {WASI} = require("node:wasi");
const w = new WASI({version:"preview1", args:process.argv.slice(1)});
const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1]));
process.exitCode = w.start(new WebAssembly.Instance(m, w.getImportObject()));
"""


def wasm(exe, stdin, args):
    p = sp.run(["node", "--no-warnings", "-e", WASI, exe, *args],
               input=stdin, capture_output=True, timeout=20)
    return p.returncode, p.stdout, p.stderr
