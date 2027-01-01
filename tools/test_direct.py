"""Differential checks for closed expressions: evaluated, generated and through C."""
import json
import os
from pathlib import Path
import random
import subprocess as sp
import tempfile

ROOT=Path(__file__).resolve().parents[1]
LARP=ROOT/("larp.exe" if os.name=="nt" else "target/release/larp")
rng=random.Random(65220)
def integer(depth):
    if not depth:return str(rng.getrandbits(64))
    op=rng.choice(["+","-","*","/","%","min","max","^","&","|","<<",">>","if"])
    if op=="if":
        return f"(if (< {integer(depth-1)} {integer(depth-1)}) {integer(depth-1)} {integer(depth-1)})"
    y=str(rng.randrange(1,64)) if op in ("/","%","<<",">>") else integer(depth-1)
    return f"({op} {integer(depth-1)} {y})"
def compare(src,expected_backend):
    if os.name!="nt":
        expected_backend="fast"
    p=sp.run([LARP,"eval","-"],input=src.encode(),capture_output=True,timeout=10)
    results=[(p.returncode,p.stdout,p.stderr)]
    for mode in ("cc","auto","fast"):
        report=json.loads(sp.check_output([LARP,"build","-","-o",exe,"--fresh","--backend",mode,"--json"],
            input=src.encode(),timeout=60))
        assert report["backend"]==(expected_backend if mode=="auto" else mode)
        p=sp.run([exe],capture_output=True,timeout=10)
        results.append((p.returncode,p.stdout,p.stderr))
    assert results[0]==results[1]==results[2]==results[3],(src[:160],*(str(r)[:200] for r in results))
with tempfile.TemporaryDirectory() as work:
    exe=Path(work)/"number.exe"
    compare("".join(f"(print {integer(3)})" for _ in range(256)),"direct")
    compare('(print "'+'x'*65535+'")',"direct")
    compare("(print (sum i 0 300 (* i i))) (print (count x 0 900 (== (% x 3) 2)))","direct")
    compare("(print (- (if false -1 0) 1))","direct")
    for signed in (False,True):
        forms=[]
        for bits in (8,16,32,64):
            ty=("i" if signed else "u")+str(bits)
            upper=2**(bits-int(signed))-1
            for value in (0,1,upper-1,upper):
                for op in ("+","-","*","/","%"):
                    forms.append(f"(print ({op} (if false ({ty} 0) {value}) 2))")
        compare("".join(forms),"direct")
    for trap in ("(/ 1 0)","(<< 1 64)","(% 2 0)"):
        compare(f"(print 42)(print {trap})","cc")
print("Checked 256 random expressions, range reductions, 64 KiB output, 160 typed branches and trap locations")
