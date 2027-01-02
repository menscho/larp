"""Runs with different workloads must never pair samples across files."""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile

import peers


def build(cycles):
    return {"samples": [{"cycles": cycles}]}


with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parents[1] / "target") as tmp:
    files = []
    for name, builds in [("sum", {"larp": build(100), "rust": build(80)}),
                         ("ledger", {"larp": build(10), "rust": build(12)}),
                         ("sum", {"rust": build(500)})]:
        path = Path(tmp) / f"{len(files)}.json"
        path.write_text(json.dumps({"cases": {name: {"builds": builds}}}))
        files.append(path)
    with redirect_stdout(StringIO()) as table:
        peers.main(files)
    rows = [line.split("|")[1:5] for line in table.getvalue().splitlines()[2:]]
    assert rows == [[" sum ", " 0.80 (0.80 to 0.80) ", "  ", "  "],
                    [" ledger ", "  ", " 1.20 (1.20 to 1.20) ", "  "]], rows
print("ok  paired cycles for different sets of workloads")
