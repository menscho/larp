"""Paired Windows x64 end-to-end trials with output and cache verification."""
import argparse
import ctypes as ct
import json
import os
from pathlib import Path
import platform
from statistics import median
import subprocess as sp
import tempfile
from time import perf_counter_ns
import zipfile
from agent_check import FILES, measure
from compare import ROOT, LARP, get_cycles, peak_memory
from race import round_order

PRINT = "(for i 0 50000 (print i))"
HOLES = """(buf a u8 4194304)(buf pin u8 16)(put pin 0 7)
(let n (read a))(print (sum (slice a 0 n)))
(buf b u8 4194304)(let m (read b))(print (sum (slice b 0 m)))(print (sum pin))"""
NARROW = "(buf a u64 1048576)(for i 0 (len a)(put a i 255))(print (sum a))"
COUNT = "(print(sum b(chunks)(count_eq b 10)))"

def summary(rows):
    return {"median":{k:median(r[k] for r in rows) for k in rows[0]},"samples":rows}

def process(exe, payload, answer):
    t=perf_counter_ns()
    payload.seek(0)
    with sp.Popen([exe],stdin=payload,stdout=sp.PIPE,stderr=sp.PIPE) as p:
        out,err=p.communicate(timeout=30)
        wall=(perf_counter_ns()-t)/1e6
        cycles=ct.c_uint64()
        handle=int(p._handle)
        assert get_cycles(handle,ct.byref(cycles))
        stats=peak_memory(handle)
    assert not p.returncode and not err and out==answer,(p.returncode,err,out[:200])
    return {"wall_ms":round(wall,4),"cycles":cycles.value,**stats}

def run(opt,folder):
    with zipfile.ZipFile(opt.original) as archive:
        old=Path(archive.extract("larp.exe",folder))
    compilers={"old":old,"new":opt.compiler.resolve()}
    env=dict(os.environ,LARP_CACHE_DIR=str(folder/"index"))
    env.pop("LARP_ZIG",None)
    result={"platform":platform.platform(),"rounds":opt.rounds,"cores":opt.cpus,"cases":{},
            "compiler_bytes":{k:v.stat().st_size for k,v in compilers.items()}}
    for k,path in compilers.items():
        assert sp.check_output([path,"--version"]).strip()=={"old":b"larp 0.4.0","new":b"larp 0.5.0"}[k]
    def build(key,s,dest,fresh=False):
        cmd=[compilers[key],"build","-","--json","-o",dest]+(["--fresh"] if fresh else [])
        start=perf_counter_ns()
        out=sp.check_output(cmd,input=s.encode(),cwd=folder,env=env,timeout=60)
        return (perf_counter_ns()-start)/1e6,json.loads(out)
    def paired(fn):
        rows={k:[] for k in compilers}
        for i in range(-1,opt.rounds):
            for key in round_order(i,opt.cpus,list(compilers)):
                r=fn(key,i)
                if i>=0:rows[key].append(r)
        return {k:summary(v) for k,v in rows.items()}
    for name,src,payload,answer in [
        ("printing",PRINT,b"",b"".join(f"{i}\n".encode() for i in range(50000))),
        ("interleaved",HOLES,b"\x01"*(8<<20),b"4194304\n4194304\n7\n"),
        ("narrow",NARROW,b"",b"267386880\n"),
        ("lf",COUNT,(b"1"*63+b"\n")*(1<<18),b"262144\n")]:
        exes={k:folder/f"{k}-{name}.exe" for k in compilers}
        res={}
        for k,exe in exes.items():
            _,r=build(k,src,exe,True)
            res[k]={x:r[x] for x in ["binary_bytes","buffer_bytes","storage_bytes"]}
            res[k]["output_buffer_bytes"]=r.get("output_buffer_bytes",0)
        with tempfile.TemporaryFile(dir=folder) as source:
            source.write(payload);source.flush()
            res["timing"]=paired(lambda key,i:process(exes[key],source,answer))
        result["cases"][name]=res
        print(name,{k:r["median"] for k,r in res["timing"].items()},flush=True)
    def edited(key,i):
        exe=folder/f"edit-{key}.exe"
        src=f"(fn sq ((x u64)) u64 (* x x))(print (sq {100+i}))"
        edit,first=build(key,src,exe)
        same,second=build(key,src,exe)
        assert not first["up_to_date"] and second["up_to_date"]
        assert sp.check_output([exe])==f"{(100+i)**2}\n".encode()
        return {"edit_ms":round(edit,4),"unchanged_ms":round(same,4)}
    result["build"]=paired(edited)
    def changed(key,i):
        exe=folder/f"stream-{key}.exe"
        src=f"(print(count x(ints)(>= x {100+i})))"
        edit,first=build(key,src,exe)
        assert not first["up_to_date"]
        # Values around the threshold make any stale executable fail.
        values=" ".join(str(100+i+d) for d in (-1,0,0,1)).encode()
        assert sp.check_output([exe],input=values)==b"3\n"
        return {"stream_edit_ms":round(edit,4)}
    result["stream_build"]=paired(changed)
    srcs=[(ROOT/f"examples/{stem}.larp").read_text(encoding="utf-8") for stem in FILES]
    payload=b"".join((json.dumps({"id":i,"op":"validate","source":srcs[i%len(srcs)]})+"\n").encode() for i in range(2046))
    result["validate"]=paired(lambda key,i:measure(compilers[key],payload,2046,minimal=True))
    for label in ["build","stream_build","validate"]:print(label,{k:r["median"] for k,r in result[label].items()})
    assert not list(folder.rglob("*.obj")) and not list(folder.rglob(".larp-*"))
    result["index_bytes"]=(folder/"index/build-v1.bin").stat().st_size
    return result

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--rounds",type=int,default=12)
    cli.add_argument("--cpus",nargs="+",type=int,default=[0,2,4,6,8,10])
    cli.add_argument("--compiler",type=Path,default=LARP)
    cli.add_argument("--original",type=Path,default=ROOT/"out/larp-0.4.0-cli-windows-x64.zip")
    cli.add_argument("--output",type=Path,default=ROOT/"bench/windows-release-0.5.json")
    args=cli.parse_args()
    with tempfile.TemporaryDirectory() as work:
        result=run(args,Path(work))
    args.output.write_text(json.dumps(result,indent=2)+"\n",encoding="utf-8")
