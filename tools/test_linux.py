# Linux x64 library calls in an actual ELF, on Linux or through WSL.
import os
import subprocess as sp
import tempfile
import uuid
from pathlib import Path
import targets

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp")

FILES = r'''(import "std/file")(import "std/time")
(let begin (time_ns))(time_sleep 2)
(assert (> (time_ms) 0))(assert (> (time_ns) begin))
(let p (arg 0))(let q (arg 1))
(let h (file_open p "w"))(assert (!= h -1))
(assert (file_write_all h "hello"))(assert (== (file_size h) 5))
(assert (file_seek h 0))(assert (file_write_all h "H"))(assert (file_close h))
(assert (file_rename p q))
(list data u8)(assert (file_read_all q data))(print data)
(assert (file_remove q))
(assert (not (file_read_all q data)))(print data)
(list dirs u8)(assert (dir_read_all "." dirs))
(release data)(resize data 16387)(map x data 42)
(let old (slice data 0 16386))(release data)(print (sum old))
(dict counters i64)(insert counters "ok" -1)(print (+ (lookup counters "ok" -7) 1))'''

SOCKETS = r'''(import "std/http")
(buf none NetPoll 1)(assert (== (net_wait none 0) -1))
(assert (== (net_listen "wrong" 0) -1))
(assert (== (net_connect "127.0.0.999" 1 5) -1))
(buf web Http 4)
(buf data u8 8192)
(assert (http_listen web "127.0.0.1" 0))
(let c (net_connect "localhost" (u16 (http_port web)) 2000))
(assert (!= c -1))
(assert (net_write_all c "GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n" 2000))
(let request (http_next web data))
(print (word (slice data (field request start) (field request end)) 1))
(assert (http_reply web 200 "text/plain" "pong"))
(buf reply u8 512)
(var end 0)
(while (or (< end 12) (not (text_eq (slice reply (- end 4) end) "pong")))
  (let n (net_read c (slice reply end (len reply)) 2000))
  (assert (> n 0))
  (+= end (u64 n)))
(print (slice reply 0 12))
(assert (net_close c))
(assert (not (net_close c)))'''


def check(tmp, src, want):
    path = tmp / "linux"
    sp.run([LARP, "build", "-", "--target", "linux-x64", "--backend", "fast", "-o", path],
           input=src.encode(), check=True, timeout=60)
    name = "larp-test-" + uuid.uuid4().hex
    args = [name, name+"2"]
    if os.name == "nt":
        result = targets.linux(path, b"", args)
    else:
        p = sp.run([path, *args], cwd=tmp, input=b"", capture_output=True, timeout=20)
        result = p.returncode, p.stdout, p.stderr
    assert result == (0, want, b""), result


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as folder:
        check(Path(folder), FILES, b"Hello\nHello\n0\n0\n")
        check(Path(folder), SOCKETS, b"/ping\nHTTP/1.1 200\n")
    print("ok  Linux x64 services")
