"""Real Windows smoke tests for the standalone executable; no PowerShell."""
import argparse
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import tomllib
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid

kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
kernel.OpenProcess.restype = wintypes.HANDLE
kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
kernel.CloseHandle.argtypes = [wintypes.HANDLE]
kernel.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]

def check(condition, message):
    if not condition: raise AssertionError(message)


def terminal_data(response, marker, limit=65536):
    received=bytearray()
    expected=0
    session=None
    def exact(n):
        result=bytearray()
        while len(result)<n:
            chunk=response.read(n-len(result))
            check(bool(chunk),"stream ended before complete terminal frame")
            result.extend(chunk)
        return bytes(result)
    while marker not in received:
        header=exact(5)
        kind=header[0];size=int.from_bytes(header[1:],"big")
        check(size<=32768,"oversized terminal frame")
        data=exact(size)
        if kind==1:
            check(len(data)==64,"invalid terminal session ID")
            session=data;expected=0;received.clear()
        elif kind==2:
            check(session is not None and len(data)>=8,"data before session")
            check(int.from_bytes(data[:8],"big")==expected,"terminal offset discontinuity")
            received.extend(data[8:]);expected+=len(data)-8
        elif kind==3:
            raise AssertionError("unexpected terminal gap")
        elif kind==4:
            raise AssertionError("terminal ended before expected bytes")
        elif kind!=5:
            raise AssertionError("unknown terminal frame")
        check(len(received)<limit,"missing terminal marker")
    return bytes(received)

def latest_terminal_status(response, expected_id):
    def exact(n):
        result=bytearray()
        while len(result)<n:
            chunk=response.read(n-len(result))
            check(bool(chunk),"latest stream ended before status")
            result.extend(chunk)
        return bytes(result)
    header=exact(5)
    check(header[0]==1 and int.from_bytes(header[1:],"big")==64,"missing latest session identity")
    check(exact(64).decode()==expected_id,"latest session identity mismatch")
    header=exact(5)
    size=int.from_bytes(header[1:],"big")
    check(header[0]==5 and size<=32763,"missing latest session status")
    return exact(size).decode("utf-8")

def finite_terminal(response, session_id):
    raw=response.read(17*1024*1024)
    check(len(raw)<17*1024*1024,"finite terminal replay exceeds limit")
    offset=0;pos=0;out=bytearray();started=False;ended=False
    while pos<len(raw):
        check(len(raw)-pos>=5,"truncated frame header")
        kind=raw[pos];size=int.from_bytes(raw[pos+1:pos+5],"big");pos+=5
        check(size<=32763 and len(raw)-pos>=size,"invalid frame length")
        payload=raw[pos:pos+size];pos+=size
        check(not ended,"frame after terminal end")
        if kind==1:
            check(not started and payload.decode()==session_id,"historical session switched")
            started=True
        elif kind==2:
            check(started and len(payload)>=8 and int.from_bytes(payload[:8],"big")==offset,"invalid replay offset")
            out.extend(payload[8:]);offset+=len(payload)-8
        elif kind==4:
            check(size==0 and started,"invalid end");ended=True
        elif kind==5:pass
        else:raise AssertionError("unexpected historical gap or frame")
    check(started and ended,"historical replay did not finalize")
    return bytes(out)

def wait(fn, timeout=30):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            result = fn()
            if result: return result
        except (OSError, urllib.error.URLError, KeyError) as e:
            last = e
        time.sleep(.15)
    raise AssertionError(f"Timed out: {last}")

def alive(pid):
    h = kernel.OpenProcess(0x100000, False, pid)
    if not h:
        if ctypes.get_last_error() == 87: return False
        raise ctypes.WinError(ctypes.get_last_error())
    try: return kernel.WaitForSingleObject(h, 0) == 258
    finally: kernel.CloseHandle(h)

def kill(pid):
    h = kernel.OpenProcess(1, False, pid)
    if not h: raise ctypes.WinError(ctypes.get_last_error())
    try: check(kernel.TerminateProcess(h, 1), "terminate failed")
    finally: kernel.CloseHandle(h)

def fixture_supervisor(root):
    """Read the disposable fixture's published supervisor identity."""
    url, pid, created = (root / "monitor.lock").read_text(encoding="utf-8").splitlines()
    check(url.startswith("http://127.0.0.1:") and int(created)>0, "invalid fixture supervisor record")
    return int(pid), int(created)


def cleanup_desktop_supervisor(root):
    """Never terminate an unrelated PID; verify creation time on the same handle."""
    try:
        pid, created = fixture_supervisor(root)
    except (OSError, ValueError):
        return
    handle = kernel.OpenProcess(0x100000 | 0x1000 | 1, False, pid)
    if not handle:
        return
    try:
        times = kernel.GetProcessTimes
        times.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
        times.restype = wintypes.BOOL
        values = [wintypes.FILETIME() for _ in range(4)]
        check(times(handle, *(ctypes.byref(v) for v in values)), "query fixture supervisor identity")
        actual = (values[0].dwHighDateTime << 32) | values[0].dwLowDateTime
        if actual == created and kernel.WaitForSingleObject(handle, 0) == 258:
            check(kernel.TerminateProcess(handle, 1), "terminate failed fixture supervisor")
            check(kernel.WaitForSingleObject(handle, 10000) == 0, "fixture supervisor did not exit")
    finally:
        kernel.CloseHandle(handle)


def tray_attached(root, pid):
    try:
        return int((root / "tray.lock").read_text(encoding="utf-8").strip()) == pid
    except (OSError, ValueError):
        return False


def desktop_root():
    # Resolve the disposable runner account's actual Windows known folder.
    shell = ctypes.WinDLL("shell32")
    ole = ctypes.WinDLL("ole32")
    guid = (ctypes.c_ubyte * 16).from_buffer_copy(
        uuid.UUID("f1b32785-6fba-4fcf-9d55-7b8e7f157091").bytes_le)
    ptr = ctypes.c_void_p()
    shell.SHGetKnownFolderPath.argtypes = [ctypes.c_void_p, wintypes.DWORD, wintypes.HANDLE,
                                           ctypes.POINTER(ctypes.c_void_p)]
    shell.SHGetKnownFolderPath.restype = ctypes.c_long
    ole.CoTaskMemFree.argtypes = [ctypes.c_void_p]
    ole.CoTaskMemFree.restype = None
    hr = shell.SHGetKnownFolderPath(ctypes.byref(guid), 0, None, ctypes.byref(ptr))
    check(hr == 0 and ptr.value, "actual LocalAppData known folder unavailable")
    try:
        return Path(ctypes.wstring_at(ptr.value)) / "ProcessMonitor"
    finally:
        ole.CoTaskMemFree(ptr)

def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]

def command(*args):
    result=subprocess.run(args,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,encoding="utf-8",errors="replace",timeout=40)
    if result.returncode:
        diagnostic=re.sub(r"(?i)[0-9a-f]{64}","[redacted]",result.stdout)[-4000:]
        raise AssertionError(f"Native command failed ({result.returncode}): {diagnostic}")
    return result.stdout

def service_state():
    result = command("sc.exe", "query", "ProcessMonitor")
    match = re.search(r"STATE\s*:\s*(\d+)", result)
    return int(match.group(1)) if match else None

def ulr_runtime_feasibility(root, system, api, act, find, base):
    """Native direct-script contract through the shared resolver and job path."""
    ps_script=root/"ULR native probe.ps1"
    ps_script.write_text("""param([string]$Named,[switch]$Flag)
$ErrorActionPreference = 'Stop'
$data = [ordered]@{Version=$PSVersionTable.PSVersion.ToString(); Named=$Named; Flag=[bool]$Flag; Arguments=@($args)}
[System.IO.File]::WriteAllText($env:PM_ULR_RESULT, ($data | ConvertTo-Json -Compress -Depth 4), (New-Object System.Text.UTF8Encoding($false)))
exit 23
""",encoding="ascii")
    py_script=root/"ULR native probe.py"
    py_script.write_text("""import ctypes,json,os,sys,time
from ctypes import wintypes
from pathlib import Path
k=ctypes.WinDLL('kernel32',use_last_error=True)
k.GetCurrentProcess.restype=wintypes.HANDLE
k.QueryFullProcessImageNameW.argtypes=[wintypes.HANDLE,wintypes.DWORD,wintypes.LPWSTR,ctypes.POINTER(wintypes.DWORD)]
k.QueryFullProcessImageNameW.restype=wintypes.BOOL
buffer=ctypes.create_unicode_buffer(32768)
length=wintypes.DWORD(len(buffer))
if not k.QueryFullProcessImageNameW(k.GetCurrentProcess(),0,buffer,ctypes.byref(length)):
    raise ctypes.WinError(ctypes.get_last_error())
result=Path(os.environ['PM_ULR_RESULT'])
data=dict(argv=sys.argv[1:], executable=sys.executable, base_executable=sys._base_executable,
          prefix=sys.prefix, base_prefix=sys.base_prefix, image=buffer.value, pid=os.getpid(), ppid=os.getppid())
temp=result.with_suffix('.tmp')
temp.write_text(json.dumps(data),encoding='utf-8')
temp.replace(result)
deadline=time.monotonic()+45
while not result.with_suffix('.release').exists() and time.monotonic()<deadline:
    time.sleep(.05)
sys.exit(23)
""",encoding="ascii")
    venv=root/".venv"
    subprocess.run([sys.executable,"-m","venv","--without-pip",str(venv)],check=True,timeout=30)
    ps_candidates=[("ps51",system/"WindowsPowerShell"/"v1.0"/"powershell.exe"),
                   ("ps7",Path(os.environ["ProgramFiles"])/"PowerShell"/"7"/"pwsh.exe")]
    # The first Windows PowerShell start on a fresh runner pays one-time .NET
    # Framework and module-cache initialisation (measured 3-9 s, once >15 s);
    # later starts take under 1 s. That cost belongs to the runner image, not
    # to the resolver: pay it once here, untimed, so the 15 s probe bound stays
    # a hang detector for the monitored launch path.
    for label,program in ps_candidates:
        check(program.is_file(),f"ULR native probe interpreter unavailable: {program}")
        warm=root/("warm-"+label+".json")
        started=time.monotonic()
        try:
            primed=subprocess.run([str(program),"-NoProfile","-NonInteractive","-File",str(ps_script)],
                env={**os.environ,"PM_ULR_RESULT":str(warm)},capture_output=True,timeout=120)
        except subprocess.TimeoutExpired as hung:
            raise AssertionError(f"{label} warm-up hung: {hung.stdout!r} {hung.stderr!r}") from None
        print(f"ULR interpreter warm-up: {label} {time.monotonic()-started:.2f} s, exit {primed.returncode}",flush=True)
        check(primed.returncode==23 and warm.is_file(),
              f"{label} warm-up failed: {primed.stdout[-2000:]!r} {primed.stderr[-2000:]!r}")
    basic=["plain","two words","雪"]
    edge=["","a\"b","trailing\\","-Literal"]
    probes=[]
    def add(id,program,args,expected,kind):
        result=root/(id+".json")
        check(program.is_file(),f"ULR native probe interpreter unavailable: {program}")
        target=ps_script if kind.startswith("ps-") else py_script
        probes.append((dict(id=id,name=id,program=str(target),runtime=str(program),cwd=str(root),args=args,
            autostart=False,autorestart=False,env={"PM_ULR_RESULT":str(result)}),result,expected,kind))
    for label,program in ps_candidates:
        for case,args in (("basic",basic),("edge",basic+edge)):
            add("ulr-"+label+"-"+case,program,
                ["-Named","value","-Flag"]+args,args,
                "ps-basic" if case=="basic" else "ps-edge")
    add("ulr-python-venv",venv/"Scripts"/"python.exe",basic+edge,basic+edge,"python")
    add("ulr-policy",ps_candidates[0][1],["-Named","policy"],[],"ps-policy")
    probes[-1][0]["env"]["PSExecutionPolicyPreference"]="AllSigned"
    settings=api("/api/settings")
    update={k:settings[k] for k in ("instance","revision","port","debug","process")}
    original=list(update["process"])
    update["process"]=original+[p for p,_,_,_ in probes]
    api("/api/settings","PUT",update)
    failures=[]
    def assert_runtime_candidates(target, expected):
        available=api("/api/runtime-candidates","POST",{"target":str(target)})
        print("ULR runtime discovery:",json.dumps({"target":str(target),"expected":[str(p) for p in expected],"available":available},ensure_ascii=True),flush=True)
        for candidate in available:
            check(Path(candidate).is_absolute() and Path(candidate).is_file(),
                  f"runtime suggestion is not an existing absolute file: {candidate}")
        for path in expected:
            # GetSystemDirectoryW and the environment can spell the same
            # Windows path differently. Require the actual file, not casing
            # or spelling equality; never accept only a matching basename.
            check(any(os.path.samefile(path,candidate) for candidate in available),
                  f"installed interpreter {path} not suggested; available: {available!r}")
    try:
        saved=api("/api/settings")
        for config,_,_,_ in probes:
            check(next(p for p in saved["process"] if p["id"]==config["id"])["runtime"]==config["runtime"],"selected runtime changed")
        assert_runtime_candidates(py_script,[venv/"Scripts"/"python.exe"])
        assert_runtime_candidates(ps_script,[path for _,path in ps_candidates])
        for config,result,expected,kind in probes:
            id=config["id"]
            act("start",id)
            native=None
            if kind=="python":
                def live_report():
                    item=find(id)
                    return item if result.is_file() and item.get("phase")=="running" and item.get("root_pid") and item.get("active_processes") else None
                native=wait(live_report,timeout=15)
                result.with_suffix(".release").touch()
            def completed():
                item=find(id)
                return item if item.get("phase") in ("exited","failed") and item.get("editable") else None
            def console():
                with urllib.request.urlopen(urllib.request.Request(base+f"/api/processes/{id}/console/download"),timeout=4) as response:
                    print("ULR fixture console:",id,repr(response.read(4096)),flush=True)
            started=time.monotonic()
            try: end=wait(completed,timeout=15)
            except AssertionError:
                try:
                    print("ULR fixture still active:",id,json.dumps(find(id),ensure_ascii=True),flush=True)
                    console()
                except Exception as diagnostic: print("ULR fixture diagnostics failed:",repr(diagnostic),flush=True)
                raise
            data=json.loads(result.read_text(encoding="utf-8-sig")) if result.is_file() else None
            print("ULR feasibility:",json.dumps({"id":id,"requested":expected,"actual":data,
                  "root_exit":end["last_exit"],"seconds":round(time.monotonic()-started,2),"native":native},ensure_ascii=True),flush=True)
            if data is None or end["last_exit"]!=23: console()
            if kind in ("ps-basic","ps-edge") and (data is None or end["last_exit"]!=23 or
                    data["Named"]!="value" or not data["Flag"] or data["Arguments"]!=expected):
                failures.append(id+": baseline -File invocation did not round-trip")
            if kind=="ps-policy" and (data is not None or end["last_exit"] in (None,0,23)):
                failures.append(id+": unsigned script executed despite restrictive process policy")
            if kind=="python" and (data is None or end["last_exit"]!=23 or data["argv"]!=expected or
                    Path(data["executable"])!=Path(config["runtime"]) or
                    Path(data["prefix"])!=venv or Path(data["base_prefix"])==venv or
                    native["active_processes"]<2 or data["pid"]==native["root_pid"] or
                    data["ppid"]!=native["root_pid"]):
                failures.append(id+": venv identity or argument round-trip failed")
        check(not failures,"; ".join(failures))
    finally:
        # The main smoke monitor owns the probe processes; release/stop before
        # removing only these temporary configured applications.
        for config,result,_,_ in probes:
            result.with_suffix(".release").touch()
            if not find(config["id"]).get("editable"):
                act("stop",config["id"])
                wait(lambda:find(config["id"]).get("editable"))
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug")}
        update["process"]=original
        api("/api/settings","PUT",update)


