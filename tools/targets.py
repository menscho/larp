"""Run cross builds from Windows, even when WSL cannot mount the checkout."""
import os
import subprocess as sp

LINUX = """
import os, subprocess, sys
f = sys.stdin.buffer
fd = os.memfd_create('larp')
with os.fdopen(os.dup(fd), 'wb') as out:
    out.write(f.read(int(f.readline())))
mode = sys.argv[1]
out = subprocess.PIPE
if mode == "closed":
    reader, out = os.pipe()
    os.close(reader)
cmd = ['/proc/self/fd/%d' % fd, *sys.argv[3:]]
if sys.argv[2]:
    cmd.insert(0, os.path.expanduser(sys.argv[2]))
p = subprocess.Popen(cmd, pass_fds=(fd,), stdin=subprocess.PIPE, stdout=out, stderr=subprocess.PIPE)
data = f.read()
if mode == "short":
    # Wait for the first echo before sending the rest.
    p.stdin.write(data[:3])
    p.stdin.flush()
    import select
    assert select.select([p.stdout], [], [], 5)[0]
    data = data[3:]
stdout, stderr = p.communicate(data, timeout=20)
stdout = stdout or b""
sys.stdout.buffer.write(('%d %d\\n' % (p.returncode, len(stdout))).encode() + stdout + stderr)
"""


def arm(exe, stdin, args, mode="normal"):
    return linux(exe, stdin, args, mode, os.environ["LARP_QEMU"])


def linux(exe, stdin, args, mode="normal", qemu=""):
    data = exe.read_bytes()
    distro = ["-d", os.environ["LARP_WSL"]] if "LARP_WSL" in os.environ else []
    result = sp.run(["wsl.exe", *distro, "--cd", "/tmp", "-e", "python3", "-c", LINUX, mode, qemu, *args],
                    input=f"{len(data)}\n".encode() + data + stdin, capture_output=True, timeout=35)
    result.check_returncode()
    header, data = result.stdout.split(b"\n", 1)
    status, n = map(int, header.split())
    return status, data[:n], data[n:]


WASI = """
const {WASI} = require("node:wasi");
const w = new WASI({version:"preview1", args:process.argv.slice(2)});
const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[2]));
const imports = w.getImportObject(), api = imports.wasi_snapshot_preview1;
if (process.argv[1] === "closed") api.fd_write = () => 64; // PIPE
if (process.argv[1] === "short") {
  for (const name of ["fd_read", "fd_write"]) {
    const io = api[name];
    let interrupt = true;
    api[name] = (fd, vec, count, n) => {
      if (interrupt) { interrupt = false; return 27; }
      const mem = new DataView(instance.exports.memory.buffer);
      const len = mem.getUint32(vec+4, true);
      mem.setUint32(vec+4, Math.min(len, name === "fd_read" ? 11 : 3), true);
      const e = io(fd, vec, count, n);
      mem.setUint32(vec+4, len, true);
      return e;
    };
  }
}
const instance = new WebAssembly.Instance(m, imports);
process.exitCode = w.start(instance);
"""


def wasm(exe, stdin, args, mode="normal"):
    p = sp.run(["node", "--no-warnings", "-e", WASI, mode, exe, *args],
               input=stdin, capture_output=True, timeout=20)
    return p.returncode, p.stdout, p.stderr
