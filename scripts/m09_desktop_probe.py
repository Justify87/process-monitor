"""Temporary M09 A probe: real hosted Windows desktop, no product hooks.

This first discriminating check is not acceptance of tray, browser launch,
file/folder dialogs, cross-layer interaction or the finished executable.
Remove the fixture after the real product can supply the native surfaces.
"""
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import time

U = C.WinDLL("user32", use_last_error=True)
K = C.WinDLL("kernel32", use_last_error=True)
A = C.WinDLL("advapi32", use_last_error=True)
S = C.WinDLL("shlwapi", use_last_error=True)
EVIDENCE = Path("native-desktop-probe")


def bind(dll, name, result, *args):
    f = getattr(dll, name)
    f.restype, f.argtypes = result, args
    return f


get_pid = bind(U, "GetWindowThreadProcessId", W.DWORD, W.HWND, C.POINTER(W.DWORD))
session = bind(K, "ProcessIdToSessionId", W.BOOL, W.DWORD, C.POINTER(W.DWORD))
find_window = bind(U, "FindWindowW", W.HWND, W.LPCWSTR, W.LPCWSTR)
visible = bind(U, "IsWindowVisible", W.BOOL, W.HWND)
get_shell = bind(U, "GetShellWindow", W.HWND)
open_desktop = bind(U, "OpenInputDesktop", W.HANDLE, W.DWORD, W.BOOL, W.DWORD)
close_desktop = bind(U, "CloseDesktop", W.BOOL, W.HANDLE)
thread_desktop = bind(U, "GetThreadDesktop", W.HANDLE, W.DWORD)
window_station = bind(U, "GetProcessWindowStation", W.HANDLE)
thread_id = bind(K, "GetCurrentThreadId", W.DWORD)
object_info = bind(U, "GetUserObjectInformationW", W.BOOL, W.HANDLE, C.c_int,
                   C.c_void_p, W.DWORD, C.POINTER(W.DWORD))
current_process = bind(K, "GetCurrentProcess", W.HANDLE)
close_handle = bind(K, "CloseHandle", W.BOOL, W.HANDLE)
open_token = bind(A, "OpenProcessToken", W.BOOL, W.HANDLE, W.DWORD, C.POINTER(W.HANDLE))
token_info = bind(A, "GetTokenInformation", W.BOOL, W.HANDLE, C.c_int, C.c_void_p,
                  W.DWORD, C.POINTER(W.DWORD))
sid_count = bind(A, "GetSidSubAuthorityCount", C.POINTER(C.c_ubyte), C.c_void_p)
sid_authority = bind(A, "GetSidSubAuthority", C.POINTER(W.DWORD), C.c_void_p, W.DWORD)
msgbox = bind(U, "MessageBoxW", C.c_int, W.HWND, W.LPCWSTR, W.LPCWSTR, W.UINT)
assoc = bind(S, "AssocQueryStringW", C.c_long, W.DWORD, C.c_int, W.LPCWSTR,
             W.LPCWSTR, W.LPWSTR, C.POINTER(W.DWORD))


def require(ok, description):
    if not ok:
        raise RuntimeError(description)


def session_id(pid):
    value = W.DWORD()
    require(session(pid, C.byref(value)), "ProcessIdToSessionId failed")
    return value.value


def window_identity(hwnd):
    if not hwnd:
        return None
    pid = W.DWORD()
    require(get_pid(hwnd, C.byref(pid)), "GetWindowThreadProcessId failed")
    return {"hwnd": int(hwnd), "pid": pid.value, "session": session_id(pid.value)}


def object_name(handle):
    if not handle:
        return None
    result = C.create_unicode_buffer(256)
    size = W.DWORD()
    require(object_info(handle, 2, result, C.sizeof(result), C.byref(size)),
            "GetUserObjectInformationW failed")
    return result.value


def integrity():
    token = W.HANDLE()
    require(open_token(current_process(), 8, C.byref(token)), "OpenProcessToken failed")
    try:
        size = W.DWORD()
        token_info(token, 25, None, 0, C.byref(size))
        require(size.value > 0, "missing TokenIntegrityLevel size")
        buf = C.create_string_buffer(size.value)
        require(token_info(token, 25, buf, size.value, C.byref(size)),
                "TokenIntegrityLevel failed")
        sid = C.cast(buf, C.POINTER(C.c_void_p))[0]
        count = sid_count(sid)[0]
        require(count > 0, "invalid integrity SID")
        elevation = W.DWORD()
        require(token_info(token, 20, C.byref(elevation), C.sizeof(elevation),
                           C.byref(size)), "TokenElevation failed")
        return {"integrity_rid": sid_authority(sid, count - 1)[0],
                "elevated": bool(elevation.value)}
    finally:
        close_handle(token)