def ulr_managed_claims(root,api,act,find):
    """Competing script generations, opt-out direction and full cleanup."""
    script=root/"managed claims.py"
    script.write_text("import time\nprint('CLAIM_RUNNING',flush=True)\ntime.sleep(120)\n",encoding="ascii")
    distinct=root/"distinct claims.py"
    distinct.write_bytes(script.read_bytes())
    # Same script through another absolute pathname, independent of args.
    alias=root/"alias claims.py"
    os.link(script,alias)
    configs=[]
    for id,target,allow in [("claim-a",script,False),("claim-b",alias,False),
                             ("claim-optout",script,True),("claim-distinct",distinct,False)]:
        configs.append(dict(id=id,name=id,program=str(target),runtime=sys.executable,cwd=str(root),
            args=[id],autostart=False,autorestart=True,allow_multiple_instances=allow))
    original=api("/api/settings")["process"]
    def save(process):
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug")}
        update["process"]=process
        api("/api/settings","PUT",update)
    save(original+configs)
    def running(id):
        return wait(lambda:find(id) if find(id).get("phase")=="running" and find(id).get("root_pid") else None)
    def blocked(id):
        row=wait(lambda:find(id) if find(id).get("phase")=="failed" and find(id).get("editable") else None)
        check(row["root_pid"] is None and row["active_processes"]==0 and row["retries"]==0
              and "already reserved by" in row["error"],"duplicate was not blocked permanently: "+str(row))
    def stop(id):
        act("stop",id)
        wait(lambda:find(id).get("editable"))
    try:
        # Concurrent admission requests, without relying on winning order.
        from concurrent.futures import ThreadPoolExecutor
        with ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(lambda id:act("start",id),("claim-a","claim-b")))
        def pair_ready():
            rows=[find(id) for id in ("claim-a","claim-b")]
            return rows if sorted(r["phase"] for r in rows)==["failed","running"] else None
        rows=wait(pair_ready)
        winner=next(r["id"] for r in rows if r["phase"]=="running")
        loser=next(r["id"] for r in rows if r["phase"]=="failed")
        blocked(loser)
        act("start","claim-distinct");running("claim-distinct")
        act("start","claim-optout");running("claim-optout")
        stop(winner)
        act("start",loser);blocked(loser) # opt-out is still a reserved identity
        stop("claim-optout")
        act("start",loser);running(loser)
        check(find("claim-distinct")["phase"]=="running","distinct script was interrupted")
        print("ULR internal reservations: concurrent admission, file alias, distinct scripts, directional opt-out and cleanup verified",flush=True)
    finally:
        for config in configs:
            if not find(config["id"]).get("editable"):
                stop(config["id"])
        save(original)


def ulr_native_observation(root,system,api):
    """Native provider against real external same-user processes.
    No WMI script or mocked provider in this explicit application check."""
    target=root/"Observed entry.py"
    distinct=root/"Different entry.py"
    for path in (target,distinct):
        path.write_text("import os,time\nfrom pathlib import Path\nPath(os.environ['PM_OBSERVE_READY']).write_text('ready')\ntime.sleep(90)\n",encoding="ascii")
    ps=root/"Observed entry.ps1"
    ps.write_text("[IO.File]::WriteAllText($env:PM_OBSERVE_READY,'ready')\nStart-Sleep -Seconds 90\n",encoding="ascii")
    batch=root/"Observed launcher.cmd"
    batch.write_text('@echo off\r\necho ready > "%PM_OBSERVE_READY%"\r\nping -n 90 127.0.0.1 >nul\r\n',encoding="ascii")
    ps51=system/"WindowsPowerShell"/"v1.0"/"powershell.exe"
    ps7=Path(os.environ["ProgramFiles"])/"PowerShell"/"7"/"pwsh.exe"
    configs=[
        dict(id="observe-python",name="Observed Python",program=str(target),runtime=sys.executable,cwd=str(root),
             restart_policy="always",env={"PM_OBSERVE_READY":str(root/"managed-observe.ready")}),
        dict(id="observe-ps",name="Observed PowerShell",program=str(ps),runtime=str(ps7),cwd=str(root)),
        dict(id="observe-exe",name="Observed EXE",program=str(system/"PING.EXE"),cwd=str(system),args=["-n","61","127.0.0.1"]),
        dict(id="observe-batch",name="Observed batch",program=str(batch),cwd=str(root)),
    ]
    original=api("/api/settings")["process"]
    def save(process):
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug")}
        update["process"]=process
        api("/api/settings","PUT",update)
    save(original+configs)
    children=[]
    def check_state(id,expected,pid=None):
        row=api("/api/processes/"+id+"/refresh","POST")
        evidence=row["identity"]
        print("ULR native MI observation:",id,json.dumps(evidence),flush=True)
        check(evidence["state"]==expected and (pid is None or pid in evidence["pids"]),
              f"unexpected native identity evidence for {id}: {evidence!r}")
        check(row["editable"] and row["root_pid"] is None,"read-only observation changed managed lifecycle")
        check(set(evidence)<= {"state","pids","checked_at","reason"},"raw observation data leaked")
    def row(id):
        return next(p for p in api("/api/processes") if p["id"]==id)
    def action(id,action):
        return api("/api/processes/"+id+"/"+action,"POST")
    def blocked(id,expected,pid):
        action(id,"start")
        result=wait(lambda:row(id) if row(id)["phase"]=="failed" and row(id)["editable"] else None)
        check(result["identity"]["state"]==expected and pid in result["identity"]["pids"]
              and result["root_pid"] is None and result["active_processes"]==0 and result["retries"]==0,
              "protected launch did not block permanently: "+str(result))
    def stop(id):
        action(id,"stop")
        wait(lambda:row(id)["editable"])
    def spawn(command,ready=True,**kwargs):
        marker=root/(uuid.uuid4().hex+".ready")
        env={**os.environ,"PM_OBSERVE_READY":str(marker)}
        process=subprocess.Popen(command,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,stdin=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,env=env,**kwargs)
        children.append(process)
        if ready:
            def started():
                check(process.poll() is None,"external observation fixture exited before readiness")
                return marker.is_file()
            wait(started)
        return process
    def end(process):
        if process.poll() is None: process.terminate()
        process.wait(timeout=10)
    try:
        # A matching script name in a later ordinary argument is not an
        # entry-point match; distinct scripts on one runtime remain distinct.
        different=spawn([sys.executable,str(distinct),str(target)])
        check_state("observe-python","clear")
        end(different)
        relative=spawn([sys.executable,target.name],cwd=root)
        check_state("observe-python","possible_duplicate",relative.pid)
        blocked("observe-python","possible_duplicate",relative.pid)
        stop("observe-python")
        check(relative.poll() is None,"blocked/stop affected ambiguous external process")
        end(relative)
        exact=spawn([sys.executable,str(target),"different-port"])
        check_state("observe-python","running_elsewhere",exact.pid)
        blocked("observe-python","running_elsewhere",exact.pid)
        stop("observe-python")
        check(exact.poll() is None,"blocked/stop affected external process")
        # Directional opt-out lets the configured entry launch, not adopt
        # the external process. Stopping it leaves that process alive.
        configs[0]["allow_multiple_instances"]=True
        save(original+configs)
        action("observe-python","start")
        own=wait(lambda:row("observe-python") if row("observe-python")["phase"]=="running" else None)
        check(own["identity"]["state"]=="disabled" and own["root_pid"]!=exact.pid,
              "opt-out did not create its own generation")
        wait(lambda:(root/"managed-observe.ready").is_file())
        stop("observe-python")
        check(exact.poll() is None,"opt-out stop affected external process")
        configs[0]["allow_multiple_instances"]=False
        save(original+configs)
        end(exact)
        check_state("observe-python","clear")
        action("observe-python","start")
        own=wait(lambda:row("observe-python") if row("observe-python")["phase"]=="running" else None)
        check(own["identity"]["state"]=="clear","manual retry did not execute after external process ended")
        stop("observe-python")
        shell=spawn([str(ps51),"-NoProfile","-NonInteractive","-File",str(ps)])
        check_state("observe-ps","running_elsewhere",shell.pid)
        blocked("observe-ps","running_elsewhere",shell.pid)
        end(shell)
        check_state("observe-exe","clear")
        ping=spawn([str(system/"PING.EXE"),"-n","61","127.0.0.1"],ready=False)
        check_state("observe-exe","running_elsewhere",ping.pid)
        blocked("observe-exe","running_elsewhere",ping.pid)
        end(ping)
        check_state("observe-batch","unconfigured")
        cmd=system/"cmd.exe"
        # This is the exact resolver grammar. The child is only the
        # disposable fixture ping; kill its tree explicitly in cleanup.
        launcher=spawn(f'"{cmd}" /D /V:OFF /S /C ""{batch}""',executable=str(cmd),cwd=root)
        check_state("observe-batch","running_elsewhere",launcher.pid)
        blocked("observe-batch","running_elsewhere",launcher.pid)
        print("ULR native MI desktop: exact entrypoints, alternate runtime, relative ambiguity, ended PID, permanent admission blocks, explicit opt-out, manual recovery and no foreign process control verified",flush=True)
    finally:
        for config in configs:
            if not row(config["id"])["editable"]:
                stop(config["id"])
        for process in children:
            if process.poll() is None:
                subprocess.run([str(system/"taskkill.exe"),"/PID",str(process.pid),"/T","/F"],
                    stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=False,timeout=10)
            end(process)
        save(original)


