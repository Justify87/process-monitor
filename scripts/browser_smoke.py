"""Real Chromium UI test against the release EXE's no-argument startup."""
import os
from pathlib import Path
import socket
import subprocess
import sys
import shutil
import time
import tomllib
import urllib.request
import urllib.parse
from playwright.sync_api import sync_playwright, expect
from smoke_test import wait, desktop_root
from m09_native_surfaces import choose_picker

exe=Path(sys.argv[1]).resolve()
def main():
    sys.stdout.reconfigure(encoding="utf-8",errors="backslashreplace")
    sys.stderr.reconfigure(encoding="utf-8",errors="backslashreplace")
    env={**os.environ,"PM_NO_BROWSER":"1"}
    root=desktop_root()
    assert not root.exists(), "refusing to alter pre-existing desktop configuration"
    blocker=socket.socket()
    blocker.setsockopt(socket.SOL_SOCKET,socket.SO_EXCLUSIVEADDRUSE,1)
    blocker.bind(("127.0.0.1",8787))
    blocker.listen()
    proc=subprocess.Popen([str(exe)],env=env)
    try:
        path=root/"config.toml"
        lock=root/"monitor.lock"
        def ready():
            if proc.poll() is not None: raise AssertionError(f"No-argument startup exited: {proc.returncode}")
            if not path.is_file() or not lock.is_file(): return None
            record=lock.read_text(encoding="utf-8")
            if not record.endswith("\n") or len(record.splitlines()) != 3: return None
            url=record.splitlines()[0]
            if "/#" not in url: return None
            try:
                with urllib.request.urlopen(url.split("#")[0],timeout=1) as response:
                    if response.status==200: return url
            except OSError: return None
        url=wait(ready)
        config=tomllib.loads(path.read_text(encoding="utf-8"))
        assert config["port"]==0 and len(config["token"])==64 and config.get("process",[])==[]
        assert urllib.parse.urlsplit(url).port not in (0,8787)
        assert url.split("#")[1]!=config["token"],"browser token must not be persistent config token"
        # Second invocation must not replace the first monitor or its configuration.
        assert subprocess.run([str(exe)],env=env,timeout=10).returncode==0
        assert proc.poll() is None
        with sync_playwright() as pw:
            browser=pw.chromium.launch(headless=True)
            page=browser.new_page(viewport={"width":1100,"height":800})
            errors=[]
            page.on("pageerror",lambda e: errors.append(str(e)))
            page.goto(url)
            expect(page.locator("#dashboard")).to_be_visible(timeout=15000)
            expect(page.locator("#total")).to_have_text("0")
            assert "#" not in page.url
            page.get_by_role("button",name="+ Add application").click()
            page.locator('[data-key="name"]').fill("Ping from UI")
            system=Path(os.environ["SystemRoot"])/"System32"
            # Actual product cross-layer native path selection and cancellation.
            # Fixture files are normal synthetic workloads, not a UI fixture.
            appdir=(root/"Application ü 雪").resolve()
            appdir.mkdir()
            selected=appdir/"Ping ü 雪.exe"
            shutil.copyfile(system/"PING.EXE",selected)
            workdir=(root/"Working ü 雪").resolve()
            workdir.mkdir()
            program=page.locator('[data-key="program"]')
            cwd=page.locator('[data-key="cwd"]')
            page.get_by_role("button",name="Browse application…").click()
            choose_picker(proc.pid,"file",selected)
            expect(program).to_have_value(str(selected))
            expect(cwd).to_have_value(str(appdir))
            page.get_by_role("button",name="Browse application…").click()
            choose_picker(proc.pid,"file")
            expect(program).to_have_value(str(selected))
            page.get_by_role("button",name="Browse folder…").click()
            choose_picker(proc.pid,"folder",workdir)
            expect(cwd).to_have_value(str(workdir))
            page.get_by_role("button",name="Browse folder…").click()
            choose_picker(proc.pid,"folder")
            expect(cwd).to_have_value(str(workdir))
            cwd.fill("")
            page.locator('[data-key="program"]').fill(str(system/"PING.EXE"))
            expect(page.locator('[data-key="cwd"]')).to_have_value(str(system))
            page.locator('[data-key="cwd"]').fill(str(system))
            expect(page.locator('[data-key="cwd"]')).to_have_value(str(system))
            for argument in ["-n","120","127.0.0.1"]:
                page.get_by_role("button",name="+ Argument").click()
                page.locator("[data-arg]").last.fill(argument)
            page.screenshot(path="desktop-settings.png",full_page=True)
            page.get_by_role("button",name="Save settings").click()
            expect(page.get_by_role("heading",name="Ping from UI")).to_be_visible(timeout=10000)
            page.get_by_role("button",name="Start",exact=True).click()
            expect(page.locator("#running")).to_have_text("1",timeout=10000)
            page.screenshot(path="desktop-smoke.png",full_page=True)
            page.reload()
            expect(page.locator("#running")).to_have_text("1",timeout=10000)
            page.get_by_role("button",name="Stop",exact=True).click()
            expect(page.locator("#running")).to_have_text("0",timeout=10000)
            page.get_by_role("button",name="Logs",exact=True).click()
            expect(page.locator("#log-title")).to_contain_text("Ping from UI")
            page.get_by_role("button",name="Monitor log",exact=True).click()
            expect(page.locator("#diagnostic-log")).to_contain_text("settings saved")
            page.get_by_role("button",name="Settings",exact=True).click()
            expect(page.locator('[data-key="name"]')).to_have_value("Ping from UI")
            page.locator("#debug").check()
            page.get_by_role("button",name="Remove application").click()
            page.get_by_role("button",name="Save settings").click()
            expect(page.locator("#total")).to_have_text("0",timeout=10000)
            persisted=tomllib.loads(path.read_text(encoding="utf-8"))
            assert persisted.get("process",[])==[] and persisted["debug"] is True
            assert not errors, errors
            # Don't record the secret URL in screenshots or console output.
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Exit monitor").click()
            assert proc.wait(timeout=15)==0
            # A previously configured preferred port must not strand the desktop
            # when it is occupied, nor be silently rewritten during recovery.
            previous=path.read_text(encoding="utf-8").replace("port = 0", "port = 8787", 1)
            assert tomllib.loads(previous)["port"]==8787
            path.write_text(previous,encoding="utf-8")
            original=path.read_bytes()
            proc=subprocess.Popen([str(exe)],env=env)
            recovered_url=wait(ready)
            assert urllib.parse.urlsplit(recovered_url).port not in (0,8787)
            assert path.read_bytes()==original
            page.goto(recovered_url)
            expect(page.locator("#dashboard")).to_be_visible(timeout=15000)
            page.get_by_role("button",name="Settings",exact=True).click()
            expect(page.locator("#port")).to_have_value("8787")
            expect(page.locator("#port-status")).to_contain_text("unavailable at startup")
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Exit monitor").click()
            assert proc.wait(timeout=15)==0
            browser.close()
        print("No-argument startup, automatic and occupied preferred ports, reopened instance and real browser CRUD passed")
    finally:
        blocker.close()
        if proc.poll() is None: proc.kill(); proc.wait(timeout=10)
        if (root/"monitor.log").exists():
            print((root/"monitor.log").read_text(encoding="utf-8",errors="replace")[-2000:])

        if root.exists(): shutil.rmtree(root)

if __name__=="__main__": main()
