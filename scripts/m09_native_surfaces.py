"""Temporary second M09 A probe, not product acceptance or a new test harness."""
import ctypes as C
from ctypes import wintypes as W
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

from playwright.sync_api import sync_playwright, expect
from m09_desktop_probe import (U, K, EVIDENCE, bind, require, window_identity,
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


def search_icon(hwnd, name, label):
    executable = shutil.which("winapp")
    p = subprocess.run([executable, "ui", "search", name, "-w", str(hwnd),
                        "--type", "Button", "--json"], capture_output=True,
                       encoding="utf-8", errors="replace", timeout=20)
    (EVIDENCE / (label + ".txt")).write_text(p.stdout + "\n" + p.stderr, encoding="utf-8")
    result = json.loads(p.stdout)
    count = result.get("matchCount")
    if p.returncode == 1 and count == 0:
        return None
    require(p.returncode == 0 and count == 1, "tray icon query failed or was ambiguous")
    return hwnd


def fixture_process(exe, kind):
    return subprocess.Popen([str(exe), kind], stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, encoding="utf-8",
                            creationflags=subprocess.CREATE_NO_WINDOW)


def cleanup(process):
    if process.poll() is None:
        process.kill()
    process.communicate(timeout=10)


def tray_case(fixture):
    taskbar = find_window("Shell_TrayWnd", None)
    shell_pid = window_identity(taskbar)["pid"]
    process = fixture_process(fixture, "tray")
    try:
        # New notification icons usually enter overflow. Use actual UIA discovery,
        # not fixed coordinates or modifications to the user's shell settings.
        name = "Process Monitor M09 tray probe"
        target = search_icon(taskbar, name, "tray-direct")
        if not target:
            cli("tray-overflow-open", "ui", "click", "Show Hidden Icons",
                "-w", str(taskbar), "--type", "Button", "--json")
            def locate():
                require(process.poll() is None, "tray fixture exited early")
                candidates = [w for w in windows(shell_pid)
                              if "overflow" in w["class"].lower()]
                for item in candidates:
                    found = search_icon(item["hwnd"], name, "tray-overflow-search")
                    if found:
                        return found
                # Some shell providers expose the open flyout from taskbar itself.
                return search_icon(taskbar, name, "tray-open-taskbar-search")
            target = until(locate, "tray icon not found in actual overflow")
        print("Tray icon resolved in shell HWND", target, flush=True)
        capture("tray-surface", target)
        cli("tray-context-menu", "ui", "click", name, "-w", str(target),
            "--type", "Button", "--right", "--json")
        def menu_window():
            found = [w for w in windows(process.pid) if w["class"] == "#32768"]
            require(len(found) <= 1, "multiple fixture menu windows")
            return found[0]["hwnd"] if found else None
        menu = until(menu_window, "native fixture context menu did not appear")
        cli("tray-menu-inspect", "ui", "inspect", "-w", str(menu), "--json")
        capture("tray-menu", menu)
        cli("tray-menu-select", "ui", "invoke", "M09 Exit fixture",
            "-w", str(menu), "--json")
        require(process.wait(timeout=15) == 19, "tray menu action did not exit fixture")
        print("Actual notification icon and context menu action verified", flush=True)
    finally:
        cleanup(process)


def flatten(items):
    for item in items:
        yield item
        yield from flatten(item.get("children", []))


def picker_case(fixture, folder):
    requests = queue.Queue()
    pending = []
    html = b"""<!doctype html><meta charset=utf-8><title>M09 native picker fixture</title>
<button id=file>Choose file</button><button id=folder>Choose folder</button>
<output id=result></output><script>
for (const kind of ['file','folder']) document.getElementById(kind).onclick=async()=>{
  result.textContent='Pending'; result.dataset.status='pending';
  try {const response=await fetch('/pick/'+kind,{method:'POST'});
    if(!response.ok) throw Error('native picker failed');
    const data=await response.json(); result.textContent=data.path===null?'Cancelled':data.path;
    result.dataset.status=data.status;
  } catch(e) {result.textContent='Error';result.dataset.status='error';}
};
</script>"""
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass
        def respond(self, status, content, mime):
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            self.wfile.write(content)
        def do_GET(self):
            if self.path == "/":
                self.respond(200, html, "text/html; charset=utf-8")
            else:
                self.respond(404, b"", "text/plain")
        def do_POST(self):
            if self.path not in ("/pick/file", "/pick/folder"):
                self.respond(404, b"", "text/plain")
                return
            kind = self.path.rsplit("/", 1)[1]
            child = fixture_process(fixture, kind)
            pending.append(child)
            requests.put((kind, child))
            try:
                out, err = child.communicate(timeout=100)
                if child.returncode == 0:
                    payload = {"status": "selected", "path": out.rstrip("\r\n")}
                elif child.returncode == 2:
                    require(not out.strip(), "cancel returned a path")
                    payload = {"status": "cancelled", "path": None}
                else:
                    print("native fixture failed", child.returncode, err, flush=True)
                    self.respond(500, b"", "text/plain")
                    return
                self.respond(200, json.dumps(payload).encode(), "application/json")
            except subprocess.TimeoutExpired:
                cleanup(child)
                self.respond(500, b"", "text/plain")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    target_file = folder / "Datei ü 雪.txt"
    target_dir = folder / "Ordner ü 雪"
    target_file.write_text("fixture", encoding="utf-8")
    target_dir.mkdir()
    try:
        with sync_playwright() as pw:
            browser = pw.chromium.launch(headless=True)
            page = browser.new_page()
            page.goto(f"http://127.0.0.1:{server.server_port}/")
            result = page.locator("#result")
            for kind, selection in (("file", target_file), ("file", None),
                                    ("folder", target_dir), ("folder", None)):
                label = f"picker-{kind}-{'select' if selection else 'cancel'}"
                # Real browser interaction starts the real native STA dialog.
                page.get_by_role("button", name=f"Choose {kind}").click()
                expect(result).to_have_attribute("data-status", "pending")
                received_kind, child = requests.get(timeout=15)
                require(received_kind == kind, "picker request correlation mismatch")
                def locate():
                    hwnd = find_window("#32770", "Process Monitor M09 picker " + kind)
                    if hwnd and visible(hwnd):
                        require(window_identity(hwnd)["pid"] == child.pid, "foreign native picker")
                        return hwnd
                    require(child.poll() is None, "picker exited before it appeared")
                    return None
                hwnd = until(locate, "native picker not visible")
                target = ("-w", str(hwnd))
                raw = cli(label + "-inspect", "ui", "inspect", *target, "--depth", "12", "--json")
                capture(label, hwnd)
                if selection:
                    elements = list(flatten([e for w in json.loads(raw)["windows"]
                                             for e in w["elements"]]))
                    edits = [e for e in elements if e.get("type") == "Edit" and
                             e.get("isEnabled") and not e.get("isOffscreen") and
                             ("fixture path" in e.get("name", "").lower() or
                              e.get("automationId") == "1001")]
                    require(len(edits) == 1 and edits[0].get("selector"),
                            "native picker path edit not uniquely resolved")
                    cli(label + "-path", "ui", "set-value", edits[0]["selector"],
                        str(selection), *target, "--json")
                    cli(label + "-select", "ui", "click", "Select fixture",
                        *target, "--type", "Button", "--json")
                    expect(result).to_have_attribute("data-status", "selected", timeout=20000)
                    actual = result.text_content()
                    require(actual == str(selection),
                            f"native picker returned {actual!r}, expected {str(selection)!r}")
                    require(Path(actual).samefile(selection), "selected filesystem object differs")
                else:
                    cli(label + "-cancel", "ui", "click", "Cancel",
                        *target, "--type", "Button", "--json")
                    expect(result).to_have_attribute("data-status", "cancelled", timeout=20000)
                    expect(result).to_have_text("Cancelled")
                print(label, "actual browser result verified", flush=True)
            browser.close()
    finally:
        for child in pending:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=10)
        server.shutdown()
        server.server_close()
        worker.join(timeout=10)