def ulr_child_profile(root,system,api):
    """Learned child identity of a batch launcher: owned-job detection,
    running profile edit without interruption, reservation, external match,
    overlap warning and conflicting running edit rejection."""
    batch=root/"child launcher.cmd"
    batch.write_text('@echo off\r\nping -n 120 127.0.0.2 >nul\r\n',encoding="ascii")
    ping=system/"PING.EXE"
    configs=[dict(id="child-batch",name="Child batch",program=str(batch),cwd=str(root)),
             dict(id="child-exe",name="Child EXE",program=str(ping),cwd=str(system),args=["-n","120","127.0.0.2"])]
    original=api("/api/settings")["process"]
    def save(process):
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug")}
        update["process"]=process
        return api("/api/settings","PUT",update)
    def rejected(process,marker):
        try: save(process)
        except urllib.error.HTTPError as error:
            detail=error.read(8192).decode("utf-8",errors="replace")
            check(error.code==400 and marker in detail,f"unexpected rejection: {error.code} {detail}")
            return
        raise AssertionError("settings change was accepted: "+marker)
    def row(id): return next(p for p in api("/api/processes") if p["id"]==id)
    def action(id,name): return api("/api/processes/"+id+"/"+name,"POST")
    def running(id): return wait(lambda:row(id) if row(id)["phase"]=="running" and row(id)["root_pid"] else None)
    def stop(id):
        action(id,"stop");wait(lambda:row(id)["editable"])
    def evidence(id,expected,pid=None):
        found=api("/api/processes/"+id+"/refresh","POST")["identity"]
        print("ULR child profile evidence:",id,json.dumps(found),flush=True)
        check(found["state"]==expected and (pid is None or pid in found["pids"]),f"unexpected evidence for {id}: {found!r}")
    external=[]
    save(original+configs)
    try:
        evidence("child-batch","unconfigured")
        action("child-batch","start");launcher=running("child-batch")
        def detected():
            try: found=api("/api/processes/child-batch/child-candidates","POST")
            except urllib.error.HTTPError as error:
                if error.code==503: return None  # native scan slot busy; explicit retry
                raise
            return found if any(Path(c["executable"]).name.lower()=="ping.exe" for c in found) else None
        candidates=wait(detected)
        print("ULR child candidates:",json.dumps(candidates),flush=True)
        check(all(c["pid"]!=launcher["root_pid"] for c in candidates),"launcher root offered as child")
        child=next(c for c in candidates if Path(c["executable"]).name.lower()=="ping.exe")
        check(child["args"]==["-n","120","127.0.0.2"],"owned child arguments not detected exactly: "+str(child))
        configs[0]["child"]={"executable":child["executable"],"args":["127.0.0.2"]}
        saved=save(original+configs)
        check(any("identify the same application" in w for w in saved.get("warnings",[])),"overlap warning missing: "+str(saved.get("warnings")))
        after=row("child-batch")
        check(after["phase"]=="running" and after["root_pid"]==launcher["root_pid"],"profile edit interrupted running generation")
        stored=next(p for p in api("/api/settings")["process"] if p["id"]=="child-batch")
        check(stored.get("child")==configs[0]["child"],"child profile not persisted")
        rejected(original+[dict(configs[0],name="Renamed while running"),configs[1]],"only its child process")
        action("child-exe","start")
        blocked=wait(lambda:row("child-exe") if row("child-exe")["phase"]=="failed" and row("child-exe")["editable"] else None)
        check("already reserved by child-batch" in blocked["error"] and blocked["root_pid"] is None,"child claim did not reserve: "+str(blocked))
        stop("child-batch")
        evidence("child-batch","clear")
        outside=subprocess.Popen([str(ping),"-n","120","127.0.0.2"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,
            stdin=subprocess.DEVNULL,creationflags=subprocess.CREATE_NO_WINDOW)
        external.append(outside)
        evidence("child-batch","running_elsewhere",outside.pid)
        outside.terminate();outside.wait(timeout=10)
        # A running profile edit that would hide an overlap is rejected and
        # (scoped to 127.0.0.2: the main ping fixture is another PING.EXE)
        # leaves both generations and the saved profile unchanged.
        configs[0].pop("child")
        save(original+configs)
        action("child-exe","start");exe=running("child-exe")
        action("child-batch","start");launcher=running("child-batch")
        rejected(original+[dict(configs[0],child={"executable":child["executable"],"args":["127.0.0.2"]}),configs[1]],"overlaps running application child-exe")
        check(row("child-exe")["root_pid"]==exe["root_pid"] and row("child-batch")["root_pid"]==launcher["root_pid"],"rejected edit affected running applications")
        check("child" not in next(p for p in api("/api/settings")["process"] if p["id"]=="child-batch"),"rejected child profile persisted")
        print("ULR child profile: owned-job detection, running profile edit, reservation, external match, overlap warning and conflict rejection verified",flush=True)
    finally:
        for config in configs:
            if not row(config["id"])["editable"]: stop(config["id"])
        for process in external:
            if process.poll() is None: process.kill()
            process.wait(timeout=10)
        save(original)


def ulr_restart_policies(root,api,act,find):
    """Actual root exit codes exercise the canonical recovery policy."""
    script=root/"restart policy.py"
    script.write_text("import sys\nsys.exit(int(sys.argv[1]))\n",encoding="ascii")
    original=api("/api/settings")["process"]
    cases=[]
    for policy in ("never","on_failure","always"):
        for code in (0,23):
            id="retry-"+policy.replace("_","-")+"-"+str(code)
            expected=policy=="always" or (policy=="on_failure" and code!=0)
            cases.append((dict(id=id,name=id,program=str(script),runtime=sys.executable,cwd=str(root),
                args=[str(code)],autostart=False,restart_policy=policy),code,expected))
    def save(process):
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug")}
        update["process"]=process
        api("/api/settings","PUT",update)
    save(original+[config for config,_,_ in cases])
    try:
        for config,code,expected in cases:
            id=config["id"]
            act("start",id)
            def completed():
                row=find(id)
                return row if row.get("phase") in ("exited","failed","restart_wait") else None
            row=wait(completed)
            phase="restart_wait" if expected else ("exited" if code==0 else "failed")
            check(row["last_exit"]==code and row["phase"]==phase and row["retries"]==int(expected),
                  "incorrect native recovery policy: "+str(row))
            # The operator's stop cancels a pending retry under all policies.
            act("stop",id)
            wait(lambda:find(id).get("editable"))
        print("ULR recovery policy: native zero/nonzero exits, canonical policies and explicit stop verified",flush=True)
    finally:
        for config,_,_ in cases:
            if not find(config["id"]).get("editable"):
                act("stop",config["id"])
                wait(lambda:find(config["id"]).get("editable"))
        save(original)


SMOKE_SECTIONS=("core","handles","ulr-runtime","ulr-claims","ulr-restart","ulr-observation","ulr-child")
def selected_sections(known):
    """Optional development filter (TEST_FILTER, comma-separated section names)."""
    raw=os.environ.get("TEST_FILTER","").strip()
    if not raw: return set(known)
    chosen={name.strip() for name in raw.split(",") if name.strip()}
    unknown=chosen-set(known)
    if unknown: raise SystemExit(f"Unknown test filter {sorted(unknown)}; sections: {', '.join(known)}")
    print("Development filter, running only:",", ".join(n for n in known if n in chosen),flush=True)
    return chosen

def smoke(exe):
    sections=selected_sections(SMOKE_SECTIONS)
    want=sections.__contains__
    with tempfile.TemporaryDirectory(prefix="pm-smoke-") as directory:
        root = Path(directory)
        config = root / "config.toml"
        p, listener_port = port(), port()
        while listener_port == p: listener_port = port()
        # A legacy access token in the configuration must still load.
        token = secrets.token_hex(32)
        system = Path(os.environ["SystemRoot"]) / "System32"
        script = root / "listener.py"
        script.write_text("import socket,time,sys,ctypes,os\nassert os.environ['PM_TEST_ENV']=='test-雪', 'child environment override missing'\nassert all(stream.isatty() for stream in (sys.stdin,sys.stdout,sys.stderr)), 'not all three standard handles belong to a console'\nctypes.windll.kernel32.GetConsoleWindow.restype=ctypes.c_void_p\nctypes.windll.user32.IsWindowVisible.argtypes=[ctypes.c_void_p]\nassert not ctypes.windll.user32.IsWindowVisible(ctypes.windll.kernel32.GetConsoleWindow()), 'visible console'\nprint('CONPTY Unicode: \\u00fc \\u96ea \\U0001f680', flush=True)\nprint('CONPTY_STDERR_ONLY_MARKER', file=sys.stderr, flush=True)\ns=socket.socket();s.setsockopt(socket.SOL_SOCKET,socket.SO_EXCLUSIVEADDRUSE,1);s.bind(('127.0.0.1',int(sys.argv[1])));s.listen();time.sleep(180)\n", encoding="utf-8")
        def app(id, program, cwd, args, retry):
            return dict(id=id, name=id, program=str(program), cwd=str(cwd), args=args, autostart=True, autorestart=retry)
        entries = [app("ping", system/"PING.EXE", system, ["-n","120","127.0.0.1"], True),
                   # The listener measures generation teardown handles below.
                   # Opt out of instance discovery: the Windows WMI/RPC client
                   # keeps its own self-trimming handle pool (bounded, run
                   # 49830287893) that is unrelated to job/ConPTY cleanup.
                   {**app("listener", sys.executable, root, [str(script), str(listener_port)], False),"allow_multiple_instances":True}]
        pause_script=root/"pause.cmd"
        pause_script.write_text("@echo off\necho CMD_PAUSE_READY\npause >nul\necho CMD_PAUSE_RETURNED\nping -n 120 127.0.0.1 >nul\n",encoding="ascii")
        input_script=root/"input.py"
        input_script.write_text("""import ctypes,sys,time
from ctypes import wintypes
mode=sys.argv[1]
print('INPUT_READY',flush=True)
if mode=='python':
    try:
        value=input()
        print('UNEXPECTED_INPUT',flush=True)
    except EOFError:
        print('INPUT_EOF',flush=True)
else:
    k=ctypes.WinDLL('kernel32',use_last_error=True)
    k.GetStdHandle.restype=wintypes.HANDLE
    k.ReadConsoleW.argtypes=[wintypes.HANDLE,wintypes.LPVOID,wintypes.DWORD,ctypes.POINTER(wintypes.DWORD),wintypes.LPVOID]
    k.ReadConsoleW.restype=wintypes.BOOL
    buf=ctypes.create_unicode_buffer(32);count=wintypes.DWORD()
    ok=k.ReadConsoleW(k.GetStdHandle(-10),buf,len(buf),ctypes.byref(count),None)
    print('UNEXPECTED_INPUT' if count.value else 'CONSOLE_EMPTY_RETURN',flush=True)
time.sleep(180)
""",encoding="utf-8")
        entries.extend([{**app("pause",pause_script,root,[],False),"autostart":False},
                        {**app("python-input",sys.executable,root,[str(input_script),"python"],False),"autostart":False},
                        {**app("console-input",sys.executable,root,[str(input_script),"console"],False),"autostart":False}])
        rows = [f"port={p}", f'token="{token}"']
        for entry in entries:
            rows.append("[[process]]")
            for k,v in entry.items(): rows.append(f"{k}={json.dumps(v,ensure_ascii=False)}")
            if entry["id"]=="listener": rows.append('env = { PM_TEST_ENV = "test-雪" }')
        config.write_text("\n".join(rows)+"\n", encoding="utf-8")
        legacy=root/"logs"/"process-old.log"
        legacy.parent.mkdir()
        original=b"legacy\x00\xff\r\n\x1b[31m"
        legacy.write_bytes(original)
        base=f"http://127.0.0.1:{p}"
        def api(path, method="GET", body=None, origin=None, host=None, site=None):
            headers={}
            if origin: headers["Origin"]=origin
            if host: headers["Host"]=host
            if site: headers["Sec-Fetch-Site"]=site
            if body is not None: headers["Content-Type"]="application/json"
            req=urllib.request.Request(base+path,data=None if body is None else json.dumps(body).encode(),headers=headers,method=method)
            with urllib.request.urlopen(req,timeout=4) as response:
                return json.load(response)
        def denied(path, method, status, **kw):
            try: api(path,method,**kw)
            except urllib.error.HTTPError as e: check(e.code==status,f"Expected HTTP {status}, got {e.code}"); return
            raise AssertionError("Unexpected successful request")
        def find(id): return next((e for e in api("/api/processes") if e["id"]==id),{})
        def running(id, previous=None):
            def ready():
                if proc is not None and proc.poll() is not None:
                    raise AssertionError(f"Monitor exited before readiness: {proc.returncode:#x}")
                e=find(id)
                return e if e.get("phase")=="running" and e.get("root_pid") and e["root_pid"]!=previous else None
            return wait(ready)
        def listener_ready():
            with socket.create_connection(("127.0.0.1",listener_port),timeout=.5): return True
        def act(action,id="ping"): return api(f"/api/processes/{id}/{action}","POST")
        # Exercise the documented Windows implicit standard-handle duplication
        # edge case explicitly. Never depend on the CI shell's redirection.
        parent_output=root/"monitor-stdio.txt"
        def launch_monitor():
            with parent_output.open("ab",buffering=0) as redirected:
                return subprocess.Popen([str(exe),"run",str(config)],stdin=subprocess.DEVNULL,
                    stdout=redirected,stderr=redirected)
        proc=None
        try:
            proc=launch_monitor()
            first=running("ping"); listener=running("listener"); wait(listener_ready)
            fourth=first; endpoint=base+"/api/processes/listener/console"
            # Sections share this monitor; a development filter runs only the named ones.
            if want("core"):
                denied("/api/desktop/preferences","GET",404)
                denied("/api/settings","GET",403,origin="http://example.org")
                # No sign-in, but websites and rebound DNS names are rejected.
                denied("/api/settings","PUT",403,body={},origin="http://example.org")
                denied("/api/settings","GET",403,host=f"rebound.example:{p}")
                denied("/api/settings","GET",403,host=f"127.0.0.1:{p+1 if p<65535 else p-1}")
                denied("/api/settings","GET",403,site="cross-site")
                check(api("/api/settings",host=f"localhost:{p}",origin=f"http://localhost:{p}",site="same-origin")["active_port"]==p,"same-origin localhost rejected")
                with urllib.request.urlopen(base+"/",timeout=3) as response: check(b"Process Monitor" in response.read(),"dashboard missing")
                settings=api("/api/settings")
                check("token" not in settings and settings["network_access"] is False and not settings["network_active"] and settings["addresses"]==[],"loopback default or settings shape changed")
                check(settings["terminal_retention_mib"]==256,"legacy configuration default retention missing")
                policies={p["id"]:p for p in settings["process"]}
                check(policies["ping"]["restart_policy"]=="always" and policies["listener"]["restart_policy"]=="never",
                      "legacy restart policy migration changed intent")
                check(all("autorestart" not in p for p in settings["process"]),"legacy policy leaked into canonical settings")
                denied("/api/console/sessions","GET",403,origin="http://example.org")
                check(api("/api/console/legacy")==[{"name":"process-old.log","bytes":len(original)}],"legacy inventory incorrect")
                grant=api("/api/console/legacy/process-old.log/grant","POST")["url"]
                with urllib.request.urlopen(base+grant,timeout=4) as response:
                    check(response.read()==original,"legacy download changed original bytes")
                denied(grant,"GET",404)
                denied("/api/console/legacy/not-a-log/grant","POST",404)
                check(legacy.read_bytes()==original,"legacy bytes changed")
                denied("/api/processes/unknown/console","GET",404)
                denied("/api/processes/ping/console/input","POST",404,body={"text":"fixture"})
                denied("/api/console/legacy/%2e%2e%2foutside.log/grant","POST",404)
                end=time.monotonic()+10
                while time.monotonic()<end:
                    with urllib.request.urlopen(urllib.request.Request(base+"/api/processes/listener/console/download"),timeout=4) as response:
                        transcript=response.read().decode("utf-8",errors="replace")
                    if "CONPTY Unicode:" in transcript and "\U0001f680" in transcript and "CONPTY_STDERR_ONLY_MARKER" in transcript: break
                    time.sleep(.1)
                check("CONPTY Unicode:" in transcript and "\U0001f680" in transcript,"native Unicode console output missing")
                with urllib.request.urlopen(urllib.request.Request(base+"/api/processes/listener/console/download"),timeout=4) as response:
                    data=response.read()
                    check("CONPTY Unicode: \u00fc \u96ea \U0001f680".encode("utf-8") in data,"download lost native Unicode bytes")
                    check(b"CONPTY_STDERR_ONLY_MARKER" in data,"native stderr did not reach ConPTY")
                leaked=parent_output.read_bytes()
                check(b"CONPTY Unicode:" not in leaked and b"CONPTY_STDERR_ONLY_MARKER" not in leaked,
                    "managed application stdout/stderr escaped into redirected monitor output")
                endpoint=base+"/api/processes/listener/console"
                def viewer():
                    return urllib.request.urlopen(urllib.request.Request(endpoint),timeout=4)
                # One viewer initially does not consume output; the other observes
                # the same ordered bytes independently.
                with viewer() as slow, viewer() as response:
                    terminal_data(response,"CONPTY Unicode: \u00fc \u96ea \U0001f680".encode("utf-8"))
                    terminal_data(slow,"CONPTY Unicode: \u00fc \u96ea \U0001f680".encode("utf-8"))
                session=wait(lambda:next((r for r in api("/api/console/sessions") if r["app_id"]=="listener"),None))
                session_id=session["id"]
                grant=api(f"/api/console/sessions/{session_id}/grant","POST")["url"]
                with urllib.request.urlopen(base+grant,timeout=4) as response:
                    check(response.read().startswith(data),"native download grant altered earlier retained prefix")
                denied(grant,"GET",404)
                denied("/api/console/sessions/invalid/stream","GET",404)
                # Exhaust viewer slots while retaining an independent export slot.
                # Close one and prove a new viewer can be admitted within 2 s.
                import contextlib
                with contextlib.ExitStack() as stack:
                    views=[stack.enter_context(viewer()) for _ in range(3)]
                    check(isinstance(api('/api/processes'), list), 'control API unavailable at full viewer capacity')
                    denied("/api/processes/listener/console","GET",429)
                    export=api(f"/api/console/sessions/{session_id}/grant","POST")["url"]
                    denied(f"/api/console/sessions/{session_id}/grant","POST",429)
                    with urllib.request.urlopen(base+export,timeout=4) as response:
                        check(response.read().startswith(data),"export unavailable at full viewer capacity")
                    views[0].close()
                    def available_view():
                        try: return viewer()
                        except urllib.error.HTTPError as e:
                            check(e.code==429,"unexpected viewer admission status")
                            return None
                    with wait(available_view,timeout=2) as replacement:
                        terminal_data(replacement,"CONPTY Unicode: \u00fc \u96ea \U0001f680".encode("utf-8"))
                print("Native ConPTY, redirected parent stdio isolation, all three native console handles, invisible console, UTF-8 download, running history, three-viewer and independent export admission, one-use grants and original legacy bytes verified")
                bad={k:settings[k] for k in ("instance","revision","port","debug","process")}
                denied("/api/settings","PUT",400,body={**bad,"terminal_retention_mib":15})
                denied("/api/settings","PUT",400,body={**bad,"terminal_retention_mib":1025})
                bad["process"]=json.loads(json.dumps(bad["process"]))
                bad["process"][0]["name"]="changed while running"
                denied("/api/settings","PUT",400,body=bad)
                check(api("/api/settings")["revision"]==settings["revision"],"failed edit changed revision")
                check(act("start")["root_pid"]==first["root_pid"],"duplicate start")
                kill(first["root_pid"])
                second=running("ping",first["root_pid"]); check(second["retries"]==1,"auto retry count")
                act("restart")
                third=running("ping",second["root_pid"]); check(not alive(second["root_pid"]),"old root survived restart")
                act("stop"); wait(lambda:find("ping").get("phase")=="stopped")
                time.sleep(6); check(find("ping")["phase"]=="stopped","stop triggered retry")
                history=next(r for r in api("/api/console/sessions") if r["app_id"]=="ping")
                session_id=history["id"]
                check(history["recording"]=="complete","normal stop failed to finalize transcript")
                with urllib.request.urlopen(urllib.request.Request(base+"/api/processes/ping/console"),timeout=4) as response:
                    status=latest_terminal_status(response,session_id)
                    check(status.startswith("Ended"),"finalized latest terminal status: "+status)
                with urllib.request.urlopen(urllib.request.Request(base+f"/api/console/sessions/{session_id}/stream"),timeout=4) as response:
                    replay=finite_terminal(response,session_id)
                grant=api(f"/api/console/sessions/{session_id}/grant","POST")["url"]
                with urllib.request.urlopen(base+grant,timeout=4) as response:
                    downloaded=response.read()
                    check(downloaded==replay,"finite historical replay differs from exact download")
                    import hashlib
                    print("Historical snapshot bytes and SHA-256:",len(replay),hashlib.sha256(downloaded).hexdigest())
                # A grant holds a real file and permit and expires without redemption.
                def available_grant():
                    try: return api(f"/api/console/sessions/{session_id}/grant","POST")["url"]
                    except urllib.error.HTTPError as e:
                        check(e.code==429,"unexpected grant admission status")
                        return None
                expiring=wait(available_grant,timeout=2)
                deadline=time.monotonic()+31
                # The only export slot must remain occupied until the unredeemed
                # grant expires; viewers remain independent of it.
                denied(f"/api/console/sessions/{session_id}/grant","POST",429)
                # Test actual unattended stdin behavior without manufacturing input.
                # Both EOF/empty return and an unsupported blocked prompt are valid;
                # arbitrary input and inability to stop are not.
                for app_id,marker in (("pause",b"CMD_PAUSE_READY"),("python-input",b"INPUT_READY"),("console-input",b"INPUT_READY")):
                    act("start",app_id); row=running(app_id)
                    with urllib.request.urlopen(urllib.request.Request(base+f"/api/processes/{app_id}/console"),timeout=4) as response:
                        terminal_data(response,marker)
                    time.sleep(.3)
                    check(find(app_id)["phase"]=="running",f"{app_id} unexpectedly exited")
                    start=time.monotonic();act("stop",app_id)
                    wait(lambda:find(app_id)["phase"]=="stopped",timeout=10)
                    check(time.monotonic()-start<=10 and not alive(row["root_pid"]),f"{app_id} could not be stopped")
                    record=next(r for r in api("/api/console/sessions") if r["app_id"]==app_id)
                    with urllib.request.urlopen(urllib.request.Request(base+f"/api/console/sessions/{record['id']}/stream"),timeout=4) as response:
                        output=finite_terminal(response,record["id"])
                    check(marker in output and b"UNEXPECTED_INPUT" not in output,"unattended input contract failed")
                    outcome=next((x.decode() for x in (b"CMD_PAUSE_RETURNED",b"INPUT_EOF",b"CONSOLE_EMPTY_RETURN") if x in output),"blocked until explicit stop")
                    print(f"Native unattended {app_id}: {outcome}; explicit stop completed")
                # Keep the expiry measurement concurrent with other smoke work.
                update={k:settings[k] for k in ("instance","revision","port","process")}
                update["process"]=json.loads(json.dumps(update["process"]))
                update["process"][0]["name"]="Ping edited"
                saved=api("/api/settings","PUT",update)
                check(saved["revision"]==settings["revision"]+1,"revision not incremented")
                check(saved["instance"]==settings["instance"],"instance changed during save")
                wrong_instance={**update,"revision":saved["revision"],"instance":"different-monitor"}
                denied("/api/settings","PUT",409,body=wrong_instance)
                check(find("listener")["root_pid"]==listener["root_pid"],"unchanged process replaced")
                check(find("ping")["phase"]=="stopped","edit unexpectedly started process")
                check(any(r["id"]==session_id and r["app_id"]=="ping" for r in api("/api/console/sessions")),"edit lost immutable session identity")
                denied("/api/settings","PUT",409,body=update)
                check("Ping edited" in config.read_text(encoding="utf-8"),"edit not persisted")
                check("token" not in tomllib.loads(config.read_text(encoding="utf-8")),"legacy access token was written back")
                check("settings saved" in api("/api/diagnostics"),"diagnostic event missing")
                act("start"); fourth=running("ping")
                while (remaining:=deadline-time.monotonic())>0: time.sleep(remaining)
                with contextlib.ExitStack() as stack:
                    for _ in range(3): stack.enter_context(viewer())
                    denied("/api/processes/listener/console","GET",429)
                    # Prove expiry releases capacity without first redeeming or
                    # otherwise removing the expired grant through its URL.
                    replacement=wait(available_grant,timeout=2)
                    with urllib.request.urlopen(base+replacement,timeout=4) as response:
                        check(bool(response.read()),"expired grant did not release export capacity")
                denied(expiring,"GET",404)
                print("Expired grant released its export permit independently of viewers")
                proc.kill(); proc.wait(timeout=10)
                wait(lambda:not alive(fourth["root_pid"]) and not alive(listener["root_pid"]))
                proc=launch_monitor()
                fourth=running("ping"); listener=running("listener"); wait(listener_ready)
                check(find("ping")["name"]=="Ping edited","saved settings not restored")
            if want("handles"):
                # Exercise repeated complete generation ownership on a real stable
                # executable. Keep actual process handles until each exit is observed.
                def listener_stop(row):
                    handle=kernel.OpenProcess(0x100000,False,row["root_pid"])
                    check(bool(handle),"cannot retain listener process handle")
                    try:
                        act("stop","listener")
                        wait(lambda:find("listener").get("editable"))
                        check(kernel.WaitForSingleObject(handle,0)==0,"previous generation survived finalization")
                    finally:kernel.CloseHandle(handle)
                listener_stop(listener)
                count_handles=kernel.GetProcessHandleCount
                count_handles.argtypes=[wintypes.HANDLE,ctypes.POINTER(wintypes.DWORD)]
                count_handles.restype=wintypes.BOOL
                monitor_handle=kernel.OpenProcess(0x1000,False,proc.pid)
                check(bool(monitor_handle),"cannot query monitor handles")
                def handle_count():
                    samples=[]
                    for _ in range(3):
                        time.sleep(.2)
                        count=wintypes.DWORD()
                        check(count_handles(monitor_handle,ctypes.byref(count)),"handle count failed")
                        samples.append(count.value)
                    return min(samples)
                try:
                    # Warm existing supervisor and HTTP thread pool before baseline.
                    for _ in range(2):
                        act("start","listener");listener=running("listener");wait(listener_ready);listener_stop(listener)
                    before=handle_count()
                    for _ in range(20):
                        act("start","listener");listener=running("listener");wait(listener_ready);listener_stop(listener)
                    after=handle_count()
                    print(f"20 finalized native generations: monitor handles before={before} after={after}")
                    check(after<=before,"monitor handles grew across finalized generations")
                finally:kernel.CloseHandle(monitor_handle)
            if not want("handles"):
                # Later sections start as after "handles": listener stopped.
                act("stop","listener"); wait(lambda:find("listener").get("editable"))
            if want("ulr-runtime"): ulr_runtime_feasibility(root,system,api,act,find,base)
            if want("ulr-claims"): ulr_managed_claims(root,api,act,find)
            if want("ulr-restart"): ulr_restart_policies(root,api,act,find)
            if want("ulr-observation"): ulr_native_observation(root,system,api)
            if want("ulr-child"): ulr_child_profile(root,system,api)
            act("start","listener");listener=running("listener");wait(listener_ready)
            # An idle live HTTP stream must not retain its connection through
            # shutdown, even before native owned-process teardown completes.
            import http.client
            with urllib.request.urlopen(urllib.request.Request(endpoint),timeout=2) as response:
                terminal_data(response,b"CONPTY_STDERR_ONLY_MARKER")
                started=time.monotonic()
                try: api("/api/quit","POST")
                except OSError: pass
                try: response.read(65536)
                except (http.client.IncompleteRead,ConnectionResetError,ConnectionAbortedError): pass
                check(time.monotonic()-started<=2,"live stream did not cancel within two seconds of shutdown")
            check(proc.wait(timeout=15)==0,"UI exit failed")
            check(not alive(fourth["root_pid"]) and not alive(listener["root_pid"]),"child survived UI exit")
            check(legacy.read_bytes()==original,"legacy original changed during lifecycle or restart")
            print("Foreground smoke passed")
        finally:
            if proc and proc.poll() is None: proc.kill(); proc.wait(timeout=10)
            for log in root.glob("*.log"):
                print(log.name, log.read_text(encoding="utf-8",errors="replace")[-2000:])

def protected_object(path,data=None,allow_sibling_creation=False,allow_file_write=False):
    import msvcrt
    class SecurityAttributes(ctypes.Structure):
        _fields_=[("nLength",wintypes.DWORD),("lpSecurityDescriptor",ctypes.c_void_p),
                  ("bInheritHandle",wintypes.BOOL)]
    adv=ctypes.WinDLL("advapi32",use_last_error=True)
    convert=adv.ConvertStringSecurityDescriptorToSecurityDescriptorW
    convert.argtypes=[wintypes.LPCWSTR,wintypes.DWORD,ctypes.POINTER(ctypes.c_void_p),ctypes.c_void_p]
    convert.restype=wintypes.BOOL
    local_free=kernel.LocalFree
    local_free.argtypes=[ctypes.c_void_p];local_free.restype=ctypes.c_void_p
    create_dir=kernel.CreateDirectoryW
    create_dir.argtypes=[wintypes.LPCWSTR,ctypes.POINTER(SecurityAttributes)]
    create_dir.restype=wintypes.BOOL
    create_file=kernel.CreateFileW
    create_file.argtypes=[wintypes.LPCWSTR,wintypes.DWORD,wintypes.DWORD,
        ctypes.POINTER(SecurityAttributes),wintypes.DWORD,wintypes.DWORD,wintypes.HANDLE]
    create_file.restype=wintypes.HANDLE
    flags="OICI" if data is None else ""
    descriptor=ctypes.c_void_p()
    sddl=f"O:BAG:BAD:P(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)(A;{flags};0x1200a9;;;LS)"
    if allow_sibling_creation:
        check(data is None,"creation ACE only applies to directories")
        sddl+="(A;;0x2;;;BU)"
    if allow_file_write:
        check(data is not None,"write ACE fixture only applies to files")
        sddl+="(A;;0x2;;;BU)"
    if not convert(sddl,1,ctypes.byref(descriptor),None):raise ctypes.WinError(ctypes.get_last_error())
    try:
        attr=SecurityAttributes(ctypes.sizeof(SecurityAttributes),descriptor,False)
        if data is None:
            if not create_dir(str(path),ctypes.byref(attr)):raise ctypes.WinError(ctypes.get_last_error())
        else:
            handle=create_file(str(path),0x40000000,0,ctypes.byref(attr),1,0x80,None)
            if handle==ctypes.c_void_p(-1).value:raise ctypes.WinError(ctypes.get_last_error())
            with os.fdopen(msvcrt.open_osfhandle(handle,os.O_BINARY|os.O_WRONLY),"wb") as file:file.write(data)
    finally:local_free(descriptor)


def protected_python_fixture(staged):
    import shutil
    base=Path(sys.base_prefix)
    source_venv=staged.parent/("pm-venv-source-"+uuid.uuid4().hex)
    runtime=staged/"Python base"
    env=staged/"Python environment"
    protected_object(runtime)
    protected_object(env)
    protected_object(env/"Scripts")
    protected_object(env/"Lib")
    protected_object(env/"Lib"/"site-packages")
    try:
        # Stage genuine installed CPython runtime, not a mock executable.
        # Avoid copying unrelated packages and tooling.
        for path in base.iterdir():
            if path.is_file() and (path.name.lower()=="python.exe" or path.suffix.lower() in (".dll",".zip")):
                protected_object(runtime/path.name,path.read_bytes())
        for name in ("Lib","DLLs"):
            source=base/name
            dest=runtime/name
            protected_object(dest)
            for path in source.rglob("*"):
                rel=path.relative_to(source)
                if any(part.lower() in ("site-packages","__pycache__","test","tests","idlelib","tkinter","turtledemo","ensurepip","venv") for part in rel.parts):
                    continue
                target=dest/rel
                if path.is_dir():protected_object(target)
                elif path.is_file() and path.suffix.lower() in (".py",".pyd",".dll",".zip",".txt",".pem",".dat"):
                    protected_object(target,path.read_bytes())
        subprocess.run([sys.executable,"-m","venv","--without-pip",str(source_venv)],check=True,timeout=30)
        protected_object(env/"Scripts"/"python.exe",(source_venv/"Scripts"/"python.exe").read_bytes())
    finally:
        if source_venv.exists():shutil.rmtree(source_venv)
    cfg=env/"pyvenv.cfg"
    content=("home = "+str(runtime)+"\ninclude-system-site-packages = false\nversion = "+sys.version.split()[0]+"\n").encode("utf-8")
    protected_object(cfg,content)
    protected_object(env/"Lib"/"site-packages"/"ulr_fixture.py",b"VALUE = 'PROTECTED_VENV_SITE_PACKAGE'\n")
    script=staged/"trusted.py"
    protected_object(script,("""import sys,site,os,ulr_fixture,time
assert sys.flags.isolated and sys.flags.ignore_environment and not site.ENABLE_USER_SITE
assert os.path.normcase(sys.prefix)==os.path.normcase(sys.argv[1])
assert os.path.normcase(sys.base_prefix)==os.path.normcase(sys.argv[2])
assert os.path.normcase(os.path.dirname(__file__)) not in [os.path.normcase(p) for p in sys.path]
print(ulr_fixture.VALUE,flush=True)
time.sleep(180)
""").encode("utf-8"))
    return runtime,env,cfg,content,script


def protected_service_smoke(exe):
    """Actual protected product-owned service provisioning and ownership.
    Only the external operator staging directory is prepared by this test."""
    import hashlib
    import shutil
    check(os.environ.get("GITHUB_ACTIONS")=="true" and os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted",
          "protected service test requires a disposable hosted runner")
    program_files=Path(os.environ["ProgramFiles"])
    product=program_files/"ProcessMonitor.Service"
    check(not product.exists(),"refusing to alter an existing protected installation")
    check(subprocess.run(["sc.exe","query","ProcessMonitor"],capture_output=True).returncode==1060,
          "refusing to modify an existing service")
    system=Path(os.environ["SystemRoot"])/"System32"
    # Explicit native security descriptor on creation. icacls /setowner
    # after inheritance removal failed with access denied on hosted runners.
    # This fixture is external to the product-owned installation.
    staged=program_files/("pm-operator-"+uuid.uuid4().hex)
    image=staged/"process-monitor.exe"
    source=staged/"config.toml"
    fixed_port=port()
    script=staged/"child.cmd"
    removed_script=staged/"removed.cmd"
    child_name="pm-child-"+uuid.uuid4().hex+".exe"
    protected_object(staged)
    try:
        protected_object(staged/child_name,(system/"PING.EXE").read_bytes())
        protected_object(script,('@echo off\r\necho SERVICE_CONPTY_READY\r\nstart "" /b "'+str(staged/child_name)+'" -n 120 127.0.0.1\r\n').encode("ascii"))
        protected_object(removed_script,b"@echo off\r\nexit /b 0\r\n")
        protected_object(image,exe.read_bytes())
        writable_parent=staged/"sibling-creation"
        protected_object(writable_parent,allow_sibling_creation=True)
        insecure_image=writable_parent/"process-monitor.exe"
        protected_object(insecure_image,exe.read_bytes())
        rows=[f"port={fixed_port}",f'token="{secrets.token_hex(32)}"',"[[process]]",
              'id="child"','name="Owned child tree"',f'program={json.dumps(str(script))}',
              f'cwd={json.dumps(str(staged))}',"args=[]","autostart=true","autorestart=false",
              "[[process]]",'id="removed"','name="Unavailable workload"',f'program={json.dumps(str(removed_script))}',
              f'cwd={json.dumps(str(staged))}',"args=[]","autostart=true","autorestart=true"]
        protected_object(source,("\n".join(rows)+"\n").encode("utf-8"))
    except BaseException:
        shutil.rmtree(staged)
        raise
    # Retain actual OS handles across stop/restart: a PID can be reused.
    class ProcessEntry(ctypes.Structure):
        _fields_=[("dwSize",wintypes.DWORD),("cntUsage",wintypes.DWORD),("th32ProcessID",wintypes.DWORD),
            ("th32DefaultHeapID",ctypes.c_size_t),("th32ModuleID",wintypes.DWORD),("cntThreads",wintypes.DWORD),
            ("th32ParentProcessID",wintypes.DWORD),("pcPriClassBase",wintypes.LONG),("dwFlags",wintypes.DWORD),
            ("szExeFile",wintypes.WCHAR*260)]
    snapshot=kernel.CreateToolhelp32Snapshot
    snapshot.argtypes=[wintypes.DWORD,wintypes.DWORD];snapshot.restype=wintypes.HANDLE
    first=kernel.Process32FirstW;next_entry=kernel.Process32NextW
    for func in (first,next_entry):
        func.argtypes=[wintypes.HANDLE,ctypes.POINTER(ProcessEntry)];func.restype=wintypes.BOOL
    child_handles=[]
    def owned_child():
        handle=snapshot(2,0)
        if handle==ctypes.c_void_p(-1).value:raise ctypes.WinError(ctypes.get_last_error())
        try:
            e=ProcessEntry();e.dwSize=ctypes.sizeof(e)
            found=[];ok=first(handle,ctypes.byref(e))
            while ok:
                if e.szExeFile.lower()==child_name.lower():found.append(e.th32ProcessID)
                ok=next_entry(handle,ctypes.byref(e))
            check(len(found)<=1,"overlapping service child generations")
            if not found:return None
            child_handle=kernel.OpenProcess(0x100000,False,found[0])
            if not child_handle:raise ctypes.WinError(ctypes.get_last_error())
            child_handles.append(child_handle)
            return child_handle
        finally:kernel.CloseHandle(handle)
    def ended(handle):
        check(kernel.WaitForSingleObject(handle,10000)==0,"actual service child survived termination")
    installed=False
    unrelated=False
    def raw(*args):
        return subprocess.run([str(x) for x in args],capture_output=True,text=True,timeout=40)
    def failed(*args):
        value=raw(*args)
        check(value.returncode!=0,"unsafe operation unexpectedly succeeded")
    try:
        # Original tested binary in the user-writable checkout must not be
        # registered as a privileged service image.
        failed(exe,"install-service",source)
        check(not product.exists(),"unsafe install created product storage")
        failed(insecure_image,"install-service",source)
        check(not product.exists(),"protected EXE in a sibling-writable directory was accepted")
        # A colliding SCM name must not authorize replacement or deletion.
        # This disposable registration is never started.
        command("sc.exe","create","ProcessMonitor","binPath=",str(system/"PING.EXE"),"start=","demand")
        unrelated=True
        before=command("sc.exe","qc","ProcessMonitor")
        failed(image,"install-service",source)
        failed(image,"uninstall-service")
        check(command("sc.exe","qc","ProcessMonitor")==before,"unrelated service registration was changed")
        command("sc.exe","delete","ProcessMonitor")
        unrelated=False
        wait(lambda:raw("sc.exe","query","ProcessMonitor").returncode==1060)
        command(str(image),"install-service",str(source))
        installed=True
        actual_image=product/"process-monitor.exe"
        actual_config=product/"data"/"config.toml"
        check(hashlib.sha256(actual_image.read_bytes()).digest()==hashlib.sha256(exe.read_bytes()).digest(),
              "service image differs from tested binary")
        check(actual_config.is_file(),"protected config was not created")
        config=tomllib.loads(actual_config.read_text(encoding="utf-8"))
        check("token" not in config,"service configuration kept a legacy access token")
        check(config["port"]==fixed_port,"service port changed")
        qc=command("sc.exe","qc","ProcessMonitor")
        check(str(actual_image).lower() in qc.lower() and str(actual_config).lower() in qc.lower()
              and "LocalService".lower() in qc.lower() and "DEMAND_START" in qc,
              "SCM image/account/start type mismatch")
        # Independent ACL observation: no Users/Everyone/Authenticated Users
        # grant in the private data directory; LocalService may not replace EXE.
        acl_image=command("icacls",str(actual_image))
        acl_data=command("icacls",str(product/"data"))
        check("LOCAL SERVICE:(RX)" in acl_image.upper(),"image service permission not read/execute")
        check("LOCAL SERVICE" in acl_data.upper() and not any(x in acl_data.upper() for x in
              ("EVERYONE:","AUTHENTICATED USERS:","BUILTIN\\USERS:")),"service data ACL is not private")
        failed(image,"install-service",source)
        def api(path,method="GET",body=None,origin=None):
            headers={"Origin":origin} if origin else {}
            if body is not None:headers["Content-Type"]="application/json"
            req=urllib.request.Request(f"http://127.0.0.1:{fixed_port}"+path,headers=headers,
                data=None if body is None else json.dumps(body).encode(),method=method)
            with urllib.request.urlopen(req,timeout=4) as response:return json.load(response)
        def child():
            item=api("/api/processes")[0]
            return item if item.get("active_processes",0) and item.get("phase")=="running" else None
        removed_script.unlink()
        command("sc.exe","start","ProcessMonitor")
        wait(lambda:service_state()==4)
        wait(child)
        def removed_failed():
            item=next(p for p in api("/api/processes") if p["id"]=="removed")
            return item if item["phase"]=="failed" and item["editable"] else None
        blocked=wait(removed_failed)
        check(blocked["root_pid"] is None and blocked["active_processes"]==0 and blocked["retries"]==0
              and blocked["error"],"missing service workload was not isolated as permanent failure")
        initial_child=wait(owned_child)
        with urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{fixed_port}/api/processes/child/console"),timeout=4) as response:
            terminal_data(response,b"SERVICE_CONPTY_READY")
        try:api("/api/settings",origin="http://example.org")
        except urllib.error.HTTPError as e:check(e.code==403,"cross-origin service request was not rejected")
        else:raise AssertionError("cross-origin request controlled the service")
        # Stop the old tree before changing it, then reject an unprotected
        # workload and prove the on-disk configuration is unchanged.
        api("/api/processes/child/stop","POST")
        wait(lambda:api("/api/processes")[0]["active_processes"]==0)
        ended(initial_child)
        # Tree exit does not imply the native console has finished draining.
        wait(lambda:api("/api/processes")[0]["editable"])
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        update["process"][0]["program"]=str(exe)
        before=actual_config.read_bytes()
        try:api("/api/settings","PUT",update)
        except urllib.error.HTTPError as e:check(e.code==400,"unprotected workload not rejected")
        else:raise AssertionError("unprotected service workload accepted")
        check(actual_config.read_bytes()==before,"rejected service change altered config")
        update["process"][0]["program"]=str(script)
        update["process"][0]["env"]={"PATH":str(staged)}
        try:api("/api/settings","PUT",update)
        except urllib.error.HTTPError as e:check(e.code==400,"service override not rejected")
        else:raise AssertionError("unsafe service environment override accepted")
        check(actual_config.read_bytes()==before,"rejected service override altered config")
        del update["process"][0]["env"]
        update["process"][0]["name"]="Persisted child"
        api("/api/settings","PUT",update)
        api("/api/processes/child/start","POST")
        wait(child)
        before_stop=wait(owned_child)
        command("sc.exe","stop","ProcessMonitor");wait(lambda:service_state()==1)
        ended(before_stop)
        command("sc.exe","start","ProcessMonitor");wait(lambda:service_state()==4)
        wait(child)
        before_remove=wait(owned_child)
        settings=api("/api/settings")
        check(settings["process"][0]["name"]=="Persisted child","service persistence failed")
        check(settings["process"][1]["id"]=="removed","unavailable entry was discarded during save")
        blocked=wait(removed_failed)
        check(blocked["retries"]==0,"unavailable workload unexpectedly retried after service restart")
        # Replace the missing file with a readable but untrusted one. No
        # workload may run merely because it was admitted at import time.
        protected_object(removed_script,b"@echo off\r\nexit /b 31\r\n",allow_file_write=True)
        api("/api/processes/removed/start","POST")
        denied=wait(removed_failed)
        check(denied["root_pid"] is None and denied["active_processes"]==0 and denied["retries"]==0
              and "untrusted service path" in denied["error"],"unsafe retained workload was not denied")
        repaired=staged/"repaired.cmd"
        protected_object(repaired,b"@echo off\r\necho REPAIRED_WORKLOAD\r\nexit /b 0\r\n")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        update["process"][1].update(program=str(repaired),autostart=False,restart_policy="never")
        api("/api/settings","PUT",update)
        api("/api/processes/removed/start","POST")
        def repaired_exited():
            item=next(p for p in api("/api/processes") if p["id"]=="removed")
            return item if item["phase"]=="exited" and item["editable"] else None
        check(wait(repaired_exited)["last_exit"]==0,"repaired service workload did not complete successfully")
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        update["process"]=[p for p in update["process"] if p["id"]!="removed"]
        api("/api/settings","PUT",update)
        check(len(api("/api/processes"))==1,"repaired entry could not be removed while sibling runs")
        # A venv redirector is not a complete trust boundary. Exercise the
        # actual protected runtime, then change its base and startup paths.
        runtime,venv,venv_cfg,venv_content,python_script=protected_python_fixture(staged)
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        entry=dict(id="protected-python",name="Protected Python",program=str(python_script),
            runtime=str(venv/"Scripts"/"python.exe"),cwd=str(staged),args=[str(venv),str(runtime)],
            autostart=False,autorestart=True)
        update["process"].append(entry)
        update["process"].append({**entry,"id":"protected-python-check","name":"Protected Python check"})
        api("/api/settings","PUT",update)
        def python_row():
            return next(p for p in api("/api/processes") if p["id"]=="protected-python")
        def stop_python():
            api("/api/processes/protected-python/stop","POST")
            wait(lambda:python_row()["editable"])
        def start_python():
            api("/api/processes/protected-python/start","POST")
            with urllib.request.urlopen(urllib.request.Request(
                    f"http://127.0.0.1:{fixed_port}/api/processes/protected-python/console"),timeout=10) as response:
                terminal_data(response,b"PROTECTED_VENV_SITE_PACKAGE")
            running=wait(lambda:python_row() if python_row()["active_processes"]>=2 else None)
            check(running["phase"]=="running","protected Python tree not running")
        def expect_denial(marker):
            api("/api/processes/protected-python/start","POST")
            denied=wait(lambda:python_row() if python_row()["phase"]=="failed" and python_row()["editable"] else None)
            check(denied["root_pid"] is None and denied["active_processes"]==0 and denied["retries"]==0
                and marker in denied["error"],"protected runtime did not fail closed: "+str(denied))
            check(child() is not None,"blocked runtime interrupted healthy sibling")
        start_python()
        native=api("/api/processes/protected-python-check/refresh","POST")["identity"]
        print("ULR native MI LocalService:",json.dumps(native),flush=True)
        check(native["state"]=="running_managed" and python_row()["root_pid"] in native["pids"],
              "native MI did not verify real protected venv root: "+str(native))
        stop_python()
        ended_evidence=api("/api/processes/protected-python-check/refresh","POST")["identity"]
        check(ended_evidence["state"]=="clear","native MI retained ended protected process: "+str(ended_evidence))
        # Explicitly make base home untrusted, independently of hosted-tool ACL.
        untrusted=staged/"untrusted-python"
        protected_object(untrusted,allow_sibling_creation=True)
        venv_cfg.unlink()
        protected_object(venv_cfg,("home = "+str(untrusted)+"\ninclude-system-site-packages = false\n").encode("utf-8"))
        expect_denial("untrusted Python base installation")
        venv_cfg.unlink();protected_object(venv_cfg,venv_content,allow_file_write=True)
        expect_denial("untrusted service path")
        venv_cfg.unlink();protected_object(venv_cfg,venv_content)
        pth=venv/"Lib"/"site-packages"/"unsafe.pth"
        protected_object(pth,(str(staged)+"\n").encode("utf-8"))
        expect_denial(".pth paths must stay inside")
        pth.unlink()
        protected_object(pth,b"import ulr_fixture\n")
        expect_denial("executable .pth startup hooks")
        pth.unlink()
        start_python();stop_python()
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        update["process"]=[p for p in update["process"] if p["id"] not in ("protected-python","protected-python-check")]
        api("/api/settings","PUT",update)
        print("ULR protected Python: real venv/base tree, isolated startup, trusted site package, changed base/config/.pth denied, recovery passed",flush=True)
        # Direct Windows PowerShell 5.1 and PowerShell 7 on the real
        # LocalService identity. Native MI observation is covered above.
        ps51_probe=staged/"ps51-native.ps1"
        protected_object(ps51_probe,b"Write-Output 'ULR_PROTECTED_PS51_OK'\r\nexit 0\r\n")
        ps7_probe=staged/"ps7-native.ps1"
        protected_object(ps7_probe,("""$roots = @($env:PSModulePath -split ';' | Where-Object { $_ } | ForEach-Object {
  [ordered]@{ exists=[IO.Directory]::Exists($_); inEngine=$_.StartsWith($PSHOME,[StringComparison]::OrdinalIgnoreCase);
  inProgramFiles=$_.StartsWith($env:ProgramFiles,[StringComparison]::OrdinalIgnoreCase) }
})
Write-Output ('ULR_PS7_STARTUP ' + ($roots | ConvertTo-Json -Compress))
Write-Output 'ULR_PROTECTED_PS7_OK'
exit 0
""").encode("ascii"))
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        # Reproduce the original issue with the actual runner distribution;
        # report keys, not configuration values. Do not edit the installed PS7.
        ps7_runtime=Path(os.environ["ProgramFiles"])/"PowerShell"/"7"/"pwsh.exe"
        ps7_configuration=ps7_runtime.parent/"powershell.config.json"
        if ps7_configuration.exists():
            print("ULR installed PowerShell 7 startup keys:",
                  sorted(json.loads(ps7_configuration.read_text(encoding="utf-8-sig")).keys()),flush=True)
        # Discriminating negative admission fixtures. No copied interpreter is
        # ever executed: actual positive execution uses the installed engine.
        rejected_runtime=staged/"rejected-pwsh"
        protected_object(rejected_runtime)
        protected_object(rejected_runtime/"Modules")
        protected_object(rejected_runtime/"pwsh.exe",ps7_runtime.read_bytes())
        rejected_config=rejected_runtime/"powershell.config.json"
        for config_bytes,untrusted,marker in [
                (json.dumps({"PSModulePath":str(staged/"untrusted-python")}).encode("utf-8"),False,"PSModulePath overrides"),
                (b'{"Microsoft.PowerShell:ExecutionPolicy":"RemoteSigned"}',True,"untrusted service path")]:
            protected_object(rejected_config,config_bytes,allow_file_write=untrusted)
            settings=api("/api/settings")
            update={k:settings[k] for k in ("instance","revision","port","debug","process")}
            update["process"].append(dict(id="rejected-ps7",name="Rejected PS7 runtime",program=str(ps7_probe),
                runtime=str(rejected_runtime/"pwsh.exe"),cwd=str(staged),args=[],autostart=False,autorestart=False))
            try:
                api("/api/settings","PUT",update)
            except urllib.error.HTTPError as error:
                detail=error.read(8192).decode("utf-8",errors="replace")
                check(error.code==400 and marker in detail,f"unexpected PS7 startup rejection: {detail}")
                print("ULR PowerShell startup denied as expected:",detail,flush=True)
            else:
                raise AssertionError("untrusted or unsupported PowerShell startup configuration accepted")
            check(all(p["id"]!="rejected-ps7" for p in api("/api/settings")["process"]),
                  "rejected runtime was persisted")
            rejected_config.unlink()
        script_admission_errors=[]
        admitted=[]
        for id,target,runtime,marker in [
                ("service-ps51",ps51_probe,system/"WindowsPowerShell"/"v1.0"/"powershell.exe",b"ULR_PROTECTED_PS51_OK"),
                ("service-ps7",ps7_probe,Path(os.environ["ProgramFiles"])/"PowerShell"/"7"/"pwsh.exe",b"ULR_PROTECTED_PS7_OK")]:
            # Isolate each engine's admission result so the first rejection
            # cannot obscure the other engine's contract. Never launch a
            # rejected script or accept the rejection as a passing test.
            settings=api("/api/settings")
            update={k:settings[k] for k in ("instance","revision","port","debug","process")}
            update["process"].append(dict(id=id,name=id,program=str(target),runtime=str(runtime),
                cwd=str(staged),args=[],autostart=False,autorestart=False))
            try:
                api("/api/settings","PUT",update)
            except urllib.error.HTTPError as error:
                detail=error.read(8192).decode("utf-8",errors="replace")
                message=f"{id}: HTTP {error.code}: {detail}"
                print("ULR protected PowerShell admission rejection:",message,flush=True)
                script_admission_errors.append(message)
                continue
            print("ULR protected PowerShell admission accepted:",id,str(runtime),flush=True)
            admitted.append((id,marker))
        for id,marker in admitted:
            api("/api/processes/"+id+"/start","POST")
            item=wait(lambda:next((p for p in api("/api/processes") if p["id"]==id
                and p["phase"] in ("failed","exited") and p["editable"]),None))
            with urllib.request.urlopen(urllib.request.Request(
                    f"http://127.0.0.1:{fixed_port}/api/processes/{id}/console/download"),timeout=4) as response:
                transcript=response.read()
            print("ULR protected PowerShell experiment:",id,repr(transcript[:8192]),flush=True)
            check(item["last_exit"]==0 and marker in transcript,"protected PowerShell fixture failed: "+str(item))
        settings=api("/api/settings")
        update={k:settings[k] for k in ("instance","revision","port","debug","process")}
        update["process"]=[p for p in update["process"] if p["id"] not in ("service-ps51","service-ps7")]
        api("/api/settings","PUT",update)
        check(not script_admission_errors,"; ".join(script_admission_errors))
        # The service integrity gate is independent of workload admission:
        # grant an unauthorized principal access to the private config and
        # require actual SCM startup to fail, not merely reject a workload.
        command("sc.exe","stop","ProcessMonitor");wait(lambda:service_state()==1)
        ended(before_remove)
        command("icacls",str(actual_config),"/grant","*S-1-5-32-545:(R)")
        try:
            raw("sc.exe","start","ProcessMonitor")
            wait(lambda:service_state()==1)
            try:
                with socket.create_connection(("127.0.0.1",fixed_port),timeout=1):
                    raise AssertionError("untrusted supervisor configuration exposed a listener")
            except OSError:pass
        finally:
            command("icacls",str(actual_config),"/remove:g","*S-1-5-32-545")
        command(str(image),"uninstall-service");installed=False
        check(actual_config.is_file(),"uninstall removed service data")
        check(raw("sc.exe","query","ProcessMonitor").returncode==1060,"own service not removed")
        print("Protected LocalService provisioning, image identity, SCM and ACL checks, workload denial, persistence and data retention passed")
    finally:
        if installed:raw(image,"uninstall-service")
        if unrelated:raw("sc.exe","delete","ProcessMonitor")
        for handle in child_handles:kernel.CloseHandle(handle)
        # Only the disposable fixture and newly created product-owned root.
        if product.exists():shutil.rmtree(product)
        shutil.rmtree(staged)

def measure_idle(proc, exe, supervisor_pid):
    """Native process measurements, silent tray, no managed workload or browser."""
    import hashlib
    class Counters(ctypes.Structure):
        _fields_=[("cb",wintypes.DWORD),("PageFaultCount",wintypes.DWORD)]+[
            (field,ctypes.c_size_t) for field in ("PeakWorkingSetSize","WorkingSetSize",
            "QuotaPeakPagedPoolUsage","QuotaPagedPoolUsage","QuotaPeakNonPagedPoolUsage",
            "QuotaNonPagedPoolUsage","PagefileUsage","PeakPagefileUsage","PrivateUsage")]
    query=kernel.K32GetProcessMemoryInfo
    query.argtypes=[wintypes.HANDLE,ctypes.POINTER(Counters),wintypes.DWORD]
    query.restype=wintypes.BOOL
    times=kernel.GetProcessTimes
    times.argtypes=[wintypes.HANDLE]+[ctypes.POINTER(wintypes.FILETIME)]*4
    times.restype=wintypes.BOOL
    handles = []
    for pid in (proc.pid, supervisor_pid):
        handle=kernel.OpenProcess(0x1000|0x0010,False,pid)
        if not handle:
            for opened in handles: kernel.CloseHandle(opened)
            raise ctypes.WinError(ctypes.get_last_error())
        handles.append(handle)
    def sample():
        check(proc.poll() is None and alive(supervisor_pid),"idle monitor exited")
        total = dict(working_set_bytes=0,private_bytes=0,cpu_seconds=0)
        for handle in handles:
            c=Counters();c.cb=ctypes.sizeof(c)
            if not query(handle,ctypes.byref(c),c.cb):raise ctypes.WinError(ctypes.get_last_error())
            values=[wintypes.FILETIME() for _ in range(4)]
            if not times(handle,*(ctypes.byref(v) for v in values)):raise ctypes.WinError(ctypes.get_last_error())
            total["working_set_bytes"] += c.WorkingSetSize
            total["private_bytes"] += c.PrivateUsage
            total["cpu_seconds"] += sum((v.dwHighDateTime<<32)|v.dwLowDateTime for v in values[2:])*1e-7
        return total
    try:
        time.sleep(5)
        start=time.monotonic();before=sample()
        # Meet the actual measured 60-second interval even if Windows wakes
        # a relative sleep just before its deadline. Do not relax the gate.
        deadline=start+60
        while (remaining:=deadline-time.monotonic())>0:
            time.sleep(remaining)
        after=sample();elapsed=time.monotonic()-start
        result=dict(mode="silent native tray and supervisor (aggregate), zero configured applications, no launched browser",
            warmup_seconds=5,elapsed_seconds=elapsed,logical_processors=os.cpu_count(),
            cpu_one_core_percent=100*(after["cpu_seconds"]-before["cpu_seconds"])/elapsed,
            before=before,after=after,sha256=hashlib.sha256(exe.read_bytes()).hexdigest())
        check(elapsed>=60 and result["cpu_one_core_percent"]>=0,f"invalid idle measurement: {result}")
        (Path("target")/"idle-footprint.json").write_text(json.dumps(result,indent=2),encoding="utf-8")
        print("Native idle footprint:",json.dumps(result))
    finally:
        for handle in handles: kernel.CloseHandle(handle)

def desktop_startup_smoke(exe):
    """Native registry state and stored command execution, not a real logon."""
    import shutil
    import winreg
    key_path = r"Software\Microsoft\Windows\CurrentVersion\Run"
    name = "ProcessMonitor"
    root = desktop_root()
    check(not root.exists(), "refusing to alter existing desktop data")
    def registered():
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key_path) as key:
                return winreg.QueryValueEx(key, name)
        except FileNotFoundError:
            return None
    check(registered() is None, "refusing to overwrite an existing Run registration")
    env = {**os.environ}
    env.pop("PM_NO_BROWSER", None)
    proc = None
    def endpoint():
        if proc.poll() is not None:
            raise AssertionError(f"silent login command exited: {proc.returncode}")
        text = (root / "monitor.lock").read_text(encoding="utf-8")
        if not text.endswith("\n") or len(text.splitlines()) != 3:
            return None
        url, pid, created = text.splitlines()
        check(int(pid) != proc.pid and int(created) > 0 and alive(int(pid)), "wrong published supervisor identity")
        if not tray_attached(root, proc.pid): return None
        config = tomllib.loads((root / "config.toml").read_text(encoding="utf-8"))
        base = url.split("#")[0].rstrip("/")
        check("token" not in config, "new configuration contains an access token")
        return base
    def api(base, path, method="GET", body=None):
        headers = {}
        if body is not None: headers["Content-Type"] = "application/json"
        request = urllib.request.Request(base + path, headers=headers, method=method,
            data=None if body is None else json.dumps(body).encode())
        with urllib.request.urlopen(request, timeout=4) as response:
            return json.load(response)
    try:
        # The real login mode is silent without the CI browser opt-out.
        proc = subprocess.Popen([str(exe), "--login"], env=env)
        base = wait(endpoint)
        def preferences():
            request=urllib.request.Request(base+"/api/desktop/preferences")
            with urllib.request.urlopen(request,timeout=4) as response:
                return tomllib.loads(response.read().decode("utf-8"))
        check(preferences()=={"open_dashboard_on_launch":False,"stop_managed_on_exit":False}, "unexpected desktop preferences")
        try:
            urllib.request.urlopen(urllib.request.Request(base+"/api/desktop/preferences",headers={"Origin":"http://example.org"}),timeout=4)
            raise AssertionError("desktop preferences accessible from a foreign website")
        except urllib.error.HTTPError as error:
            check(error.code==403,"cross-origin desktop preferences request was not rejected")
        get = lambda: api(base, "/api/startup")
        update = lambda on, dash: api(base, "/api/startup", "PUT",
            {"enabled": on, "open_dashboard": dash})
        check(get()["state"] == "disabled", "startup enabled by default")
        check(update(True, True)["open_dashboard"], "dashboard login registration failed")
        check(registered() == (f'"{exe}" --login-dashboard', winreg.REG_SZ), "wrong dashboard Run value")
        check(update(True, False)["state"] == "enabled", "silent login registration failed")
        command, kind = registered()
        check(kind == winreg.REG_SZ and command == f'"{exe}" --login', "wrong silent Run command")
        api(base, "/api/quit", "POST")
        check(proc.wait(timeout=15) == 0, "desktop shutdown failed")
        check((root / "monitor.lock").read_bytes() == b"", "orderly shutdown left a published endpoint")
        # Invoke exact stored registry command, not a reconstruction of arguments.
        proc = subprocess.Popen(command, env=env)
        base = wait(endpoint)
        check(get()["state"] == "enabled" and not get()["open_dashboard"], "stored command did not start silent desktop")
        check(update(False, False)["state"] == "disabled" and registered() is None, "disable did not remove Run value")
        check(update(False, False)["state"] == "disabled", "disable is not idempotent")
        check(api(base, "/api/settings")["process"]==[],"idle measurement must have no applications")
        supervisor_pid, supervisor_created = fixture_supervisor(root)
        # The 60-second idle footprint is release metadata, not a gate.
        if os.environ.get("EXPECTED_VERSION"): measure_idle(proc,exe,supervisor_pid)
        # Real two-process lifecycle: a Python root launches a child in the
        # managed Job Object and emits continuing ConPTY output while detached.
        workload = root / "lifecycle.py"
        child_file = root / "lifecycle-child.pid"
        detached_file = root / "lifecycle-detached"
        workload.write_text("import os, pathlib, subprocess, sys, time\n"
            "p = subprocess.Popen([str(pathlib.Path(os.environ['SystemRoot'])/'System32'/'PING.EXE'), '-t', '127.0.0.1'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n"
            "pathlib.Path(sys.argv[1]).write_text(str(p.pid), encoding='ascii')\n"
            "detached = pathlib.Path(sys.argv[2])\n"
            "while True:\n    print('LIFECYCLE_DETACHED' if detached.exists() else 'LIFECYCLE_ALIVE', flush=True)\n    time.sleep(0.25)\n", encoding="utf-8")
        def update_policy(stop, entries=None):
            settings=api(base, "/api/settings")
            payload={k:settings[k] for k in ("instance","revision","port","debug","terminal_retention_mib","open_dashboard_on_launch","process")}
            if entries is not None: payload["process"]=entries
            payload["stop_managed_on_exit"]=stop
            return api(base, "/api/settings","PUT",payload)
        settings=api(base, "/api/settings")
        check(settings["stop_managed_on_exit"] is False, "keep-running is not the default")
        entry=dict(id="lifecycle",name="Lifecycle fixture",program=sys.executable,cwd=str(root),args=[str(workload),str(child_file),str(detached_file)],autostart=False,autorestart=False)
        update_policy(False,[entry])
        api(base, "/api/processes/lifecycle/start","POST")
        def current():
            return next(e for e in api(base, "/api/processes") if e["id"]=="lifecycle")
        running=wait(lambda: (e if (e:=current())["phase"]=="running" and (e["active_processes"] or 0)>=2 else None))
        pid=running["root_pid"]
        child_pid=int(wait(lambda:child_file.read_text(encoding="ascii").strip()))
        check(alive(pid) and alive(child_pid),"fixture tree not running")
        def session():
            return next((r for r in api(base, "/api/console/sessions") if r["app_id"]=="lifecycle"),None)
        # Inventory exposes durable checkpoints (256 KiB), not the live
        # recorded length. Export the recorded bytes through the real API.
        def recorded():
            request=urllib.request.Request(base+"/api/processes/lifecycle/console/download")
            with urllib.request.urlopen(request,timeout=4) as response:
                return response.read()
        before=wait(session)
        initial=wait(lambda: (raw if b"LIFECYCLE_ALIVE" in (raw:=recorded()) else None))
        check(b"LIFECYCLE_DETACHED" not in initial,"unexpected detached marker before exit")
        check(api(base, "/api/quit?stop_managed_on_exit=false","POST") is True,"keep-running exit rejected")
        check(proc.wait(timeout=15)==0,"tray did not exit")
        check(alive(supervisor_pid) and alive(pid) and alive(child_pid),"keep-running exit killed owned processes")
        check(fixture_supervisor(root)==(supervisor_pid,supervisor_created),"supervisor was replaced")
        # Signal the fixture only after the tray has actually exited.
        # The new marker proves capture AND recording continued detached,
        # not merely that buffered pre-exit output eventually arrived.
        detached_file.touch()
        later=wait(lambda: (raw if b"LIFECYCLE_DETACHED" in (raw:=recorded()) else None))
        check(len(later)>len(initial) and later.startswith(initial),"detached recording lost its original prefix")
        check(session()["id"]==before["id"],"terminal session changed while tray was closed")
        # Hold the exact existing tray ownership lock while the supervisor
        # is still in confirmed detach, modelling the old tray's final
        # teardown window. Reopening must wait for ownership, not exit after
        # mistaking the old lock for an attached client.
        kernel.CreateFileW.argtypes=[wintypes.LPCWSTR,wintypes.DWORD,wintypes.DWORD,ctypes.c_void_p,wintypes.DWORD,wintypes.DWORD,wintypes.HANDLE]
        kernel.CreateFileW.restype=wintypes.HANDLE
        tray_lock=kernel.CreateFileW(str(root/"tray.lock"),0xC0000000,1,None,3,0x80,None)
        check(tray_lock and tray_lock!=ctypes.c_void_p(-1).value,"cannot hold existing tray lock for activation test")
        try:
            # Preserve the old published readiness as well as the lock.
            # The supervisor's real detach event is the differentiator.
            kernel.WriteFile.argtypes=[wintypes.HANDLE,ctypes.c_void_p,wintypes.DWORD,ctypes.POINTER(wintypes.DWORD),ctypes.c_void_p]
            kernel.WriteFile.restype=wintypes.BOOL
            old_record=f"{proc.pid}\n".encode("ascii")
            buffer=ctypes.create_string_buffer(old_record)
            written=wintypes.DWORD()
            check(kernel.WriteFile(tray_lock,buffer,len(old_record),ctypes.byref(written),None) and written.value==len(old_record),
                  "cannot reproduce departing tray's published record")
            proc=subprocess.Popen([str(exe),"--login"],env=env)
            try:
                code=proc.wait(timeout=1)
                raise AssertionError(f"activation exited during confirmed detach/held tray lock: {code}")
            except subprocess.TimeoutExpired:
                pass
            check(alive(supervisor_pid) and alive(pid) and alive(child_pid),"activation contention interrupted the workload")
        finally:
            kernel.CloseHandle(tray_lock)
        wait(endpoint)
        check(current()["root_pid"]==pid and fixture_supervisor(root)==(supervisor_pid,supervisor_created),"reattachment restarted a workload")
        # A forced tray-only exit is independent of the supervisor, too.
        proc.kill();proc.wait(timeout=10)
        check(alive(supervisor_pid) and alive(pid) and alive(child_pid),"forced tray exit killed a workload")
        proc=subprocess.Popen([str(exe),"--login"],env=env)
        wait(endpoint)
        check(current()["root_pid"]==pid and session()["id"]==before["id"],"reattach after forced exit changed generation")
        check(update_policy(True)["stop_managed_on_exit"] is True,"stop policy not persisted")
        check(preferences()["stop_managed_on_exit"] is True,"desktop preferences did not reflect committed policy")
        try:
            api(base, "/api/quit?stop_managed_on_exit=false","POST")
            raise AssertionError("stale confirmation changed lifecycle")
        except urllib.error.HTTPError as error:
            check(error.code==409,"stale confirmation did not fail closed")
        # Keep a real live console response open while shutdown is requested.
        # The accepted control reply must still be readable and the stream
        # must not hold the native owner alive indefinitely.
        request=urllib.request.Request(base+"/api/processes/lifecycle/console")
        with urllib.request.urlopen(request,timeout=4) as feed:
            terminal_data(feed,b"LIFECYCLE_DETACHED")
            check(api(base, "/api/quit?stop_managed_on_exit=true","POST") is True,"shutdown acknowledgement missing")
            feed.read()
        check(proc.wait(timeout=15)==0,"stop-on-exit tray did not exit")
        check(not alive(supervisor_pid) and not alive(pid) and not alive(child_pid),"stop-on-exit left an owned process")
        check((root / "monitor.lock").read_bytes()==b"","shutdown left endpoint published")
        check(tomllib.loads((root/"config.toml").read_text(encoding="utf-8"))["stop_managed_on_exit"] is True,"stop policy not saved to TOML")
        print("Desktop lifecycle: same supervisor, root/child and terminal session; capture while detached, forced tray exit, reattach and optional stop verified")
        print("Native HKCU Run registration, exact stored command launch and removal passed (not actual logon)")
    finally:
        if proc and proc.poll() is None:
            proc.kill(); proc.wait(timeout=10)
        cleanup_desktop_supervisor(root)
        value = registered()
        if value and value[0] in (f'"{exe}" --login', f'"{exe}" --login-dashboard'):
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key_path, 0, winreg.KEY_SET_VALUE) as key:
                winreg.DeleteValue(key, name)
        if root.exists(): shutil.rmtree(root)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("executable",type=Path); parser.add_argument("--service",action="store_true"); parser.add_argument("--desktop-startup",action="store_true")
    args=parser.parse_args()
    if args.desktop_startup: desktop_startup_smoke(args.executable.resolve())
    elif args.service: protected_service_smoke(args.executable.resolve())
    else: smoke(args.executable.resolve())
