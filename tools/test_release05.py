"""Windows integration checks. All data files are temporary. Key-store test is opt-in."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from collections import Counter
import argparse
import ctypes as ct
import http.server
import json
import secrets
import subprocess as sp
import tempfile
import threading
import time
from test_ui import w, item, post, find_window, message, idle, enum, owner, callback, send

ROOT=Path(__file__).resolve().parents[1]
def test(compiler, tmp, vault):
    def build(src, flags=(), name="check.exe"):
        dest=tmp/name
        p=sp.run([compiler,"build","-","--json","--fresh","-o",dest,*flags],
                 input=src.encode(),cwd=tmp,capture_output=True,timeout=60)
        assert not p.returncode,(p.stdout,p.stderr)
        assert json.loads(p.stdout)["ok"]
        return dest
    def output(src,flags=(),data=b""):
        return sp.check_output([build(src,flags)],cwd=tmp,input=data,timeout=12)

    for flags in ([],["--native"]):
        src=r'''
        (buf b u8 256)(buf c u8 512)
        (let name "records/\u03bb.txt")
        (assert (file_write name "ok\u0000"))
        (let n (file_read name b))(write b n)
        (assert (== (file_read name (slice b 0 2)) 18446744073709551615))
        (write b (dir_list "records" b))
        (let created (sql_i64 "local.db" "create table if not exists t(x integer)"))
        (assert (== (sql_i64 "local.db" "insert into t values (?)" 42) 1))
        (print (sql_i64 "local.db" "select max(x) from t"))
        (map x b 77)
        (let z (compress b c))
        (wipe b)
        (assert (== (decompress (slice c 0 z) b) 256))
        (print (sum b))
        '''
        if not (tmp/"records").exists():src='(assert(dir_create "records"))'+src
        assert output(src,flags)==b"ok\0\xce\xbb.txt\n42\n19712\n"
    print("Unicode paths, overflow, directory, SQLite binding and compression passed")
    if vault:
        label="integration-"+secrets.token_hex(16)
        # Unique synthetic target, removed by the program or its cleanup path.
        cleanup=build(f'(print (key_remove "{label}"))',name="cleanup.exe")
        try:
            assert output(f'''(buf a u8 32)(buf b u8 32)
                (assert(not(key_load "{label}" b)))
                (random_bytes a)(assert(key_save "{label}" a))
                (assert(key_load "{label}" b))(assert(text_eq a b))
                (assert(key_remove "{label}"))(assert(not(key_load "{label}" b)))
                (print(sum b))(wipe a)''')==b"0\n"
        finally:
            sp.check_output([cleanup],cwd=tmp,timeout=5)
        print("Temporary credential round-trip, deletion and failed-read clearing passed")

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200 if self.path=="/value?a=3" else 404)
            self.send_header("Content-Length","5")
            self.end_headers()
            self.wfile.write(b"hello")
        def log_message(self,*args):pass
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),Handler) as server:
        t=threading.Thread(target=server.serve_forever,daemon=True)
        t.start()
        try:
            url=f"http://127.0.0.1:{server.server_port}"
            assert output(f'''(buf b u8 5)
                (write b (http_get "{url}/value?a=3" b))
                (print (http_get "{url}/missing" b))
                (print (http_get "{url}/value?a=3" (slice b 0 3)))''')==b"hello"+b"18446744073709551615\n"*2
        finally:
            server.shutdown()
            t.join()
    print("Loopback HTTP GET, non-2xx and capacity errors passed")

    buf=build('(for i 0 3(print i))(buf b u8 2)(let n(read b))(write b n)(flush)')
    with sp.Popen([buf],stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.PIPE) as p:
        timer=threading.Timer(8,p.kill);timer.start()
        try:
            assert p.stdout.read(6)==b'0\n1\n2\n'
            out,err=p.communicate(b'ok',timeout=5)
            assert out==b'ok' and not err
        finally:
            timer.cancel()
    print("Flushed stdout before blocking stdin")
    for stem in ("dashboard","studio"):
        app=build((ROOT/f"examples/{stem}.larp").read_text())
        print(stem,exercise(app,stem))
    multi=build('''(windows
        (app "First" (tabs choice "One" "Two")(on start (close)))
        (app "Second" (label msg "Ok")(every 100 (close))))''')
    hide=sp.STARTUPINFO()
    hide.dwFlags|=sp.STARTF_USESHOWWINDOW
    hide.wShowWindow=sp.SW_HIDE
    p=sp.run([multi],startupinfo=hide,capture_output=True,timeout=8)
    assert not p.returncode and not p.stderr
    # Closing the last window must join any outstanding background job.
    closing=build("""(fn work ((n u64)) u64 (!) (sum i 0 n (* i i)))
        (app "Worker" (output status "Ready")
          (on start (assert (start_job work 10000000)) (close))
          (on_result value (show status value)))
        (print 42)""")
    p=sp.run([closing],startupinfo=hide,capture_output=True,timeout=8)
    assert not p.returncode and not p.stderr and p.stdout==b"42\n", (p.returncode,p.stdout,p.stderr)
    # Exercise the picker cancellation path and use a local 1x1 BMP fixture.
    import struct
    (tmp/"local.bmp").write_bytes(struct.pack("<2sIHHIIiiHHIIiiII",b"BM",58,0,0,54,40,1,1,1,24,0,4,0,0,0,0)+bytes((128,64,32,0)))
    path=build('''(app "Files"(tray "Larp")(label info "Open or drop a file")
        (image art "local.bmp")(button load "Load")(button save "Save")
        (on load(buf path u8 4096)(show info(open_file path)))
        (on save(buf path u8 4096)(show info(save_file path)))
        (on_drop name(show info(len name))))''')
    p=sp.Popen([path],cwd=tmp,startupinfo=hide,stdout=sp.PIPE,stderr=sp.PIPE)
    def wait(fn):
        for i in range(250):
            assert p.poll() is None,(p.returncode,p.communicate())
            if value:=fn():return value
            time.sleep(.02)
        raise TimeoutError("picker")
    try:
        h=wait(lambda:find_window(p.pid))
        image=ct.c_size_t()
        assert send(item(h,101),0x0173,0,0,2,2000,ct.byref(image)) and image.value
        assert ct.windll.user32.GetWindowLongW(w.HWND(h),-20)&16 # WS_EX_ACCEPTFILES
        def dialog():
            result=[]
            @callback
            def find(child,param):
                pid=w.DWORD()
                owner(child,ct.byref(pid))
                if pid.value==p.pid and child!=h:
                    label=ct.create_unicode_buffer(128)
                    ct.windll.user32.GetClassNameW(w.HWND(child),label,128)
                    if label.value=="#32770":
                        result.append(child)
                        return False
                return True
            enum(find,0)
            return result[0] if result else None
        for button in (102,103):
            assert post(item(h,button),245,0,0)
            picker=wait(dialog)
            assert post(picker,16,0,0)
            wait(lambda:not dialog())
        assert post(h,16,0,0)
        assert p.communicate(timeout=5)==(b"",b"") and p.returncode==0
    finally:
        if p.poll() is None:p.kill();p.wait()
        p.stdout.close();p.stderr.close()
    print("Two windows, bitmap handle, drop registration and both picker cancellations passed.")

def exercise(path,name):
    startup=sp.STARTUPINFO()
    startup.dwFlags|=sp.STARTF_USESHOWWINDOW
    startup.wShowWindow=sp.SW_HIDE
    p=sp.Popen([path],startupinfo=startup,stdout=sp.PIPE,stderr=sp.PIPE)
    def alive():
        if p.poll() is not None:
            raise ChildProcessError(f"{name} exited before WM_CLOSE: {p.returncode}, {p.communicate()!r}")
    def wait(fn):
        for i in range(250):
            alive()
            if value:=fn():return value
            time.sleep(.02)
        raise TimeoutError(name)
    try:
        h=wait(lambda:find_window(p.pid))
        def get(idx):
            buf=ct.create_unicode_buffer(256)
            message(item(h,idx),13,len(buf),buf)
            return buf.value
        def size():
            r=w.RECT()
            assert ct.windll.user32.GetWindowRect(w.HWND(item(h,100)),ct.byref(r))
            return r.right-r.left
        old=size()
        assert ct.windll.user32.SetWindowPos(w.HWND(h),None,0,0,850,680,0x16)
        wait(lambda:size()>old)
        if name=="studio":
            # An accelerator is not a list selection with control ID zero.
            assert post(h,0x111,1<<16,0)
            assert post(item(h,104),245,0,0)
            wait(lambda:get(106)=="20736")
        else:
            # Other users of WM_APP+1 must not synthesize a close action.
            assert post(h,0x8001,0,0)
            wait(lambda:get(102).isdigit() and get(105).isdigit())
            assert 0<=int(get(102))<=100 and 0<=int(get(105))<=100
        result={"exe_bytes":path.stat().st_size,**idle(p)}
        alive()
        assert post(h,16,0,0)
        out,err=p.communicate(timeout=5)
        assert not p.returncode and not out and not err
        return result
    finally:
        if p.poll() is None:p.kill();p.wait()
        p.stdout.close();p.stderr.close()

def stress(compiler,tmp,runs):
    expected={"parallel":b"338350\n","json":"Hello, \u03bb".encode(),"sealed":b"abc"}
    failures={}
    for name in ("dashboard",*expected,"studio"):
        exe=tmp/f"{name}.exe"
        sp.check_output([compiler,"build",ROOT/f"examples/{name}.larp","--fresh","-o",exe])
        def once(i):
            try:
                if name in expected:
                    p=sp.run([exe],input=b"",capture_output=True,timeout=10)
                    result=p.returncode,p.stdout,p.stderr
                    assert result==(0,expected[name],b""),result
                else:
                    exercise(exe,name)
                return "ok"
            except Exception as e:
                print(name,i,repr(e),flush=True)
                return "invalid HWND" if getattr(e,"winerror",None)==1400 else type(e).__name__
        with ThreadPoolExecutor(4) as pool:
            counts=Counter(pool.map(once,range(1,runs+1)))
        print(name,dict(counts),flush=True)
        if counts["ok"]!=runs:
            failures[name]=counts
    assert not failures,failures

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--compiler",type=Path,default=ROOT/"larp.exe")
    cli.add_argument("--stress",type=int,metavar="N",help="build five examples once and exercise each N times")
    cli.add_argument("--vault",action="store_true",help="write and remove one random test credential")
    args=cli.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as work:
        if args.stress is None:
            test(args.compiler.resolve(),Path(work),args.vault)
        elif args.stress<1:
            cli.error("--stress needs a positive count")
        else:
            stress(args.compiler.resolve(),Path(work),args.stress)
