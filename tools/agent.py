"""An agent checking, repairing and compacting source with one Larp process."""
import json
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
compiler = root / ("larp.exe" if sys.platform == "win32" else "target/release/larp")
with subprocess.Popen([compiler, "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                      text=True, encoding="utf-8") as p:
    def request(seq, op, source):
        data = {"id": seq, "op": op, "source": source, "max_bytes": 64}
        p.stdin.write(json.dumps(data) + "\n")
        p.stdin.flush()
        result = json.loads(p.stdout.readline())
        assert result["id"] == seq
        return result

    src = '(fn main () i32 (! out) (print "λ") (print (+ 41 typo)) 0)'
    failed = request(1, "validate", src)
    error = failed["diagnostics"][0]
    assert error["code"] == "E_NAME"
    raw = src.encode("utf-8")
    fixed = (raw[:error["start"]] + b"1" + raw[error["end"]:]).decode("utf-8")
    assert request(2, "validate", fixed) == {"id": 2, "ok": True}
    response = request(3, "compact", fixed)
    assert response["ok"], response
    print(json.dumps(response["result"], ensure_ascii=True))
    p.stdin.close()
    assert p.wait(timeout=10) == 0