def browser_executable(scheme="http"):
    size = W.DWORD(32768)
    buf = C.create_unicode_buffer(size.value)
    hr = assoc(0x1000, 2, scheme, None, buf, C.byref(size))
    return Path(buf.value) if hr == 0 and buf.value else None


def preflight():
    handle = open_desktop(0, False, 1)
    input_error = C.get_last_error() if not handle else None
    try:
        input_name = object_name(handle)
    finally:
        if handle:
            close_desktop(handle)
    browser = browser_executable("http")
    https_browser = browser_executable("https")
    result = {
        "os": platform.platform(),
        "machine": platform.machine(),
        "image_os": os.environ.get("ImageOS"),
        "image_version": os.environ.get("ImageVersion"),
        "pid": os.getpid(),
        "session": session_id(os.getpid()),
        "token": integrity(),
        "window_station": object_name(window_station()),
        "thread_desktop": object_name(thread_desktop(thread_id())),
        "input_desktop": input_name,
        "input_desktop_error": input_error,
        "shell": window_identity(get_shell()),
        "taskbar": window_identity(find_window("Shell_TrayWnd", None)),
        "http_browser": browser.name if browser else None,
        "http_browser_exists": bool(browser and browser.is_file()),
        "https_browser": https_browser.name if https_browser else None,
        "https_browser_exists": bool(https_browser and https_browser.is_file()),
    }
    (EVIDENCE / "preflight.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(json.dumps(result, indent=2), flush=True)
    require(result["session"] != 0, "runner is in Session 0")
    require(result["window_station"] == "WinSta0", "not in interactive window station")
    require(result["input_desktop"] == result["thread_desktop"] == "Default",
            "runner cannot access the Default input desktop")
    for surface in ("shell", "taskbar"):
        require(result[surface] and result[surface]["session"] == result["session"],
                f"{surface} is absent or not in runner session")
    require(result["http_browser_exists"], "HTTP association has no existing executable")
    return result


def cli(label, *args):
    executable = shutil.which("winapp")
    require(executable, "winapp executable not on PATH")
    completed = subprocess.run([executable, *args], capture_output=True,
                               encoding="utf-8", errors="replace", timeout=60)
    content = completed.stdout + "\n" + completed.stderr
    (EVIDENCE / f"{label}.txt").write_text(content, encoding="utf-8")
    print(f"{label}: exit={completed.returncode}", flush=True)
    if completed.returncode:
        print(content, flush=True)
        raise RuntimeError(f"winapp {label} failed")
    return completed.stdout


def dialog_case(label, verb, button, expected):
    title = f"Process Monitor M09 probe {label}"
    process = subprocess.Popen([sys.executable, __file__, "--dialog", title])
    try:
        deadline = time.monotonic() + 15
        hwnd = None
        while time.monotonic() < deadline:
            candidate = find_window("#32770", title)
            if candidate and visible(candidate):
                identity = window_identity(candidate)
                require(identity["pid"] == process.pid, "foreign dialog HWND")
                require(identity["session"] == session_id(os.getpid()), "foreign dialog session")
                hwnd = candidate
                print(f"{label}: {identity}", flush=True)
                break
            require(process.poll() is None, "native fixture exited before dialog appeared")
            time.sleep(0.1)
        require(hwnd, "native dialog did not appear")
        target = ("-w", str(hwnd))
        cli(label + "-inspect", "ui", "inspect", *target, "--json")
        if verb == "click":
            image = EVIDENCE / (label + ".png")
            cli(label + "-capture", "ui", "screenshot", *target,
                "--output", str(image), "--json")
            require(image.is_file() and image.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"),
                    "missing/invalid native PNG")
        cli(label + "-action", "ui", verb, button, *target, "--type", "Button", "--json")
        actual = process.wait(timeout=15)
        require(actual == expected, f"dialog return {actual}, expected {expected}")
        print(f"{label}: real MessageBoxW result={actual}", flush=True)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=10)


def main():
    EVIDENCE.mkdir(exist_ok=True)
    version = cli("version", "--version")
    require("0.8.0" in version, "unexpected WinApp CLI version")
    info = preflight()
    cli("taskbar-inspect", "ui", "inspect", "-w", str(info["taskbar"]["hwnd"]), "--json")
    dialog_case("uia-invoke", "invoke", "OK", 1)
    dialog_case("physical-click", "click", "Cancel", 2)
    print("Initial hosted desktop proof passed; remaining M09 A surfaces are not yet tested.")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--dialog":
        # MB_OKCANCEL | MB_SETFOREGROUND; native return value is the child exit code.
        sys.exit(msgbox(None, "Disposable native CI fixture", sys.argv[2], 0x10001))
    main()