class ShellExecuteInfo(C.Structure):
    _fields_ = [("cbSize", W.DWORD), ("fMask", W.ULONG), ("hwnd", W.HWND),
                ("lpVerb", W.LPCWSTR), ("lpFile", W.LPCWSTR), ("lpParameters", W.LPCWSTR),
                ("lpDirectory", W.LPCWSTR), ("nShow", C.c_int), ("hInstApp", W.HANDLE),
                ("lpIDList", C.c_void_p), ("lpClass", W.LPCWSTR), ("hkeyClass", W.HANDLE),
                ("dwHotKey", W.DWORD), ("hIcon", W.HANDLE), ("hProcess", W.HANDLE)]


def image_name(pid):
    handle = open_process(0x1000, False, pid)
    if not handle:
        return None
    try:
        size = W.DWORD(32768)
        path = C.create_unicode_buffer(size.value)
        if process_image(handle, 0, path, C.byref(size)):
            return Path(path.value).name.lower()
        return None
    finally:
        close_handle(handle)


def neutral_shell_case():
    """Discriminate browser/runner failure from product failure. No credentials."""
    received = threading.Event()
    visits = []
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass
        def do_GET(self):
            if self.path != "/m09-neutral":
                self.send_error(404)
                return
            body = b"<!doctype html><meta charset=utf-8><title>M09 neutral shell probe</title><h1>M09 neutral shell probe</h1>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            visits.append(self.headers.get("User-Agent", "")[:300])
            received.set()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    browser = browser_executable("http")
    require(browser and browser.is_file(), "missing HTTP browser executable")
    browser_name = browser.name.lower()
    before = {w["hwnd"]: w["pid"] for w in windows()}
    shell = C.WinDLL("shell32", use_last_error=True)
    execute = bind(shell, "ShellExecuteExW", W.BOOL, C.POINTER(ShellExecuteInfo))
    hung = bind(U, "IsHungAppWindow", W.BOOL, W.HWND)
    iconic = bind(U, "IsIconic", W.BOOL, W.HWND)
    rect = bind(U, "GetWindowRect", W.BOOL, W.HWND, C.POINTER(W.RECT))
    request = ShellExecuteInfo()
    request.cbSize = C.sizeof(request)
    request.fMask = 0x140
    request.lpVerb = "open"
    request.lpFile = f"http://127.0.0.1:{server.server_port}/m09-neutral"
    request.nShow = 1
    observed = {}
    captured = set()
    summary = {"browser": browser_name, "shell_execute": False, "http_received": False}
    try:
        require(execute(C.byref(request)), "neutral ShellExecuteExW failed")
        summary["shell_execute"] = True
        def observe():
            for item in windows():
                hwnd = item["hwnd"]
                if before.get(hwnd) == item["pid"] or image_name(item["pid"]) != browser_name:
                    continue
                if item["session"] != session_id(os.getpid()):
                    continue
                bounds = W.RECT()
                rect(hwnd, C.byref(bounds))
                observed[hwnd] = {**item, "title": re.sub(r"(?i)[0-9a-f]{64}", "[redacted]", item["title"])[:200],
                                  "hung": bool(hung(hwnd)), "minimized": bool(iconic(hwnd)),
                                  "bounds": [bounds.left, bounds.top, bounds.right, bounds.bottom]}
                if hwnd not in captured:
                    captured.add(hwnd)
                    # Only the neutral URL has been shell-launched in this
                    # disposable profile. No product credential exists yet.
                    try:
                        cli(f"neutral-{hwnd}-inspect", "ui", "inspect", "-w", str(hwnd),
                            "--depth", "7", "--json")
                        capture(f"neutral-{hwnd}", hwnd)
                    except (RuntimeError, subprocess.TimeoutExpired) as exc:
                        observed[hwnd]["capture_error"] = type(exc).__name__
                if received.is_set() and "M09 neutral shell probe" in item["title"]:
                    return item
            return None
        deadline = time.monotonic() + 30
        shown = None
        while time.monotonic() < deadline:
            shown = observe()
            if shown:
                break
            time.sleep(.5)
        summary["neutral_title_visible"] = bool(shown)
        summary["http_received"] = received.is_set()
        require(shown and received.is_set(), "neutral shell URL did not reach visible browser page")
        print("Neutral ShellExecute URL reached real browser and HTTP server", flush=True)
    finally:
        summary["http_received"] = received.is_set()
        summary["visits"] = visits
        summary["windows"] = list(observed.values())
        (EVIDENCE / "neutral-shell.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
        print("Neutral shell observation:", json.dumps(summary, ensure_ascii=True), flush=True)
        for item in observed.values():
            identity = {k: item[k] for k in ("hwnd", "pid", "session")}
            if before.get(item["hwnd"]) != item["pid"] and window_identity(item["hwnd"]) == identity:
                post(item["hwnd"], 0x0010, 0, 0)
        if request.hProcess:
            close_handle(request.hProcess)
        server.shutdown()
        server.server_close()
        worker.join(timeout=10)


def shell_case(exe):
    # Existing product already supplies shell launch. Do not substitute a fixture.
    root = Path(os.environ["LOCALAPPDATA"]) / "ProcessMonitor"
    require(not root.exists(), "refusing to alter a pre-existing default monitor directory")
    require(os.environ.get("PM_NO_BROWSER") != "1", "headless opt-out unexpectedly set")
    browser = browser_executable("http")
    require(browser and browser.is_file(), "missing HTTP browser executable")
    expected_browser = browser.name.lower()
    before = {w["hwnd"]: w["pid"] for w in windows()}
    shell = C.WinDLL("shell32", use_last_error=True)
    execute = bind(shell, "ShellExecuteExW", W.BOOL, C.POINTER(ShellExecuteInfo))
    wait = bind(K, "WaitForSingleObject", W.DWORD, W.HANDLE, W.DWORD)
    terminate = bind(K, "TerminateProcess", W.BOOL, W.HANDLE, W.UINT)
    pid_of = bind(K, "GetProcessId", W.DWORD, W.HANDLE)
    request = ShellExecuteInfo()
    request.cbSize = C.sizeof(request)
    request.fMask = 0x140  # SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC
    request.lpVerb, request.lpFile, request.lpDirectory = "open", str(exe), str(exe.parent)
    request.nShow = 1
    require(execute(C.byref(request)) and request.hProcess, "actual shell EXE launch failed")
    owned_browser = None
    observed = {}
    summary = {"browser": expected_browser, "endpoint_ready": False,
               "navigation_verified": False}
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
                url = urllib.parse.urlsplit(lock.read_text(encoding="utf-8"))
                if url.hostname != "127.0.0.1" or not url.port or not url.fragment:
                    return None
                with urllib.request.urlopen(f"http://127.0.0.1:{url.port}/", timeout=1) as resp:
                    return url.port if resp.status == 200 else None
            except (OSError, ValueError):
                return None
        port = until(ready, "actual product endpoint not ready", 30)
        summary.update(endpoint_ready=True, endpoint_port=port)
        def observe():
            for window in windows():
                if window["pid"] == pid:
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
                                   and address.port == port and address.path in ("", "/"))
                    except ValueError:
                        matched = False
                        address = None
                    record["target_origin"] = matched
                    record["fragment_absent"] = bool(address is not None and not address.fragment)
                    if matched and not address.fragment and "Process Monitor" in window["title"]:
                        return window
            return None
        owned_browser = until(observe, "default browser did not show actual product endpoint", 45)
        summary.update(navigation_verified=True, browser_pid=owned_browser["pid"],
                       browser_hwnd=owned_browser["hwnd"], fragment_absent=True)
        print("Actual default-browser navigation matched shell-started EXE endpoint", flush=True)
    finally:
        log = root / "monitor.log"
        if log.is_file():
            summary["product_reported_shell_failure"] = "automatic browser launch failed" in log.read_text(
                encoding="utf-8", errors="replace")
        summary["observed_browser_windows"] = list(observed.values())
        (EVIDENCE / "actual-shell-launch.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
        print("Shell launch observation (redacted):", json.dumps(summary, ensure_ascii=True), flush=True)
        # Close only a window created by this invocation with confirmed PID.
        if owned_browser and before.get(owned_browser["hwnd"]) != owned_browser["pid"]:
            if window_identity(owned_browser["hwnd"]) == {
                    k: owned_browser[k] for k in ("hwnd", "pid", "session")}:
                post(owned_browser["hwnd"], 0x0010, 0, 0)
        if wait(request.hProcess, 0) == 258:
            require(terminate(request.hProcess, 0), "fixture process termination failed")
            require(wait(request.hProcess, 10000) == 0, "shell-started EXE did not exit")
        close_handle(request.hProcess)
        if root.exists():
            shutil.rmtree(root)


def main():
    # CI pipes may default to cp1252; preserve Unicode diagnostics on failure.
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace")
    sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")
    EVIDENCE.mkdir(exist_ok=True)
    exe = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="pm-native-fixture-") as directory:
        # Resolve the runner TEMP short-name alias before constructing expected paths.
        root = Path(directory).resolve(strict=True)
        fixture = root / "NativeFixture.exe"
        compiler = Path(os.environ["WINDIR"]) / "Microsoft.NET" / "Framework64" / "v4.0.30319" / "csc.exe"
        require(compiler.is_file(), "inbox native fixture compiler missing")
        subprocess.run([str(compiler), "/nologo", "/target:exe", "/out:" + str(fixture),
                        "/r:System.Windows.Forms.dll", "/r:System.Drawing.dll",
                        str(Path(__file__).with_name("m09_native_fixture.cs"))],
                       check=True, timeout=60)
        failures = []
        # Independent surfaces: gather each actual result, but any failure fails CI.
        for name, run in (("tray", lambda: tray_case(fixture)),
                          ("pickers", lambda: picker_case(fixture, root)),
                          ("neutral shell", neutral_shell_case),
                          ("actual shell", lambda: shell_case(exe))):
            try:
                run()
            except Exception as exc:
                failures.append(name)
                print(f"{name}: {type(exc).__name__}: {exc}", flush=True)
        require(not failures, "Native capability checks failed: " + ", ".join(failures))


if __name__ == "__main__":
    main()
