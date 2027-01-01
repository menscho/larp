"""Exercise real, hidden native controls by PID, with no keyboard/mouse injection."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import hashlib
import json
from pathlib import Path
import struct
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
from compare import get_cycles, peak_memory


def win(name, result, *args):
    f = getattr(c.WinDLL("user32", use_last_error=True), name)
    f.argtypes = args
    f.restype = result
    return f


callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
enum = win("EnumWindows", w.BOOL, callback, w.LPARAM)
owner = win("GetWindowThreadProcessId", w.DWORD, w.HWND, c.POINTER(w.DWORD))
item = win("GetDlgItem", w.HWND, w.HWND, c.c_int)
send = win("SendMessageTimeoutW", w.LPARAM, w.HWND, w.UINT, w.WPARAM,
           w.LPARAM, w.UINT, w.UINT, c.POINTER(c.c_size_t))
post = win("PostMessageW", w.BOOL, w.HWND, w.UINT, w.WPARAM, w.LPARAM)


def find_window(pid):
    result = []

    @callback
    def visit(h, param):
        other = w.DWORD()
        owner(h, c.byref(other))
        if other.value == pid and item(h, 100):
            result.append(h)
            return False
        return True
    enum(visit, 0)
    return result[0] if result else None


def message(handle, msg, n, buf):
    result = c.c_size_t()
    if not send(handle, msg, n, c.addressof(buf), 2, 2000, c.byref(result)):
        raise c.WinError(c.get_last_error())
    return result.value


def idle(process):
    def cycles():
        value = c.c_uint64()
        if not get_cycles(int(process._handle), c.byref(value)):
            raise c.WinError(c.get_last_error())
        return value.value

    time.sleep(0.15)
    start = cycles()
    time.sleep(0.5)
    delta = cycles() - start
    return {"idle_cycles_500ms": delta, **peak_memory(int(process._handle))}


def exercise(path, name):
    pe = path.read_bytes()
    offset, = struct.unpack_from("<I", pe, 60)
    assert struct.unpack_from("<H", pe, offset + 24 + 68) == (2,)  # GUI subsystem
    assert b"USER32.DLL" in pe.upper()
    if path.stem.endswith("-fast"):
        assert (ROOT / "assets/ui.manifest").read_bytes() in pe
    assert (b"BCRYPT.DLL" in pe.upper()) == (name == "fingerprint")
    startup = sp.STARTUPINFO()
    startup.dwFlags |= sp.STARTF_USESHOWWINDOW
    startup.wShowWindow = sp.SW_HIDE
    p = sp.Popen([path], startupinfo=startup, stdout=sp.PIPE, stderr=sp.PIPE)

    def wait(fn):
        for _ in range(250):
            assert p.poll() is None, (p.returncode, p.communicate())
            if value := fn():
                return value
            time.sleep(.02)
        raise TimeoutError(f"{name} did not respond")

    try:
        h = wait(lambda: find_window(p.pid))
        def get(idx):
            buf = c.create_unicode_buffer(2048)
            message(item(h, idx), 13, len(buf), buf)  # WM_GETTEXT
            return buf.value
        def click(idx):
            assert post(item(h, idx), 0x00F5, 0, 0)  # BM_CLICK
        if name == "counter":
            assert get(101) == "0"
            for i in range(1, 6):
                click(102)
                wait(lambda: get(101) == str(i))
            click(103)
            wait(lambda: get(101) == "0")
        else:
            for data in ["abc", "", "Larp \u03bb \U0001f34a", "\u4e00"*1024]:
                assert message(item(h, 101), 12, 0, c.create_unicode_buffer(data))  # WM_SETTEXT
                click(102)
                target = hashlib.sha256(data.encode("utf-8")).hexdigest()
                wait(lambda: get(105) == target)
                assert get(104) == "SHA-256 of UTF-8 text"
            click(103)
            wait(lambda: get(105) != target)
            assert get(104) == "32 random bytes"
            assert len(bytes.fromhex(get(105))) == 32
        result = {"exe_bytes": len(pe), **idle(p)}
        assert post(h, 16, 0, 0)  # WM_CLOSE
        out, err = p.communicate(timeout=5)
        assert not out and not err and p.returncode == 0, (out, err, p.returncode)
        return result
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
        p.stdout.close()
        p.stderr.close()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--compiler", type=Path, default=ROOT / "larp.exe")
    cli.add_argument("--output", type=Path)
    cli.add_argument("--fast", action="store_true")
    opt = cli.parse_args()
    results = {}
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as work:
        for name in ("counter", "fingerprint"):
            for mode in (["fast"] if opt.fast else ["speed", "size"]):
                path = Path(work) / f"{name}-{mode}.exe"
                sp.check_output([opt.compiler.resolve(), "build", ROOT / "examples" / f"{name}.larp",
                                 "--backend" if opt.fast else "--opt", mode, "--fresh", "-o", path])
                result = exercise(path, name)
                results[path.stem] = result
                print(path.stem, result)
    if opt.output:
        opt.output.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
