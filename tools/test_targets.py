"""Portable target smoke tests from Windows with Zig, Node WASI and WSL Ubuntu."""
from pathlib import Path
import json
import struct
import subprocess as sp
import tempfile
ROOT=Path(__file__).resolve().parents[1]
LARP=ROOT/"larp.exe"
WASI="""const {WASI}=require('node:wasi');
const w=new WASI({version:'preview1'});
WebAssembly.instantiate(require('fs').readFileSync(process.argv[1]),w.getImportObject())
  .then(m=>w.start(m.instance));"""
LINUX="""import sys,tempfile,os,subprocess
with tempfile.TemporaryDirectory() as d:
 p=d+'/app'
 with open(p,'wb') as f:f.write(sys.stdin.buffer.read())
 os.chmod(p,0o700)
 sys.stdout.buffer.write(subprocess.check_output([p],input=b'a\\nb\\n',timeout=6))"""
with tempfile.TemporaryDirectory() as folder:
    tmp=Path(folder)
    for target in ["linux-x64","wasm32-wasi","macos-x64","macos-arm64"]:
        for name,expected in [("lf",b"2\n"),("json","Hello, \u03bb".encode()),("ratio",b"42\n")]:
            dest=tmp/f"{target}-{name}"
            r=json.loads(sp.check_output([LARP,"build",ROOT/f"examples/{name}.larp","--target",target,
                    "-o",dest,"--json","--fresh"],timeout=120))
            assert r["target"]==target and r["output"]==str(dest)
            binary=dest.read_bytes()
            if target=="linux-x64":
                assert binary[:4]==b"\x7fELF"
                result=sp.check_output(["wsl.exe","-d","Ubuntu","--cd","/tmp","--exec","python3","-c",LINUX],
                      input=binary,timeout=35,stderr=sp.PIPE)
                assert result==expected,(result,expected)
            elif target=="wasm32-wasi":
                assert binary[:4]==b"\x00asm"
                result=sp.check_output(["node","--no-warnings","-e",WASI,dest],input=b"a\nb\n",timeout=10)
                assert result==expected,(result,expected)
            else:
                assert struct.unpack_from("<III",binary)[:2]==(0xfeedfacf,0x1000007 if target=="macos-x64" else 0x100000c)
            print(target,name,len(binary),"bytes","format only" if target.startswith("macos") else "output passed")
    out=sp.run([LARP,"build",ROOT/"examples/studio.larp","--target","wasm32-wasi","--json"],capture_output=True)
    assert out.returncode and json.loads(out.stdout)["diagnostics"][0]["code"]=="E_PLATFORM"
