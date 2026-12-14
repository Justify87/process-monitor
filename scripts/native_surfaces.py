"""Native Windows product validation. Playwright owns the browser side of pickers."""
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import sys
import time
import threading
import urllib.error
import urllib.parse
import urllib.request
import tomllib

from smoke_test import desktop_root, fixture_supervisor, cleanup_desktop_supervisor, tray_attached
from native_desktop import (U, K, EVIDENCE, bind, require, window_identity,
                               find_window, visible, cli, browser_executable,
                               close_handle, session_id)

ENUMPROC = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)
enum_windows = bind(U, "EnumWindows", W.BOOL, ENUMPROC, W.LPARAM)
get_class = bind(U, "GetClassNameW", C.c_int, W.HWND, W.LPWSTR, C.c_int)
get_title = bind(U, "GetWindowTextW", C.c_int, W.HWND, W.LPWSTR, C.c_int)
post = bind(U, "PostMessageW", W.BOOL, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
open_process = bind(K, "OpenProcess", W.HANDLE, W.DWORD, W.BOOL, W.DWORD)
process_image = bind(K, "QueryFullProcessImageNameW", W.BOOL, W.HANDLE, W.DWORD,
                     W.LPWSTR, C.POINTER(W.DWORD))


def windows(pid=None):
    result = []
    @ENUMPROC
    def callback(hwnd, _):
        if visible(hwnd):
            identity = window_identity(hwnd)
            if identity and (pid is None or identity["pid"] == pid):
                cls, title = C.create_unicode_buffer(256), C.create_unicode_buffer(512)
                get_class(hwnd, cls, len(cls))
                get_title(hwnd, title, len(title))
                result.append({**identity, "class": cls.value, "title": title.value})
        return True
    require(enum_windows(callback, 0), "EnumWindows failed")
    return result


def until(function, description, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = function()
        if value is not None and value is not False:
            return value
        time.sleep(0.25)
    raise RuntimeError(description)


def capture(label, hwnd):
    image = EVIDENCE / (label + ".png")
    cli(label + "-capture", "ui", "screenshot", "-w", str(hwnd),
        "--output", str(image), "--json")
    require(image.is_file() and image.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"),
            "invalid native capture")


def search_button(hwnd, name, label):
    executable = shutil.which("winapp")
    p = subprocess.run([executable, "ui", "search", name, "-w", str(hwnd),
                        "--type", "Button", "--json"], capture_output=True,
                       encoding="utf-8", errors="replace", timeout=20)
    (EVIDENCE / (label + ".txt")).write_text(p.stdout + "\n" + p.stderr, encoding="utf-8")
    result = json.loads(p.stdout)
    count = result.get("matchCount")
    if p.returncode == 1 and count == 0:
        return None
    require(p.returncode == 0 and count == 1, f"button query failed or was ambiguous: {label}")
    match = result["matches"][0]
    return None if match.get("isOffscreen") else match


def current_tray(label, still_running):
    name = "Process Monitor"
    close_requested = False
    open_requested = False

    def locate():
        nonlocal close_requested, open_requested
        require(still_running(), "actual desktop owner exited")
        taskbar = find_window("Shell_TrayWnd", None)
        if not taskbar or not visible(taskbar):
            return None
        if search_button(taskbar, name, label + "-direct"):
            return taskbar
        toggle = search_button(taskbar, "Show Hidden Icons", label + "-overflow-button")
        shell_pid = window_identity(taskbar)["pid"]
        for item in windows(shell_pid):
            if "overflow" in item["class"].lower():
                if search_button(item["hwnd"], name, label + "-overflow-search"):
                    return item["hwnd"]
        if not toggle:
            return None

        # Explorer's overflow label and UIA contents can disagree after a
        # browser/menu interaction. If already reported open but empty, close
        # it once, observe the closed state, then open it once. Never toggle
        # blindly or repeatedly while a shell transition is pending.
        if toggle["name"].endswith("Hide"):
            if not close_requested and not open_requested:
                cli(label + "-overflow-close", "ui", "click", toggle["selector"],
                    "-w", str(taskbar), "--json")
                close_requested = True
        elif not open_requested:
            cli(label + "-overflow-open", "ui", "click", toggle["selector"],
                "-w", str(taskbar), "--json")
            open_requested = True
        return None

    # Re-observe both actual surfaces and the current toggle on every sample.
    # A missing real icon still fails within the original timeout.
    return until(locate, "actual product tray icon not found after observing taskbar and overflow")


def restart_explorer():
    # A real shell restart is destructive to a desktop session. Only the
    # disposable standard GitHub-hosted CI VM is authorized for this test.
    require(os.environ.get("GITHUB_ACTIONS") == "true" and
            os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted",
            "Explorer restart is restricted to the disposable hosted CI runner")
    taskbar = find_window("Shell_TrayWnd", None)
    identity = window_identity(taskbar)
    pid = identity["pid"]
    require(identity["session"] == session_id(os.getpid()) and image_name(pid) == "explorer.exe",
            "taskbar does not belong to current interactive Explorer")
    handle = open_process(0x100001, False, pid)  # SYNCHRONIZE | PROCESS_TERMINATE
    require(handle, "open current Explorer")
    wait = bind(K, "WaitForSingleObject", W.DWORD, W.HANDLE, W.DWORD)
    terminate = bind(K, "TerminateProcess", W.BOOL, W.HANDLE, W.UINT)
    try:
        require(window_identity(taskbar) == identity, "Explorer identity changed before restart")
        require(terminate(handle, 0), "terminate current Explorer")
        require(wait(handle, 10000) == 0, "old Explorer did not terminate")
    finally:
        close_handle(handle)
    def replacement():
        hwnd = find_window("Shell_TrayWnd", None)
        if not hwnd or not visible(hwnd):
            return None
        new = window_identity(hwnd)
        if new["pid"] != pid and new["session"] == identity["session"] and image_name(new["pid"]) == "explorer.exe":
            return new
        return None
    # Explorer usually restarts itself. If no replacement appears, launch
    # the inbox Explorer once in this same interactive session.
    try:
        new = until(replacement, "Explorer did not automatically restart", 8)
    except RuntimeError:
        subprocess.Popen([str(Path(os.environ["WINDIR"]) / "explorer.exe")])
        new = until(replacement, "replacement Explorer taskbar unavailable", 20)
    (EVIDENCE/"explorer-restart.json").write_text(json.dumps({"before":identity,"after":new},indent=2),encoding="utf-8")
    print("Real Explorer restart verified with different shell PID", flush=True)


def tray_action(process_pid, still_running, label, action):
    name = "Process Monitor"
    target = current_tray(label, still_running)
    capture(label+"-surface", target)
    cli(label + "-open", "ui", "click", name, "-w", str(target),
        "--type", "Button", "--right", "--json")
    def menu_window():
        found = [w for w in windows(process_pid) if w["class"] == "#32768"]
        require(len(found) <= 1, "ambiguous product tray menu")
        return found[0]["hwnd"] if found else None
    hwnd = until(menu_window, "actual product tray context menu missing")
    raw = cli(label + "-inspect", "ui", "inspect", "-w", str(hwnd), "--json")
    for item in ("Open dashboard", "Settings", "Diagnostics", "Exit Process Monitor"):
        require(item in raw, "missing product tray action: " + item)
    capture(label, hwnd)
    cli(label + "-action", "ui", "invoke", action, "-w", str(hwnd), "--json")
    until(lambda: not visible(hwnd), "native tray menu did not dismiss")


def product_tray_exit(process_pid, browser_window, close_control, still_running, wait_exit, observe_browser):
    name = "Process Monitor"
    def menu(label, action):
        tray_action(process_pid, still_running, label, action)
    def confirm():
        hwnd = find_window("#32770", "Process Monitor")
        if hwnd and visible(hwnd) and window_identity(hwnd)["pid"] == process_pid:
            return hwnd
        return None
    def close_browser(window, control):
        require(window_identity(window["hwnd"]) == {k: window[k] for k in ("hwnd", "pid", "session")},
                "browser window identity changed")
        cli("product-browser-close-"+str(window["hwnd"]), "ui", "click", control,
            "-w", str(window["hwnd"]), "--type", "Button", "--json")
        until(lambda: not visible(window["hwnd"]), "actual browser window did not close")
        require(still_running(), "closing browser stopped the desktop owner")
    menu("product-tray-menu","Exit Process Monitor")
    dialog = until(confirm, "actual exit confirmation not shown")
    capture("product-tray-confirm", dialog)
    cli("product-tray-cancel", "ui", "click", "No", "-w", str(dialog), "--type", "Button", "--json")
    until(lambda: not visible(dialog), "native exit cancellation did not dismiss confirmation")
    require(still_running(), "cancelled native exit stopped monitor")
    close_browser(browser_window,close_control)
    target=current_tray("product-tray-keyboard",still_running)
    # UIA focuses the actual button; SendInput delivers genuine Enter.
    cli("product-tray-keyboard-enter","ui","send-keys","enter","--target",name,
        "-w",str(target),"--via","send-input","--json")
    opened,control=observe_browser("")
    close_browser(opened,control)
    print("Actual native keyboard activation verified",flush=True)
    restart_explorer()
    require(still_running(), "Explorer restart stopped monitor")
    # Prove the replacement shell can interact with the real re-registered
    # icon, not merely that the new Explorer process exists.
    for view,action in (("settings","Settings"),("diagnostics","Diagnostics")):
        menu("product-tray-"+view,action)
        opened,control=observe_browser(view)
        close_browser(opened,control)
        print("Re-registered native tray opened",view,flush=True)
    menu("product-tray-menu-confirm","Exit Process Monitor")
    dialog=until(confirm,"actual exit confirmation not shown")
    cli("product-tray-accept","ui","click","Yes","-w",str(dialog),"--type","Button","--json")
    require(wait_exit(),"actual product did not complete native exit")
    print("Actual product tray menu and confirmed exit verified",flush=True)



# Retain a real process handle so PID reuse cannot turn a vanished window into
# a false success. Verify direct child relationship and same binary, not just
# a globally matching native window title.
class ProcessEntry(C.Structure):
    _fields_ = [("dwSize",W.DWORD),("cntUsage",W.DWORD),("th32ProcessID",W.DWORD),
                ("th32DefaultHeapID",C.c_size_t),("th32ModuleID",W.DWORD),
                ("cntThreads",W.DWORD),("th32ParentProcessID",W.DWORD),
                ("pcPriClassBase",W.LONG),("dwFlags",W.DWORD),("szExeFile",W.WCHAR*260)]

def child_parent(pid):
    snapshot=bind(K,"CreateToolhelp32Snapshot",W.HANDLE,W.DWORD,W.DWORD)(2,0)
    require(snapshot and snapshot!=C.c_void_p(-1).value,"process snapshot unavailable")
    try:
        first=bind(K,"Process32FirstW",W.BOOL,W.HANDLE,C.POINTER(ProcessEntry))
        next_entry=bind(K,"Process32NextW",W.BOOL,W.HANDLE,C.POINTER(ProcessEntry))
        entry=ProcessEntry()
        entry.dwSize=C.sizeof(entry)
        more=first(snapshot,C.byref(entry))
        while more:
            if entry.th32ProcessID==pid:
                return entry.th32ParentProcessID
            more=next_entry(snapshot,C.byref(entry))
        raise RuntimeError("picker PID missing from process snapshot")
    finally:
        close_handle(snapshot)

def retained_picker(hwnd, supervisor_pid):
    identity=window_identity(hwnd)
    pid=identity["pid"]
    require(pid!=supervisor_pid and child_parent(pid)==supervisor_pid,
            "native picker is not a distinct direct supervisor child")
    require(identity["session"]==session_id(supervisor_pid),"picker is not in supervisor session")
    handle=open_process(0x00100000|0x1000|0x0400|1|0x0010,False,pid)
    require(handle,"cannot retain actual picker process handle")
    try:
        size=W.DWORD(32768)
        path=C.create_unicode_buffer(size.value)
        require(process_image(handle,0,path,C.byref(size)),"picker image unavailable")
        require(Path(path.value)==image_path(supervisor_pid),"picker is not the same product executable")
        require(wait_process(handle,0)==258,"picker process exited before observation")
        return handle
    except BaseException:
        close_handle(handle)
        raise

wait_process=bind(K,"WaitForSingleObject",W.DWORD,W.HANDLE,W.DWORD)

class MemoryCounters(C.Structure):
    _fields_=[("cb",W.DWORD),("PageFaultCount",W.DWORD)]+[
        (field,C.c_size_t) for field in ("PeakWorkingSetSize","WorkingSetSize",
        "QuotaPeakPagedPoolUsage","QuotaPagedPoolUsage","QuotaPeakNonPagedPoolUsage",
        "QuotaNonPagedPoolUsage","PagefileUsage","PeakPagefileUsage")]

def process_resources(handle):
    counts=MemoryCounters()
    counts.cb=C.sizeof(counts)
    query=bind(K,"K32GetProcessMemoryInfo",W.BOOL,W.HANDLE,C.POINTER(MemoryCounters),W.DWORD)
    handles=W.DWORD()
    count=bind(K,"GetProcessHandleCount",W.BOOL,W.HANDLE,C.POINTER(W.DWORD))
    require(query(handle,C.byref(counts),counts.cb) and count(handle,C.byref(handles)),
            "picker resource measurement unavailable")
    return {"working_set_bytes":counts.WorkingSetSize,"handle_count":handles.value}

def recovery_case(exe):
    root=desktop_root()
    require(not root.exists(),"refusing to alter existing desktop data")
    root.mkdir()
    config=root/"config.toml"
    original=b"# deliberately invalid synthetic configuration\nport = 'broken'\n"
    config.write_bytes(original)
    env={**os.environ,"PM_NO_BROWSER":"1"}
    process=None
    title="Process Monitor — configuration recovery"
    def dialog(label,prompt=title):
        def find():
            code=process.poll()
            require(code is None, f"recovery process exited before {prompt!r}: code={code}, original_preserved={config.read_bytes()==original}, backups={len(list(root.glob('config.invalid-*.toml')))}")
            # Match the actual fixture PID and dialog class/title, not the
            # first globally matching window from a previous shell case.
            dialogs=[item["hwnd"] for item in windows(process.pid) if item["class"]=="#32770" and item["title"]==prompt]
            require(len(dialogs)<=1,"ambiguous native recovery dialog")
            return dialogs[0] if dialogs else None
        hwnd=until(find,"native recovery dialog missing")
        capture(label,hwnd)
        return hwnd
    def choose(label,hwnd,button):
        # The actual recovery error dialog was captured with a visible OK
        # button, yet GetDlgItem(IDOK) returned no matching child. Use the
        # same UI Automation contract as the tray tests, not an assumed
        # numeric Win32 resource ID. Resolve the visible unique button inside
        # the verified fixture dialog, then click that exact selector.
        def resolve():
            require(process.poll() is None and visible(hwnd)
                    and window_identity(hwnd)["pid"]==process.pid,
                    f"recovery dialog disappeared before {label}")
            match=search_button(hwnd,button,label+"-button")
            if match is None: return None
            require(match.get("name")==button and match.get("selector"),
                    f"unexpected native button for {label}")
            return match
        match=until(resolve,f"actual native {button} button not found for {label}")
        require(visible(hwnd) and window_identity(hwnd)["pid"]==process.pid,
                f"recovery dialog identity changed before {label}")
        cli(label,"ui","click",match["selector"],"-w",str(hwnd),"--json")
        until(lambda:not visible(hwnd),"recovery dialog did not dismiss")
    def launch():
        return subprocess.Popen([str(exe),"--login"],env=env)
    try:
        process=launch()
        choose("recovery-cancel",dialog("recovery-original"),"Cancel")
        require(process.wait(timeout=15)==0 and config.read_bytes()==original and not list(root.glob("config.invalid-*.toml")),
                "cancelled recovery changed configuration")
        # A handle that denies DELETE prevents atomic replacement while still
        # permitting read and backup. A failure must retain original and backup.
        create_file=bind(K,"CreateFileW",W.HANDLE,W.LPCWSTR,W.DWORD,W.DWORD,C.c_void_p,W.DWORD,W.DWORD,W.HANDLE)
        blocked=create_file(str(config),0x80000000,3,None,3,0x80,None)
        require(blocked and blocked!=C.c_void_p(-1).value,"open config replacement blocker")
        try:
            process=launch()
            choose("recovery-blocked-reset",dialog("recovery-blocked"),"Yes")
            error=dialog("recovery-replacement-error","Process Monitor")
            # Verify the actual diagnostic as well as the window identity
            # and the original/backup bytes. This is not a generic OK click.
            raw=cli("recovery-replacement-error-inspect","ui","inspect","-w",str(error),"--json")
            elements=list(flatten([e for w in json.loads(raw)["windows"] for e in w["elements"]]))
            message=" ".join(e.get("name","") for e in elements).lower()
            require("create replacement configuration" in message and "backup retained" in message,
                    "native recovery error did not describe the failed replacement and retained backup")
            choose("recovery-error-dismiss",error,"OK")
            require(process.wait(timeout=15)!=0,"blocked replacement falsely succeeded")
            require(config.read_bytes()==original,"blocked replacement changed original")
            backups=list(root.glob("config.invalid-*.toml"))
            require(len(backups)==1 and backups[0].read_bytes()==original,"exact backup missing after failed replacement")
        finally:
            close_handle(blocked)
        process=launch()
        choose("recovery-confirm-reset",dialog("recovery-confirm"),"Yes")
        def ready():
            require(process.poll() is None,"reset monitor exited")
            lock=root/"monitor.lock"
            if not lock.is_file():return None
            record=lock.read_text(encoding="utf-8").splitlines()
            if len(record)!=3 or int(record[1])==process.pid or not tray_attached(root,process.pid):return None
            return record[0].split("#")[0].rstrip("/")
        endpoint=until(ready,"recovered monitor endpoint unavailable")
        current=tomllib.loads(config.read_text(encoding="utf-8"))
        require(current["port"]==0 and len(current["token"])==64 and not current.get("process"),
                "recovery did not create clean configuration")
        backups=list(root.glob("config.invalid-*.toml"))
        require(len(backups)==2 and all(b.read_bytes()==original for b in backups),"backup data changed")
        # A concurrent accepted web shutdown must also unwind an already
        # visible native confirmation; do not click Yes/No after requesting it.
        tray_action(process.pid,lambda:process.poll() is None,"shutdown-modal","Exit Process Monitor")
        modal=dialog("shutdown-modal-before","Process Monitor")
        req=urllib.request.Request(endpoint+"/api/quit",method="POST",
            headers={"Authorization":"Bearer "+current["token"]})
        with urllib.request.urlopen(req,timeout=4) as response:
            require(response.status==202,"recovered monitor rejected shutdown")
        require(process.wait(timeout=15)==0,"recovered monitor shutdown blocked by native modal")
        require(not visible(modal),"native confirmation survived owner exit")
        print("Actual native recovery and concurrent HTTP shutdown during native confirmation passed",flush=True)
        # Reuse the recovered desktop to prove isolated host lifetime without
        # a tray and independence from workload/terminal identities.
        process=launch()
        endpoint=until(ready,"second recovered desktop unavailable")
        owner_identity=fixture_supervisor(root)
        owner_pid=owner_identity[0]
        supervisor_handle=open_process(0x00100000 | 0x1000 | 0x0400 | 1 | 0x0010,False,owner_pid)
        require(supervisor_handle,"cannot observe detached supervisor shutdown")
        wait_owner=bind(K,"WaitForSingleObject",W.DWORD,W.HANDLE,W.DWORD)
        owner_exit_code=bind(K,"GetExitCodeProcess",W.BOOL,W.HANDLE,C.POINTER(W.DWORD))
        terminate_owner=bind(K,"TerminateProcess",W.BOOL,W.HANDLE,W.UINT)
        picker_thread=None
        picker_handle=None
        suspended_thread=None
        try:
            def api(path,method="GET",body=None,timeout=4):
                headers={"Authorization":"Bearer "+current["token"]}
                if body is not None: headers["Content-Type"]="application/json"
                req=urllib.request.Request(endpoint+path,method=method,headers=headers,
                    data=None if body is None else json.dumps(body).encode())
                with urllib.request.urlopen(req,timeout=timeout) as response:
                    return json.load(response)
            settings=api("/api/settings")
            payload={k:settings[k] for k in ("instance","revision","port","debug","terminal_retention_mib","open_dashboard_on_launch","stop_managed_on_exit","process")}
            ping=Path(os.environ["SystemRoot"])/"System32"/"PING.EXE"
            payload["process"]=[dict(id="native-detach",name="Native detached fixture",program=str(ping),
                cwd=str(ping.parent),args=["-t","127.0.0.1"],autostart=False,autorestart=False)]
            require(api("/api/settings","PUT",payload)["stop_managed_on_exit"] is False,"wrong detached fixture policy")
            api("/api/processes/native-detach/start","POST")
            def running():
                row=next(e for e in api("/api/processes") if e["id"]=="native-detach")
                return row if row["phase"]=="running" and row["root_pid"] else None
            workload=until(running,"native detached fixture did not start")
            def terminal_identity():
                return next((row["id"] for row in api("/api/console/sessions")
                             if row["app_id"]=="native-detach"),None)
            terminal=until(terminal_identity,"native detached fixture has no terminal session")
            require(api("/api/quit?stop_managed_on_exit=false","POST") is True,"detach rejected")
            require(process.wait(timeout=15)==0 and wait_owner(supervisor_handle,0)==258,"detached supervisor not running")
            require(running()["root_pid"]==workload["root_pid"],"detach replaced native workload")
            baseline=process_resources(supervisor_handle)
            saved=config.read_bytes()
            def start_picker(wait_for_admission=False):
                result=[]
                def picker_request():
                    deadline=time.monotonic()+5
                    while True:
                        try: result.append(("reply",api("/api/picker/file","POST",timeout=20)))
                        except urllib.error.HTTPError as error:
                            # Admission remains held until cancelled host cleanup.
                            if wait_for_admission and error.code==409 and time.monotonic()<deadline:
                                time.sleep(.05)
                                continue
                            result.append(("status",error.code))
                        except OSError as error: result.append(("transport",type(error).__name__))
                        return
                worker=threading.Thread(target=picker_request,daemon=True)
                worker.start()
                return worker,result
            def picker_window():
                hwnd=find_window("#32770","Process Monitor - select application")
                return hwnd if hwnd and visible(hwnd) else None

            # A real host loss is not a user cancellation, and admission
            # remains held until the child/pipe cleanup is complete.
            picker_thread,outcome=start_picker()
            picker=until(picker_window,"detached supervisor did not show actual native picker")
            picker_handle=retained_picker(picker,owner_pid)
            active=process_resources(picker_handle)
            process=launch()
            require(until(ready,"tray did not reattach with an open picker")==endpoint
                    and fixture_supervisor(root)==owner_identity,"reattachment replaced the supervisor")
            require(wait_owner(picker_handle,0)==258 and visible(picker)
                    and running()["root_pid"]==workload["root_pid"]
                    and terminal_identity()==terminal,"reattachment replaced picker, workload or terminal")
            # Actual concurrently living same-image tray, supervisor and picker
            # must not be offered as external workload learning candidates.
            # A positive owned-workload assertion prevents an empty-list pass.
            internal_pids={owner_pid,process.pid,window_identity(picker)["pid"]}
            candidates=api("/api/processes/native-detach/detection-candidates",timeout=8)
            require(any(c["pid"]==workload["root_pid"] and c["managed"] for c in candidates),
                    "owned workload missing from detection candidates")
            require(not any(c["pid"] in internal_pids for c in candidates),
                    "internal monitor role leaked into detection candidates")
            print("AIIP: live tray, supervisor and picker excluded from workload candidates",flush=True)
            require(api("/api/quit?stop_managed_on_exit=false","POST") is True,"second detach rejected")
            require(process.wait(timeout=15)==0 and wait_owner(picker_handle,0)==258,
                    "detaching the replacement tray ended the picker")
            for path in ("/api/picker/folder","/api/service/start"):
                try:
                    api(path,"POST")
                    raise AssertionError("parallel native interaction was admitted")
                except urllib.error.HTTPError as error:
                    require(error.code==409,"parallel native operation did not report conflict")
            require(terminate_owner(picker_handle,7),"inject picker host loss")
            require(wait_owner(picker_handle,5000)==0,"crashed picker host did not exit")
            picker_thread.join(5)
            require(not picker_thread.is_alive() and outcome==[("status",502)],
                    f"host loss was not distinguished from user cancellation: {outcome}")
            close_handle(picker_handle)
            picker_handle=None
            require(running()["root_pid"]==workload["root_pid"] and terminal_identity()==terminal
                    and config.read_bytes()==saved,"picker host loss changed workload, terminal or configuration")

            # Abort a real HTTP/1 connection after native initialization.
            # An RST is observable by the server; do not simulate cancellation
            # by calling a private helper or clicking the dialog's Cancel.
            port=urllib.parse.urlsplit(endpoint).port
            with socket.create_connection(("127.0.0.1",port),timeout=4) as connection:
                request=(f"POST /api/picker/file HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                         f"Authorization: Bearer {current['token']}\r\nContent-Length: 0\r\n\r\n")
                connection.sendall(request.encode("ascii"))
                picker=until(picker_window,"aborted HTTP fixture did not open picker")
                picker_handle=retained_picker(picker,owner_pid)
                connection.setsockopt(socket.SOL_SOCKET,socket.SO_LINGER,struct.pack("HH",1,0))
            require(wait_owner(picker_handle,10000)==0,"observable HTTP disconnect left a picker process")
            close_handle(picker_handle)
            picker_handle=None
            require(running()["root_pid"]==workload["root_pid"] and terminal_identity()==terminal
                    and config.read_bytes()==saved,"picker request abort changed workload, terminal or configuration")

            # A third actual picker cannot depend on a cooperative COM
            # message loop: suspend the exact dialog-owning thread.
            picker_thread,outcome=start_picker(wait_for_admission=True)
            picker=until(picker_window,"replacement native picker unavailable")
            picker_handle=retained_picker(picker,owner_pid)
            capture("detached-supervisor-picker",picker)
            get_thread=bind(U,"GetWindowThreadProcessId",W.DWORD,W.HWND,C.POINTER(W.DWORD))
            dialog_pid=W.DWORD()
            tid=get_thread(picker,C.byref(dialog_pid))
            require(tid and dialog_pid.value==window_identity(picker)["pid"],"picker thread identity unavailable")
            suspended_thread=bind(K,"OpenThread",W.HANDLE,W.DWORD,W.BOOL,W.DWORD)(2,False,tid)
            require(suspended_thread,"cannot open picker dialog thread")
            suspend=bind(K,"SuspendThread",W.DWORD,W.HANDLE)
            require(suspend(suspended_thread)==0,"could not suspend actual picker dialog thread")
            require(running()["root_pid"]==workload["root_pid"] and terminal_identity()==terminal,
                    "blocked picker affected process or terminal management")
            after=process_resources(supervisor_handle)
            (EVIDENCE/"picker-resources.json").write_text(json.dumps({
                "supervisor_before":baseline,"picker_active":active,
                "supervisor_during_blocked_picker":after},indent=2),encoding="utf-8")
            # Stop the last application while the actual picker thread cannot
            # pump messages. Keep the original supervisor timeout.
            api("/api/processes/native-detach/stop","POST")
            require(wait_owner(supervisor_handle,15000)==0,"detached supervisor shutdown blocked by picker")
            code=W.DWORD()
            require(owner_exit_code(supervisor_handle,C.byref(code)) and code.value==0,"detached supervisor failed to exit cleanly")
            require(wait_owner(picker_handle,0)==0 and not visible(picker)
                    and (root/"monitor.lock").read_bytes()==b"","native picker process or endpoint survived shutdown")
            picker_thread.join(5)
            require(not picker_thread.is_alive() and outcome==[("status",503)],
                    f"picker request did not terminate with a defined shutdown response: {outcome}")
            print("Actual isolated host loss, HTTP cancellation and detached blocked-picker shutdown verified",flush=True)
        finally:
            if wait_owner(supervisor_handle,0)==258:
                require(terminate_owner(supervisor_handle,1),"cleanup of failed detached fixture failed")
                require(wait_owner(supervisor_handle,10000)==0,"failed detached fixture still running")
            close_handle(supervisor_handle)
            if suspended_thread: close_handle(suspended_thread)
            if picker_handle:
                require(wait_owner(picker_handle,5000)==0,"picker outlived supervisor cleanup")
                close_handle(picker_handle)
            if picker_thread is not None: picker_thread.join(5)
        # Both orderly attached shutdown and forced owner loss must close the job.
        for crash in (False,True):
            process=launch()
            endpoint=until(ready,"crash fixture endpoint unavailable")
            owner_pid,_=fixture_supervisor(root)
            supervisor_handle=open_process(0x00100000|0x1000|1,False,owner_pid)
            require(supervisor_handle,"crash fixture supervisor handle unavailable")
            picker_handle=None
            picker_thread=None
            try:
                picker_thread,outcome=start_picker()
                picker=until(picker_window,"crash fixture picker unavailable")
                picker_handle=retained_picker(picker,owner_pid)
                if crash:
                    require(terminate_owner(supervisor_handle,9),"inject supervisor crash")
                    require(wait_owner(supervisor_handle,5000)==0,"crashed supervisor still running")
                else:
                    require(api("/api/quit","POST") is True,"attached idle shutdown rejected")
                    require(wait_owner(supervisor_handle,15000)==0,"attached supervisor shutdown blocked by picker")
                    code=W.DWORD()
                    require(owner_exit_code(supervisor_handle,C.byref(code)) and code.value==0,
                            "attached supervisor failed clean shutdown")
                    require((root/"monitor.lock").read_bytes()==b"","attached supervisor endpoint survived")
                    require(process.wait(timeout=15)==0,"attached tray survived supervisor shutdown")
                require(wait_owner(picker_handle,5000)==0,"supervisor crash orphaned picker host")
                require(not visible(picker),"picker window survived supervisor crash")
                picker_thread.join(5)
                require(not picker_thread.is_alive() and (outcome and outcome[0][0]=="transport" if crash
                        else outcome==[("status",503)]),"unexpected picker response during supervisor exit")
                require(config.read_bytes()==saved,"supervisor crash changed saved configuration")
                print("Actual supervisor "+("crash" if crash else "attached shutdown")+" closed isolated picker job",flush=True)
            finally:
                if wait_owner(supervisor_handle,0)==258:
                    require(terminate_owner(supervisor_handle,1),"cleanup crash fixture supervisor")
                    require(wait_owner(supervisor_handle,5000)==0,"crash fixture supervisor survived cleanup")
                close_handle(supervisor_handle)
                if picker_handle:
                    require(wait_owner(picker_handle,5000)==0,"crash fixture orphaned picker")
                    close_handle(picker_handle)
                if picker_thread is not None: picker_thread.join(5)
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=10)
    finally:
        if process and process.poll() is None:
            process.kill();process.wait(timeout=10)
        cleanup_desktop_supervisor(root)
        # Extract only stage markers from synthetic fixture logs; do not
        # publish configuration, tokens, arbitrary paths or workload output.
        if (root/"monitor.log").is_file():
            lines=(root/"monitor.log").read_text(encoding="utf-8",errors="replace").splitlines()
            markers=("native picker host created","native picker host started","native picker host exited",
                     "native picker shutdown completed","workload shutdown completed",
                     "HTTP shutdown drain completed","supervisor shutdown stages completed",
                     "supervisor runtime exited","monitor stopping","native picker cleanup failed")
            (EVIDENCE/"picker-shutdown-stages.txt").write_text(
                "\n".join(line for line in lines if any(marker in line for marker in markers)),
                encoding="utf-8")
        shutil.rmtree(root)


def flatten(items):
    for item in items:
        yield item
        yield from flatten(item.get("children", []))


def choose_picker(pid, kind, selection=None):
    """Drive the actual IFileDialog opened by the running Rust product."""
    EVIDENCE.mkdir(exist_ok=True)
    label = f"product-picker-{kind}-{'select' if selection else 'cancel'}"
    title = "Process Monitor - select " + ("application" if kind == "file" else "working directory")
    def locate():
        hwnd = find_window("#32770", title)
        if hwnd and visible(hwnd):
            return hwnd
        return None
    hwnd = until(locate, "actual native picker not visible")
    handle=retained_picker(hwnd,pid)
    try:
        _choose_picker_window(hwnd,label,selection)
        require(wait_process(handle,5000)==0,"native picker host did not exit after selection/cancel")
    finally:
        close_handle(handle)
    print(label, "actual native interaction and host exit completed", flush=True)


def _choose_picker_window(hwnd,label,selection):
    target = ("-w", str(hwnd))
    raw = cli(label + "-inspect", "ui", "inspect", *target, "--depth", "12", "--json")
    capture(label, hwnd)
    if selection:
        elements = list(flatten([e for w in json.loads(raw)["windows"] for e in w["elements"]]))
        edits = [e for e in elements if e.get("type") == "Edit" and
                 e.get("isEnabled") and not e.get("isOffscreen") and
                 ("path:" in e.get("name", "").lower() or e.get("automationId") == "1001")]
        require(len(edits) == 1 and edits[0].get("selector"),
                "native picker path edit not uniquely resolved")
        cli(label + "-path", "ui", "set-value", edits[0]["selector"], str(selection), *target, "--json")
        cli(label + "-select", "ui", "click", "Select", *target, "--type", "Button", "--json")
    else:
        cli(label + "-cancel", "ui", "click", "Cancel", *target, "--type", "Button", "--json")
    until(lambda: not visible(hwnd), "native picker did not close")


class ShellExecuteInfo(C.Structure):
    _fields_ = [("cbSize", W.DWORD), ("fMask", W.ULONG), ("hwnd", W.HWND),
                ("lpVerb", W.LPCWSTR), ("lpFile", W.LPCWSTR), ("lpParameters", W.LPCWSTR),
                ("lpDirectory", W.LPCWSTR), ("nShow", C.c_int), ("hInstApp", W.HANDLE),
                ("lpIDList", C.c_void_p), ("lpClass", W.LPCWSTR), ("hkeyClass", W.HANDLE),
                ("dwHotKey", W.DWORD), ("hIcon", W.HANDLE), ("hProcess", W.HANDLE)]


def image_path(pid):
    handle = open_process(0x1000, False, pid)
    if not handle:
        return None
    try:
        size = W.DWORD(32768)
        path = C.create_unicode_buffer(size.value)
        if process_image(handle, 0, path, C.byref(size)):
            return Path(path.value)
        return None
    finally:
        close_handle(handle)


def image_name(pid):
    path = image_path(pid)
    return path.name.lower() if path else None


def service_consent(images, label, choice, credential_cancel=False):
    """Drive the real elevated helper's native confirmation/credential dialog.
    The Playwright caller owns the browser event and refreshed state.
    No password or credential value is inspected or recorded.
    """
    allowed = {str(p).casefold() for p in images}
    def locate(title, pid=None):
        def find():
            found = []
            for w in windows(pid):
                if w["title"] != title:
                    continue
                actual = image_path(w["pid"])
                if actual and str(actual).casefold() in allowed:
                    found.append(w)
            require(len(found) <= 1, "ambiguous product service dialog")
            return found[0] if found else None
        return until(find,"actual native service dialog missing: "+title)
    confirmation = locate("Process Monitor — Windows service")
    hwnd = confirmation["hwnd"]
    capture(label+"-confirm", hwnd)
    cli(label+"-decision","ui","click",choice,"-w",str(hwnd),"--type","Button","--json")
    until(lambda:not visible(hwnd),"native service consent did not dismiss")
    if credential_cancel:
        credentials = locate("Process Monitor — dedicated service account",confirmation["pid"])
        hwnd = credentials["hwnd"]
        capture(label+"-credentials",hwnd)
        cli(label+"-credential-cancel","ui","click","Cancel","-w",str(hwnd),"--type","Button","--json")
        until(lambda:not visible(hwnd),"native credential cancellation did not dismiss")


# Titles/selector diagnostics are useful, but never store raw URL, token or
# whole browser UI tree. The fragment may be visible during first navigation.
def redact(value):
    return re.sub(r"(?i)[0-9a-f]{64}", "[redacted]", str(value))[:200]

def chrome_elements(items):
    for item in items:
        if item.get("type") == "Document":
            continue
        yield item
        yield from chrome_elements(item.get("children", []))

def native_query(hwnd, *args):
    try:
        result = subprocess.run([shutil.which("winapp"), "ui", *args,
                                 "-w", str(hwnd), "--json"], capture_output=True,
                                encoding="utf-8", errors="replace", timeout=10)
        try:
            payload = json.loads(result.stdout)
        except ValueError:
            return None, {"exit": result.returncode, "json": False}
        return (payload if result.returncode == 0 else None,
                {"exit": result.returncode,
                 "error": redact(payload.get("errorCode", payload.get("code", "")))})
    except subprocess.TimeoutExpired:
        return None, {"timeout": True}


def browser_observer(expected_browser, port, before, observed, product_pid=None, summary=None):
    def observe(view=''):
        for window in windows():
            if window["pid"] == product_pid:
                if window["class"] == "#32770":
                    summary["product_modal"] = True
                continue
            if image_name(window["pid"]) != expected_browser:
                continue
            hwnd = window["hwnd"]
            if window["session"] != session_id(os.getpid()):
                continue
            record = {"hwnd": hwnd, "pid": window["pid"], "class": window["class"],
                      "title": redact(window["title"]), "new_window": before.get(hwnd) != window["pid"]}
            observed[str(hwnd)] = record
            # Accept reused browser windows too: the new unique loopback
            # origin and actual product title, not a new HWND, prove navigation.
            payload, status = native_query(hwnd, "inspect", "--depth", "12")
            record["inspect"] = status
            if not payload:
                continue
            elements = list(chrome_elements([e for w in payload.get("windows", [])
                                             for e in w.get("elements", [])]))
            # Record only native chrome labels for diagnosis, never UIA Values.
            record["chrome"] = [{"type": e.get("type"), "name": redact(e.get("name", "")),
                                 "id": redact(e.get("automationId", ""))}
                                for e in elements if e.get("type") in ("Edit", "Button", "Window")
                                and not e.get("isOffscreen")][:40]
            edits = [e for e in elements if e.get("type") == "Edit" and
                     not e.get("isOffscreen") and
                     (e.get("automationId", "").lower() == "addresseditbox" or
                      "address" in e.get("name", "").lower())]
            record["address_candidates"] = len(edits)
            for edit in edits:
                if not edit.get("selector"):
                    continue
                value, status = native_query(hwnd, "get-value", edit["selector"])
                record["address_query"] = status
                if not value:
                    continue
                raw = value.get("text", "").strip()
                try:
                    address = urllib.parse.urlsplit(raw if "://" in raw else "http://" + raw)
                    matched = (address.scheme == "http" and address.hostname == "127.0.0.1"
                               and address.port == port and address.path in ("", "/")
                               and address.query == ("view="+view if view else ""))
                except ValueError:
                    matched = False
                    address = None
                record["target_origin"] = matched
                record["fragment_absent"] = bool(address is not None and not address.fragment)
                if matched and not address.fragment and "Process Monitor" in window["title"]:
                    return window
        return None
    return observe


def startup_choice(pid, choice, label):
    def locate():
        found = [w for w in windows(pid) if w["title"] == "Process Monitor — choose startup mode"]
        require(len(found) <= 1, "ambiguous startup choice")
        return found[0] if found else None
    hwnd = until(locate, "native startup choice missing")["hwnd"]
    capture(label, hwnd)
    cli(label+"-decision", "ui", "click", choice, "-w", str(hwnd), "--type", "Button", "--json")
    until(lambda: not visible(hwnd), "native startup choice did not dismiss")


def service_portal_activation(image, port, env):
    """Observe actual default-browser navigation without exposing credentials."""
    before = {w["hwnd"]: w["pid"] for w in windows()}
    handler = browser_executable("http")
    require(handler and handler.is_file(), "missing HTTP browser executable")
    launch_env = dict(env)
    launch_env.pop("PM_NO_BROWSER", None)
    activation = subprocess.Popen([str(image)], env=launch_env)
    opened = None
    observed = {}
    summary = {"browser": handler.name.lower(), "endpoint_port": port}
    try:
        startup_choice(activation.pid, "Yes", "startup-service-portal")
        require(activation.wait(timeout=15) == 0, "service activation failed")
        observe = browser_observer(handler.name.lower(), port, before, observed, activation.pid, summary)
        opened = until(observe, "default browser did not open the actual service dashboard", 45)
        summary.update(navigation_verified=True, fragment_absent=True)
        print("Actual default-browser navigation to service dashboard verified", flush=True)
    finally:
        if activation.poll() is None:
            activation.kill()
            activation.wait(timeout=10)
        summary["observed_browser_windows"] = list(observed.values())
        (EVIDENCE/"service-portal-activation.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
        # Close only a newly opened, still identifiable browser window.
        if opened and before.get(opened["hwnd"]) != opened["pid"] and visible(opened["hwnd"]):
            if window_identity(opened["hwnd"]) == {k: opened[k] for k in ("hwnd", "pid", "session")}:
                post(opened["hwnd"], 0x0010, 0, 0)


# Observe SHOW events on a dedicated message-pump thread before launching the
# actual GUI executable. Console hosts can have a different PID from the EXE.
# The isolated desktop test has no configured workloads; never log window titles.
class StartupWindows:
    classes = {"consolewindowclass", "cascadia_hosting_window_class"}
    hosts = {"conhost.exe", "openconsole.exe", "windowsterminal.exe", "windowsterminalpreview.exe"}

    def __init__(self):
        self.events = []
        self.unresolved = 0
        self.ready = threading.Event()
        self.stop = threading.Event()
        self.error = None
        self.thread = threading.Thread(target=self.run, name="startup-window-observer")
        self.thread.start()
        if not self.ready.wait(5) or self.error:
            self.close()
            raise RuntimeError("could not establish startup window observer")

    def run(self):
        callback_type = C.WINFUNCTYPE(None, W.HANDLE, W.DWORD, W.HWND,
                                     W.LONG, W.LONG, W.DWORD, W.DWORD)
        set_hook = bind(U, "SetWinEventHook", W.HANDLE, W.DWORD, W.DWORD,
                        W.HMODULE, callback_type, W.DWORD, W.DWORD, W.DWORD)
        unhook = bind(U, "UnhookWinEvent", W.BOOL, W.HANDLE)
        peek = bind(U, "PeekMessageW", W.BOOL, C.POINTER(W.MSG), W.HWND,
                    W.UINT, W.UINT, W.UINT)
        dispatch = bind(U, "DispatchMessageW", W.LPARAM, C.POINTER(W.MSG))
        get_pid = bind(U, "GetWindowThreadProcessId", W.DWORD, W.HWND, C.POINTER(W.DWORD))
        ancestor = bind(U, "GetAncestor", W.HWND, W.HWND, W.UINT)
        @callback_type
        def shown(_hook, _event, hwnd, obj, child, _thread, stamp):
            if not hwnd or obj != 0 or child != 0:
                return
            top = ancestor(hwnd, 2)  # GA_ROOT
            if top and top != hwnd:
                return
            cls = C.create_unicode_buffer(256)
            pid = W.DWORD()
            if not top or not get_class(hwnd, cls, len(cls)) or not get_pid(hwnd, C.byref(pid)):
                # Out-of-context delivery can race window destruction. Retain
                # this limitation in the evidence instead of claiming detection.
                self.unresolved += 1
                return
            self.events.append({"hwnd": int(hwnd), "pid": pid.value,
                                "class": cls.value, "event_ms": stamp,
                                "image": image_name(pid.value)})
        hook = None
        try:
            hook = set_hook(0x8002, 0x8002, None, shown, 0, 0, 0)
            require(hook, "SetWinEventHook failed")
            self.ready.set()
            message = W.MSG()
            while True:
                while peek(C.byref(message), None, 0, 0, 1):
                    dispatch(C.byref(message))
                if self.stop.wait(.005):
                    break
            while peek(C.byref(message), None, 0, 0, 1):
                dispatch(C.byref(message))
        except Exception as error:
            self.error = error
        finally:
            if hook:
                unhook(hook)
            self.ready.set()

    def close(self):
        self.stop.set()
        self.thread.join(5)
        require(not self.thread.is_alive(), "startup observer did not stop")

    def consoles(self):
        return [e for e in self.events if e["class"].lower() in self.classes
                or e["image"] in self.hosts]

    def evidence(self):
        return {"windows": self.events, "unresolved_events": self.unresolved}

    def assert_quiet(self, pid=None):
        require(not self.error, "startup observer failed")
        # No other workload is launched during this isolated observation.
        # A foreign console is still an inconclusive test, not proof the
        # monitor created it. Evidence contains HWND, class, host PID/image.
        require(not self.consoles(), "unexpected console on isolated startup desktop; inspect event evidence")
        if pid is not None:
            require(not any(e["pid"] == pid for e in self.events),
                    "monitor showed a top-level window during startup")

def verify_startup_observer():
    # Both controls use the same short-lived ordinary console command. The
    # flags are test fixtures only; the monitor launcher is not modified.
    command = [str(Path(os.environ["SystemRoot"])/"System32"/"cmd.exe"),
               "/d", "/c", "ping -n 2 127.0.0.1 >nul"]
    for visible_console, flag in ((False, subprocess.CREATE_NO_WINDOW),
                                  (True, subprocess.CREATE_NEW_CONSOLE)):
        probe = StartupWindows()
        control = None
        try:
            control = subprocess.Popen(command, creationflags=flag)
            require(control.wait(timeout=10) == 0, "observer control failed")
            if visible_console:
                until(lambda: probe.consoles() or None, "observer missed positive console-window control", 5)
        finally:
            if control is not None and control.poll() is None:
                control.terminate()
                control.wait(timeout=10)
            probe.close()
            label = "positive" if visible_console else "negative"
            (EVIDENCE / ("startup-window-"+label+"-control.json")).write_text(
                json.dumps(probe.evidence(), indent=2), encoding="utf-8")
        require(not probe.error, "startup observer failed")
        if visible_console:
            require(probe.consoles(), "observer missed positive console-window control")
        else:
            probe.assert_quiet()

def shell_case(exe, saved_config=None, manual_open=False, mode=None):
    # Existing product already supplies shell launch. Do not substitute a fixture.
    root = desktop_root()
    require(not root.exists(), "refusing to alter a pre-existing default monitor directory")
    require(os.environ.get("PM_NO_BROWSER") != "1", "headless opt-out unexpectedly set")
    browser = browser_executable("http")
    require(browser and browser.is_file(), "missing HTTP browser executable")
    expected_browser = browser.name.lower()
    before = {w["hwnd"]: w["pid"] for w in windows()}
    # No browser priming or policy modification: test the actual cold product launch.
    shell = C.WinDLL("shell32", use_last_error=True)
    execute = bind(shell, "ShellExecuteExW", W.BOOL, C.POINTER(ShellExecuteInfo))
    wait = bind(K, "WaitForSingleObject", W.DWORD, W.HANDLE, W.DWORD)
    terminate = bind(K, "TerminateProcess", W.BOOL, W.HANDLE, W.UINT)
    pid_of = bind(K, "GetProcessId", W.DWORD, W.HANDLE)
    exit_code = bind(K, "GetExitCodeProcess", W.BOOL, W.HANDLE, C.POINTER(W.DWORD))
    request = ShellExecuteInfo()
    request.cbSize = C.sizeof(request)
    request.fMask = 0x140  # SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC
    request.lpVerb, request.lpFile, request.lpDirectory = "open", str(exe), str(exe.parent)
    request.nShow = 1
    request.lpParameters = mode
    first_launch = saved_config is None
    expect_dashboard = (mode == "--login-dashboard") if mode else manual_open
    label = ("manual-opt-in" if manual_open else "manual-default") if mode is None else mode[2:]
    if not first_launch:
        root.mkdir(parents=True)
        config_text = saved_config.replace("open_dashboard_on_launch = false",
                                            "open_dashboard_on_launch = "+str(manual_open).lower())
        (root / "config.toml").write_text(config_text, encoding="utf-8")
    probe = StartupWindows()
    if not execute(C.byref(request)) or not request.hProcess:
        probe.close()
        raise RuntimeError("actual shell EXE launch failed")
    owned_browser = None
    supervisor_handle = None
    observed = {}
    summary = {"browser": expected_browser, "endpoint_ready": False,
               "navigation_verified": False, "mode": label,
               "manual_open": manual_open, "expect_dashboard": expect_dashboard}
    try:
        pid = pid_of(request.hProcess)
        require(pid and session_id(pid) == session_id(os.getpid()), "unexpected launched EXE session")
        summary["product_pid"] = pid
        def ready():
            require(wait(request.hProcess, 0) == 258, "actual shell-started EXE exited")
            lock = root / "monitor.lock"
            if not lock.is_file():
                return None
            try:
                record = lock.read_text(encoding="utf-8")
                if not record.endswith("\n") or len(record.splitlines()) != 3:
                    return None
                url = urllib.parse.urlsplit(record.splitlines()[0])
                if url.hostname != "127.0.0.1" or not url.port or not url.fragment:
                    return None
                with urllib.request.urlopen(f"http://127.0.0.1:{url.port}/", timeout=1) as resp:
                    return url.port if resp.status == 200 and tray_attached(root,pid) else None
            except (OSError, ValueError):
                return None
        port = until(ready, "actual product endpoint not ready", 30)
        supervisor_pid,_ = fixture_supervisor(root)
        require(supervisor_pid != pid and session_id(supervisor_pid)==session_id(pid), "desktop supervisor identity is not independent")
        supervisor_handle = open_process(0x00100000 | 0x1000, False, supervisor_pid)
        require(supervisor_handle, "cannot observe supervisor process exit")
        summary.update(endpoint_ready=True, endpoint_port=port, supervisor_pid=supervisor_pid)
        observe = browser_observer(expected_browser, port, before, observed, pid, summary)
        config_text=(root/"config.toml").read_text(encoding="utf-8")
        config=tomllib.loads(config_text)
        require(config["open_dashboard_on_launch"] is manual_open, "unexpected cold-launch preference")
        require(not config.get("process", []), "startup observation requires no managed workloads")
        # No suppression flag: the real default startup must be quiet. Allow the
        # readiness message to reach the tray before checking actual windows.
        deadline=time.monotonic()+2
        while time.monotonic()<deadline:
            require(not windows(pid) and not windows(supervisor_pid), "product showed a visible top-level window on startup")
            time.sleep(.05)
        # Stop observation before external UI inspection tools are invoked.
        probe.close()
        probe.assert_quiet(pid)
        probe.assert_quiet(supervisor_pid)
        summary["no_console_observed"]=True
        if not expect_dashboard:
            require(not observe(), "browser navigated during tray-only startup")
            require(not any(w["pid"] == e["pid"] and w["hwnd"] == e["hwnd"]
                            for w in windows() for e in probe.events
                            if e["image"] == expected_browser and before.get(e["hwnd"]) != e["pid"]),
                    "new browser window shown during tray-only startup")
        def wait_exit():
            # No managed workloads in this fixture: both independently
            # observed processes must exit cleanly, including after Explorer
            # restart. Keep the original deadline, not two sequential waits.
            tray_wait = wait(request.hProcess, 15000)
            supervisor_wait = wait(supervisor_handle, 0)
            def status(handle, outcome):
                value = W.DWORD()
                return value.value if outcome == 0 and exit_code(handle, C.byref(value)) else None
            summary["exit_observation"] = {
                "tray_wait": tray_wait, "tray_code": status(request.hProcess, tray_wait),
                "supervisor_wait": supervisor_wait, "supervisor_code": status(supervisor_handle, supervisor_wait),
            }
            return (summary["exit_observation"]["tray_code"] == 0 and
                    summary["exit_observation"]["supervisor_code"] == 0 and
                    (root / "monitor.lock").read_bytes() == b"" and
                    (root / "tray.lock").read_bytes() == b"")

        if first_launch:
            # Explicit second launch opens the existing owner without changing its state.
            repeat_probe = StartupWindows()
            try:
                activation=subprocess.Popen([str(exe)])
                require(activation.wait(timeout=15)==0, "repeat manual activation failed")
                time.sleep(.25)
            finally:
                repeat_probe.close()
                summary["repeat_window_events"] = repeat_probe.evidence()
            repeat_probe.assert_quiet(activation.pid)
        if first_launch or expect_dashboard:
            owned_browser = until(observe, "default browser did not show actual product endpoint", 45)
            summary.update(navigation_verified=True, browser_pid=owned_browser["pid"],
                           browser_hwnd=owned_browser["hwnd"], fragment_absent=True)
            print("Actual default-browser navigation matched shell-started EXE endpoint", flush=True)

        # The full tray/Explorer/keyboard suite runs once. Other preference
        # combinations exercise the real startup and normal API shutdown.
        if not first_launch:
            req = urllib.request.Request(f"http://127.0.0.1:{port}/api/quit", method="POST",
                                         headers={"Authorization":"Bearer "+config["token"]})
            with urllib.request.urlopen(req,timeout=4) as response:
                require(response.status == 202 and json.load(response) is True,
                        "startup matrix shutdown not accepted")
            require(wait_exit(), "startup matrix monitor did not exit")
            summary["shutdown_verified"] = True
            return config_text

        def close_selector(window):
            chrome=observed[str(window["hwnd"])]["chrome"]
            closes=[e["id"] for e in chrome if e["type"]=="Button" and e["name"]=="Close" and e["id"]]
            require(len(closes)==1,"actual browser title-bar Close control not uniquely resolved")
            return closes[0]
        def observe_browser(view):
            window=until(lambda:observe(view),"default browser did not open expected tray view",45)
            return window,close_selector(window)
        product_tray_exit(pid,owned_browser,close_selector(owned_browser),
                          lambda:wait(request.hProcess,0)==258,wait_exit,observe_browser)
        summary["product_tray_exit_verified"] = True
        return config_text
    finally:
        probe.close()
        summary["startup_window_events"] = probe.evidence()
        log = root / "monitor.log"
        if log.is_file():
            summary["product_reported_shell_failure"] = "automatic browser launch failed" in log.read_text(
                encoding="utf-8", errors="replace")
        summary["observed_browser_windows"] = list(observed.values())
        (EVIDENCE / ("actual-shell-launch.json" if first_launch else "actual-shell-launch-"+label+".json")).write_text(json.dumps(summary, indent=2), encoding="utf-8")
        print("Shell launch observation (redacted):", json.dumps(summary, ensure_ascii=True), flush=True)
        # Close only a window created by this invocation with confirmed PID.
        if owned_browser and not summary.get("product_tray_exit_verified") and visible(owned_browser["hwnd"]) and before.get(owned_browser["hwnd"]) != owned_browser["pid"]:
            if window_identity(owned_browser["hwnd"]) == {
                    k: owned_browser[k] for k in ("hwnd", "pid", "session")}:
                post(owned_browser["hwnd"], 0x0010, 0, 0)
        if wait(request.hProcess, 0) == 258:
            require(terminate(request.hProcess, 0), "shell-started product termination failed")
            require(wait(request.hProcess, 10000) == 0, "shell-started EXE did not exit")
        close_handle(request.hProcess)
        if supervisor_handle:
            close_handle(supervisor_handle)
        if root.exists():
            cleanup_desktop_supervisor(root)
            shutil.rmtree(root)


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace")
    sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")
    EVIDENCE.mkdir(exist_ok=True)
    exe=Path(sys.argv[1]).resolve()
    verify_startup_observer()
    saved_config = shell_case(exe)
    shell_case(exe, saved_config, manual_open=True)
    shell_case(exe, saved_config, manual_open=True, mode="--login")
    shell_case(exe, saved_config, manual_open=False, mode="--login-dashboard")
    recovery_case(exe)


if __name__ == "__main__":
    main()
