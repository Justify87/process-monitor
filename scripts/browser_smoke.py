"""Real Chromium UI test against the release EXE's no-argument startup."""
import os
import json
import ctypes
from ctypes import wintypes
import uuid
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
from smoke_test import wait, desktop_root, protected_object, command, service_state, latest_terminal_status, fixture_supervisor, cleanup_desktop_supervisor, tray_attached
from native_surfaces import choose_picker, service_consent, startup_choice, service_portal_activation

exe=Path(sys.argv[1]).resolve()

def seed_replay_profiles(root):
    # Deterministic raw VT fixtures, only in the disposable CI data root
    # while the monitor is stopped. Native burst coverage stays in the
    # preceding real BAT workload; this isolates retained replay performance.
    profiles=[]
    for mib,budget in ((1,3),(16,15)):
        size=mib*1024*1024
        sid=uuid.uuid4().hex+uuid.uuid4().hex
        name=f"Replay {mib} MiB"
        marker=f"REPLAY_{mib}_DONE"
        # Deliberately split a UTF-8 scalar across the 32755-byte data payload
        # boundary. The final visible marker also exercises split VT parsing.
        boundary=(size//32755)*32755
        line=b"\x1b[32m"+b"replay workload "*6+b"\x1b[0m\r\n"
        # Put the split scalar near the last frame boundary so its rendering
        # can be checked in the visible viewport, not only in the raw bytes.
        lead=b"\r\n\x1b[31m"
        remaining=boundary-1-len(lead)
        prefix=line*(remaining//len(line))+b" "*(remaining%len(line))+lead
        suffix="🚀".encode("utf-8")+marker.encode()+b"\x1b[0m"
        padding=size-len(prefix)-len(suffix)
        data=prefix+suffix+b"\r"*padding
        assert len(data)==size
        folder=root/"logs"/"terminal-history"/("session-"+sid)
        folder.mkdir(parents=True)
        (folder/"output.vt").write_bytes(data)
        (folder/"meta.toml").write_text(
            f'version = 1\nid = "{sid}"\napp_id = "replay-{mib}"\napp_name = "{name}"\n'
            f'started_ms = {int(time.time()*1000)}\ncommitted = {size}\nrecording = "complete"\n',
            encoding="utf-8")
        profiles.append((sid,size,budget,marker))
    # A recovered, incomplete snapshot must visibly disclose missing output.
    sid=uuid.uuid4().hex+uuid.uuid4().hex
    folder=root/"logs"/"terminal-history"/("session-"+sid)
    folder.mkdir()
    raw=b"\x1b]52;c;dGVzdA==\x07\x1b]8;;https://example.invalid\x07PARTIAL_FIXTURE\x1b]8;;\x07\r\n"
    (folder/"output.vt").write_bytes(raw)
    (folder/"meta.toml").write_text(
        f'version = 1\nid = "{sid}"\napp_id = "partial-fixture"\napp_name = "Partial fixture"\n'
        f'started_ms = {int(time.time()*1000)}\ncommitted = {len(raw)}\nrecording = "incomplete"\n',
        encoding="utf-8")
    return profiles,sid

def measure_replay(page,browser,profiles,partial_id):
    # Sample actual Chromium JS heap and native renderer working sets.
    # Record sampled peaks, not a claim about an unsampled absolute peak.
    cdp=page.context.new_cdp_session(page)
    browser_cdp=browser.new_browser_cdp_session()
    cdp.send("Performance.enable")
    class Counters(ctypes.Structure):
        _fields_=[("cb",wintypes.DWORD),("PageFaultCount",wintypes.DWORD)]+[
            (field,ctypes.c_size_t) for field in ("PeakWorkingSetSize","WorkingSetSize",
            "QuotaPeakPagedPoolUsage","QuotaPagedPoolUsage","QuotaPeakNonPagedPoolUsage",
            "QuotaNonPagedPoolUsage","PagefileUsage","PeakPagefileUsage","PrivateUsage")]
    kernel=ctypes.WinDLL("kernel32",use_last_error=True)
    kernel.OpenProcess.argtypes=[wintypes.DWORD,wintypes.BOOL,wintypes.DWORD]
    kernel.OpenProcess.restype=wintypes.HANDLE
    kernel.CloseHandle.argtypes=[wintypes.HANDLE]
    kernel.K32GetProcessMemoryInfo.argtypes=[wintypes.HANDLE,ctypes.POINTER(Counters),wintypes.DWORD]
    def sample():
        metrics={m["name"]:m["value"] for m in cdp.send("Performance.getMetrics")["metrics"]}
        working=0;count=0
        for info in browser_cdp.send("SystemInfo.getProcessInfo")["processInfo"]:
            if info["type"]!="renderer":continue
            handle=kernel.OpenProcess(0x1000|0x0010,False,info["id"])
            if not handle:continue
            try:
                counters=Counters();counters.cb=ctypes.sizeof(counters)
                if kernel.K32GetProcessMemoryInfo(handle,ctypes.byref(counters),counters.cb):
                    working+=counters.WorkingSetSize;count+=1
            finally:kernel.CloseHandle(handle)
        assert count>0,"native renderer memory measurement unavailable"
        return dict(heap_bytes=int(metrics["JSHeapUsedSize"]),working_set_bytes=working,renderer_count=count)
    page.get_by_role("button",name="Diagnostics",exact=True).click()
    select=page.locator("#terminal-history")
    rows=page.locator("#console-terminal .xterm-rows")
    results=[];closed=[]
    try:
        # Warm the embedded parser and measure repeated close/reopen with GC.
        for cycle,(sid,size,budget,marker) in enumerate(profiles+profiles+profiles):
            cdp.send("HeapProfiler.collectGarbage")
            before=sample()
            start=time.monotonic()
            select.select_option(sid)
            peak=dict(before)
            status=page.locator("#console-status")
            while True:
                observed=status.evaluate("""(e, marker)=>({status:e.textContent,
                    complete:e.dataset.replayComplete==='true',
                    renderedBytes:Number(e.dataset.renderedBytes||0),
                    markerVisible:!!document.querySelector('#console-terminal .xterm-rows')?.textContent.includes(marker)})""",
                    arg="🚀"+marker)
                ready=observed["complete"] and observed["markerVisible"]
                current=sample()
                for key in ("heap_bytes","working_set_bytes"):
                    peak[key]=max(peak[key],current[key])
                elapsed=time.monotonic()-start
                if ready and elapsed<=budget:break
                if elapsed>=budget or observed["status"].startswith(("Console unavailable","Disconnected")):
                    evidence=dict(cycle=cycle,bytes=size,seconds=elapsed,budget_seconds=budget,
                        baseline=before,sampled_peak=peak,observed=observed,
                        passed=False)
                    results.append(evidence)
                    print("Replay failure diagnostics:",json.dumps(evidence),flush=True)
                    page.screenshot(path="desktop-console-replay-failure.png",full_page=True)
                    raise AssertionError(f"replay {size} bytes failed within {budget}s: {observed}")
                page.wait_for_timeout(25)
            assert observed["renderedBytes"]==size, f"replay end offset differs from fixture size: {observed}"
            expect(page.locator("#console-status")).to_contain_text("Ended")
            # Red VT span includes the split scalar and exact terminal marker.
            expect(page.locator("#console-terminal .xterm-rows .xterm-fg-1").filter(has_text=marker)).to_be_visible()
            assert page.locator("#console-terminal .xterm").count()==1
            results.append(dict(cycle=cycle,bytes=size,seconds=elapsed,budget_seconds=budget,baseline=before,sampled_peak=peak,
                                observed=observed,passed=True))
            select.select_option("")
            expect(page.locator("#console-terminal .xterm")).to_have_count(0)
            cdp.send("HeapProfiler.collectGarbage")
            closed.append(sample())
        # Compare the same 16 MiB workload after each pair of cycles. A
        # sustained increase beyond allocator noise is a failed regression.
        same=[closed[i] for i in (1,3,5)]
        for key,tolerance in (("heap_bytes",1024*1024),("working_set_bytes",16*1024*1024)):
            values=[m[key] for m in same]
            assert not (values[0]<values[1]<values[2] and values[2]-values[0]>tolerance),f"monotonic retained {key}: {values}"
        # Intercept actual browser-side clipboard/window calls while replaying
        # untrusted OSC sequences. No external URL or clipboard operation may occur.
        page.evaluate("""() => {
          window.pmTerminalEffects=[];
          window.pmOriginalOpen=window.open;
          if(navigator.clipboard){
            Object.defineProperty(navigator.clipboard,'writeText',{configurable:true,value:(...args)=>{window.pmTerminalEffects.push('clipboard');return Promise.resolve();}});
            Object.defineProperty(navigator.clipboard,'write',{configurable:true,value:(...args)=>{window.pmTerminalEffects.push('clipboard');return Promise.resolve();}});
          }
          window.open=(...args)=>{window.pmTerminalEffects.push('window');return null;};
        }""")
        external=[]
        def external_request(req):
            if urllib.parse.urlsplit(req.url).hostname=="example.invalid": external.append(req.url)
        page.on("request",external_request)
        select.select_option(partial_id)
        expect(page.locator("#console-status")).to_contain_text("partial")
        expect(rows).to_contain_text("PARTIAL_FIXTURE")
        assert not page.locator("#console-terminal a[href]").count()
        assert page.evaluate("window.pmTerminalEffects.length")==0 and not external
        page.remove_listener("request",external_request)
        page.evaluate("""() => {
          if(navigator.clipboard){delete navigator.clipboard.writeText;delete navigator.clipboard.write;}
          window.open=window.pmOriginalOpen;delete window.pmOriginalOpen;delete window.pmTerminalEffects;
        }""")
        page.emulate_media(color_scheme="dark",forced_colors="active",reduced_motion="reduce")
        page.set_viewport_size({"width":320,"height":844})
        assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
        page.screenshot(path="desktop-console-forced-colors.png",full_page=True)
        page.emulate_media(color_scheme="dark",forced_colors="none",reduced_motion="no-preference")
        page.set_viewport_size({"width":1100,"height":800})
        page.screenshot(path="desktop-console-dark.png",full_page=True)
        page.emulate_media(color_scheme="light")
        select.select_option("")
        expect(page.locator("#console-terminal .xterm")).to_have_count(0)
    finally:
        data=dict(method="CDP Performance.getMetrics and native renderer working set; sampled during visible restore; GC between cycles",profiles=results,closed=closed)
        Path("terminal-replay-metrics.json").write_text(json.dumps(data,indent=2),encoding="utf-8")
        print("Terminal replay measurements:",json.dumps(data),flush=True)
        cdp.detach();browser_cdp.detach()

def exit_monitor(page, proc):
    # The current preference is fetched asynchronously before the confirm
    # dialog. Keep Playwright's dispatcher running until the actual POST is
    # accepted instead of blocking Python immediately in process.wait().
    confirmations=[]
    def confirm(dialog):
        confirmations.append(dialog.type=="confirm" and dialog.message.startswith("Exit Process Monitor"))
        dialog.accept()
    page.once("dialog",confirm)
    with page.expect_response(lambda response: response.request.method=="POST"
            and urllib.parse.urlsplit(response.url).path=="/api/quit",timeout=10000) as accepted:
        page.get_by_role("button",name="Exit monitor").click()
    assert confirmations==[True], "expected the actual desktop exit confirmation"
    assert accepted.value.status==202, f"desktop exit rejected (HTTP {accepted.value.status})"
    assert accepted.value.json() is True
    assert proc.wait(timeout=15)==0


def action_scenario(page,root,path):
    """Configured actions end to end through the UI with persisted IDs only:
    editor, keyboard reorder, desktop/narrow controls, separate status,
    stopped-app gate, confirmation, stop and retained action history."""
    system=Path(os.environ["SystemRoot"])/"System32"
    folder=(root/"Actions ü").resolve()
    folder.mkdir()
    scripts={"ok":"@echo off\necho ACTION_OK_MARKER\nexit /b 0\n",
        "fail":"@echo off\necho ACTION_FAIL_MARKER\nexit /b 7\n",
        "gated":"@echo off\necho ACTION_GATED_MARKER\nexit /b 0\n",
        "wait":'@echo off\necho ACTION_WAIT_MARKER\n"'+str(system/"PING.EXE")+'" -n 60 127.0.0.1 >nul\n'}
    for name,text in scripts.items():(folder/(name+".bat")).write_text(text,encoding="utf-8")
    page.get_by_role("button",name="Applications",exact=True).click()
    expect(page.locator("#total")).to_have_text("0")
    page.get_by_role("button",name="Add application").click()
    page.locator('[data-key="name"]').fill("Action host")
    page.locator('[data-key="web_url"]').fill(":8188/ui")
    page.locator('[data-key="program"]').fill(str(system/"PING.EXE"))
    page.locator('[data-key="cwd"]').fill(str(system))
    for argument in ["-n","120","127.0.0.1"]:
        page.get_by_role("button",name="Add argument").click()
        page.locator("[data-arg]").last.fill(argument)
    page.locator('[data-key="autostart"]').check()
    items=page.locator(".action-item")
    add=page.get_by_role("button",name="Add action",exact=True)
    def configure(index,name,icon,script,gated=False):
        add.click()
        row=items.nth(index)
        expect(row.get_by_label("Action name")).to_be_focused()
        page.keyboard.type(name)
        row.get_by_label("Icon").select_option(icon)
        if script:
            row.get_by_label("Program (EXE, BAT, CMD, PS1, PY)").fill(str(folder/script))
            # The working directory follows the selected program.
            expect(row.get_by_label("Working directory")).to_have_value(str(folder))
            expect(row.get_by_text("Batch files cannot receive arguments directly.")).to_be_visible()
        if gated:
            row.get_by_label("Require managed app stopped").check()
            row.get_by_label("Ask before running").check()
        return row
    first=configure(0,"Gated cleanup","clean",None,True)
    # Client-side validation keeps the draft and names the incomplete action.
    page.get_by_role("button",name="Save application").click()
    expect(page.locator("#message")).to_contain_text("Action 1 (Gated cleanup): enter the program.")
    expect(page.locator("#editor-draft")).to_contain_text("Unsaved")
    first.get_by_label("Program (EXE, BAT, CMD, PS1, PY)").fill(str(folder/"gated.bat"))
    configure(1,"Succeed step","update","ok.bat")
    configure(2,"Fail step","download","fail.bat")
    configure(3,"Wait step","terminal","wait.bat")
    expect(page.locator(".action-item .action-title")).to_have_text(["Gated cleanup","Succeed step","Fail step","Wait step"])
    # Keyboard reorder: focus stays on the moved action's control.
    expect(page.get_by_role("button",name="Move Gated cleanup up")).to_be_disabled()
    page.get_by_role("button",name="Move Gated cleanup down").focus()
    page.keyboard.press("Enter")
    expect(page.get_by_role("button",name="Move Gated cleanup down")).to_be_focused()
    page.keyboard.press("Enter")
    page.keyboard.press("Space")
    expect(page.locator(".action-announce")).to_have_text("Gated cleanup moved to position 4 of 4.")
    expect(page.get_by_role("button",name="Move Gated cleanup up")).to_be_focused()
    expect(page.locator(".action-item .action-title")).to_have_text(["Succeed step","Fail step","Wait step","Gated cleanup"])
    page.get_by_role("button",name="Save application").click()
    host=page.locator("#processes article").filter(has_text="Action host")
    expect(host.get_by_role("heading",name="Action host")).to_be_visible(timeout=10000)
    expect(host.get_by_role("button",name="Open working folder",exact=True)).to_be_visible()
    web_link=host.get_by_role("link",name="Open Web UI")
    expect(web_link).to_be_hidden()
    configured=tomllib.loads(path.read_text(encoding="utf-8"))["process"]
    assert len(configured)==1
    actions=configured[0]["action"]
    assert [a["id"] for a in actions]==["succeed-step","fail-step","wait-step","gated-cleanup"],actions
    assert [a["icon"] for a in actions]==["update","download","terminal","clean"]
    assert actions[3]["requires_app_stopped"] and actions[3]["confirm_before_run"]
    assert not any(a["requires_app_stopped"] or a["confirm_before_run"] for a in actions[:3])
    assert all(a["args"]==[] and Path(a["cwd"])==folder for a in actions)
    # Persisted order is reloaded; a rename keeps the stable persisted ID.
    host.get_by_role("button",name="Edit",exact=True).click()
    expect(page.locator(".action-item .action-title")).to_have_text(["Succeed step","Fail step","Wait step","Gated cleanup"])
    expect(page.locator(".action-item details[open]")).to_have_count(0)
    page.locator(".action-item").first.locator("summary").click()
    page.locator(".action-item").first.get_by_label("Action name").fill("Succeed task")
    expect(page.locator("#editor-draft")).to_contain_text("Unsaved")
    page.get_by_role("button",name="Save application").click()
    expect(host.get_by_role("heading",name="Action host")).to_be_visible(timeout=10000)
    actions=tomllib.loads(path.read_text(encoding="utf-8"))["process"][0]["action"]
    assert [(a["id"],a["name"]) for a in actions][:1]==[("succeed-step","Succeed task")],actions
    # Desktop: exactly two inline actions, the rest in the Actions menu.
    inline=host.locator(".action-inline")
    expect(inline).to_have_count(2)
    expect(inline.nth(0)).to_be_visible()
    expect(inline.nth(1)).to_be_visible()
    expect(inline).to_have_text(["Succeed task","Fail step"])
    menu_button=host.get_by_role("button",name="Actions",exact=True)
    expect(menu_button).to_have_attribute("aria-haspopup","menu")
    menu=host.get_by_role("menu")
    menu_button.focus()
    page.keyboard.press("ArrowDown")
    expect(menu).to_be_visible()
    expect(menu_button).to_have_attribute("aria-expanded","true")
    visible=menu.get_by_role("menuitem")
    assert visible.evaluate_all("(n) => n.filter(x => x.getClientRects().length).map(x => x.textContent)")==["Wait step","Gated cleanup"]
    expect(menu.get_by_role("menuitem",name="Wait step")).to_be_focused()
    page.keyboard.press("ArrowDown")
    expect(menu.get_by_role("menuitem",name="Gated cleanup")).to_be_focused()
    page.keyboard.press("Escape")
    expect(menu).to_be_hidden()
    expect(menu_button).to_be_focused()
    # Narrow: every action is in the menu, without horizontal scrolling.
    page.set_viewport_size({"width":320,"height":800})
    expect(inline.nth(0)).to_be_hidden()
    expect(inline.nth(1)).to_be_hidden()
    menu_button.focus()
    page.keyboard.press("Enter")
    expect(menu).to_be_visible()
    assert visible.evaluate_all("(n) => n.filter(x => x.getClientRects().length).map(x => x.textContent)")==["Succeed task","Fail step","Wait step","Gated cleanup"]
    expect(menu.get_by_role("menuitem",name="Succeed task")).to_be_focused()
    page.keyboard.press("End")
    expect(menu.get_by_role("menuitem",name="Gated cleanup")).to_be_focused()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "action menu overflows at 320px"
    page.keyboard.press("Escape")
    expect(menu).to_be_hidden()
    expect(menu_button).to_be_focused()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "action controls overflow at 320px"
    page.set_viewport_size({"width":1100,"height":800})
    status=host.locator(".action-status")
    phase=host.locator(".phase")
    expect(phase).to_have_text("Stopped")
    # Action results are separate from the application status and last exit.
    host.get_by_role("button",name="Succeed task (action)").click()
    expect(status).to_have_text("Action Succeed task: succeeded · exit code 0",timeout=15000)
    expect(status).to_have_attribute("aria-live","polite")
    host.get_by_role("button",name="Fail step (action)").click()
    expect(status).to_have_text("Action Fail step: failed · exit code 7",timeout=15000)
    expect(phase).to_have_text("Stopped")
    expect(host.locator(".info > p.muted").first).to_contain_text("Last exit: —")
    # A running action disables the application's actions and editing; it
    # can be stopped on its own.
    menu_button.click()
    menu.get_by_role("menuitem",name="Wait step").click()
    expect(status).to_have_text("Action Wait step: running",timeout=15000)
    expect(host.get_by_role("button",name="Succeed task (action)")).to_be_disabled()
    expect(host.get_by_role("button",name="Edit",exact=True)).to_be_disabled()
    page.once("dialog",lambda dialog:dialog.accept())
    host.get_by_role("button",name="Stop action").click()
    expect(status).to_contain_text("Action Wait step: stopped",timeout=15000)
    expect(host.get_by_role("button",name="Stop action")).to_be_hidden()
    expect(host.get_by_role("button",name="Succeed task (action)")).to_be_enabled()
    # Stopped-app gate: confirmed, then rejected while the application runs.
    host.get_by_role("button",name="Start",exact=True).click()
    expect(phase).to_have_text("Running",timeout=10000)
    expect(web_link).to_be_visible()
    expect(web_link).to_have_attribute("href","http://127.0.0.1:8188/ui")
    expect(web_link).to_have_attribute("target","_blank")
    expect(web_link).to_have_attribute("rel","noopener noreferrer")
    prompts=[]
    def accept(dialog):
        prompts.append(dialog.message);dialog.accept()
    page.once("dialog",accept)
    with page.expect_response(lambda r:r.request.method=="POST" and r.url.endswith("/actions/gated-cleanup/run")) as rejected:
        menu_button.click()
        menu.get_by_role("menuitem",name="Gated cleanup").click()
    assert rejected.value.status==409
    assert len(prompts)==1 and "Gated cleanup" in prompts[0] and "Action host" in prompts[0],prompts
    expect(page.locator("#message")).to_contain_text("requires Action host to be stopped")
    expect(status).to_contain_text("Action Wait step: stopped")
    expect(phase).to_have_text("Running")
    page.once("dialog",lambda dialog:dialog.accept())
    host.get_by_role("button",name="Stop",exact=True).click()
    expect(host.get_by_role("button",name="Edit",exact=True)).to_be_enabled(timeout=10000)
    expect(web_link).to_be_hidden()
    # Declining the confirmation sends nothing.
    runs=[]
    def collect_run(req):
        if req.method=="POST" and "/actions/" in req.url: runs.append(req.url)
    page.on("request",collect_run)
    page.once("dialog",lambda dialog:dialog.dismiss())
    menu_button.click()
    menu.get_by_role("menuitem",name="Gated cleanup").click()
    expect(menu_button).to_be_focused()
    page.wait_for_timeout(500)
    assert not runs,runs
    page.remove_listener("request",collect_run)
    page.once("dialog",lambda dialog:dialog.accept())
    menu_button.click()
    menu.get_by_role("menuitem",name="Gated cleanup").click()
    expect(status).to_have_text("Action Gated cleanup: succeeded · exit code 0",timeout=15000)
    # Each run is its own retained session, labelled with action and parent
    # application, never the application's console.
    host_id=configured[0]["id"]
    sessions=[r for r in page.request.get(urllib.parse.urljoin(page.url,"/api/console/sessions")).json() if r["app_id"]==host_id]
    by_action=sorted(r.get("action_id") or "" for r in sessions)
    assert by_action==["","fail-step","gated-cleanup","succeed-step","wait-step"],by_action
    snapshot=next(p for p in page.request.get(urllib.parse.urljoin(page.url,"/api/processes")).json() if p["id"]==host_id)
    assert snapshot["action"]["id"]=="gated-cleanup" and snapshot["action"]["session"]
    host.get_by_role("button",name="View action output").click()
    expect(page.locator("#diagnostics-panel")).to_be_visible()
    expect(page.locator("#terminal-history")).to_have_value(snapshot["action"]["session"])
    expect(page.locator("#terminal-history option:checked")).to_contain_text("Action Gated cleanup · Action host")
    expect(page.locator("#console-terminal .xterm-rows")).to_contain_text("ACTION_GATED_MARKER",timeout=20000)
    page.get_by_role("button",name="Applications",exact=True).click()
    host.get_by_role("button",name="Console",exact=True).click()
    expect(host.locator("[data-console=terminal] .xterm-rows")).to_contain_text("127.0.0.1",timeout=10000)
    for marker in ("ACTION_OK_MARKER","ACTION_FAIL_MARKER","ACTION_GATED_MARKER","ACTION_WAIT_MARKER"):
        expect(host.locator("[data-console=terminal] .xterm-rows")).not_to_contain_text(marker)
    host.get_by_role("button",name="Console",exact=True).click()
    host.get_by_role("button",name="Duplicate",exact=True).click()
    expect(page.locator("#editor-panel")).to_be_visible()
    expect(page.locator("#editor-heading")).to_have_text("Add application")
    expect(page.locator('[data-key="name"]')).to_have_value("Action host (Copy)")
    expect(page.locator('[data-key="web_url"]')).to_have_value(":8188/ui")
    expect(page.locator('[data-key="autostart"]')).not_to_be_checked()
    expect(page.locator("#editor-draft")).to_contain_text("Unsaved")
    page.once("dialog",lambda dialog:dialog.dismiss())
    page.get_by_role("button",name="Back to applications").click()
    expect(page.locator("#editor-panel")).to_be_visible()
    page.get_by_role("button",name="Save application").click()
    copy_card=page.locator("#processes article").filter(has_text="Action host (Copy)")
    expect(copy_card.get_by_role("heading",name="Action host (Copy)")).to_be_visible(timeout=10000)
    expect(page.locator("#total")).to_have_text("2")
    both=tomllib.loads(path.read_text(encoding="utf-8"))["process"]
    assert len(both)==2
    orig,dup=both[0],both[1]
    assert orig["id"]!=dup["id"] and orig["autostart"] is True and dup["autostart"] is False
    assert dup["web_url"]==":8188/ui"
    assert len(dup["action"])==len(orig["action"])
    dup_action_ids=[a["id"] for a in dup["action"]]
    assert len(set(dup_action_ids))==len(dup_action_ids)
    assert set(dup_action_ids).isdisjoint(a["id"] for a in orig["action"])
    host_card=page.locator("#processes article").filter(has=page.get_by_role("heading",name="Action host",exact=True))
    host_card.get_by_role("button",name="Start",exact=True).click()
    expect(host_card.locator(".phase")).to_have_text("Running",timeout=10000)
    procs=page.request.get(urllib.parse.urljoin(page.url,"/api/processes")).json()
    orig_pid=next(p["root_pid"] for p in procs if p["id"]==orig["id"])
    assert orig_pid is not None
    expect(host_card.get_by_role("button",name="Move Action host up",exact=True)).to_be_disabled()
    expect(host_card.get_by_role("button",name="Move Action host down",exact=True)).to_be_enabled()
    expect(copy_card.get_by_role("button",name="Move Action host (Copy) up",exact=True)).to_be_enabled()
    expect(copy_card.get_by_role("button",name="Move Action host (Copy) down",exact=True)).to_be_disabled()
    copy_card.get_by_role("button",name="Move Action host (Copy) up",exact=True).focus()
    page.keyboard.press("Enter")
    expect(page.locator("#processes article h3")).to_have_text(["Action host (Copy)","Action host"],timeout=10000)
    expect(copy_card.get_by_role("button",name="Move Action host (Copy) up",exact=True)).to_be_disabled()
    expect(copy_card.get_by_role("button",name="Move Action host (Copy) down",exact=True)).to_be_focused()
    expect(host_card.get_by_role("button",name="Move Action host up",exact=True)).to_be_enabled()
    expect(host_card.get_by_role("button",name="Move Action host down",exact=True)).to_be_disabled()
    expect(host_card.locator(".phase")).to_have_text("Running")
    reordered_toml=tomllib.loads(path.read_text(encoding="utf-8"))["process"]
    assert [p["id"] for p in reordered_toml]==[dup["id"],orig["id"]],reordered_toml
    procs=page.request.get(urllib.parse.urljoin(page.url,"/api/processes")).json()
    assert [p["id"] for p in procs]==[dup["id"],orig["id"]],procs
    orig_snap=next(p for p in procs if p["id"]==orig["id"])
    assert orig_snap["phase"]=="running" and orig_snap["root_pid"]==orig_pid,orig_snap
    settings=page.request.get(urllib.parse.urljoin(page.url,"/api/settings")).json()
    candidate={k:settings[k] for k in ("instance","revision","port","network_access","debug","terminal_retention_mib","open_dashboard_on_launch","stop_managed_on_exit","process")}
    bumped=page.request.put(urllib.parse.urljoin(page.url,"/api/settings"),data=candidate)
    assert bumped.ok, bumped.text()
    with page.expect_response(lambda r:r.request.method=="PUT" and r.url.endswith("/api/settings")) as conflict:
        copy_card.get_by_role("button",name="Move Action host (Copy) down",exact=True).click()
    assert conflict.value.status==409
    expect(page.locator("#message")).to_contain_text("Settings changed")
    page.reload()
    expect(page.locator("#processes article h3")).to_have_text(["Action host (Copy)","Action host"],timeout=10000)
    copy_card.get_by_role("button",name="Move Action host (Copy) down",exact=True).click()
    expect(page.locator("#processes article h3")).to_have_text(["Action host","Action host (Copy)"],timeout=10000)
    expect(host_card.locator(".phase")).to_have_text("Running")
    page.once("dialog",lambda dialog:dialog.accept())
    host_card.get_by_role("button",name="Stop",exact=True).click()
    expect(host_card.get_by_role("button",name="Edit",exact=True)).to_be_enabled(timeout=10000)
    page.once("dialog",lambda dialog:dialog.accept())
    copy_card.get_by_role("button",name="Remove",exact=True).click()
    expect(page.locator("#total")).to_have_text("1",timeout=10000)
    page.once("dialog",lambda dialog:dialog.accept())
    host.get_by_role("button",name="Remove",exact=True).click()
    expect(page.locator("#total")).to_have_text("0",timeout=10000)
    print("Configured actions: editor, keyboard reorder, desktop/narrow controls, separate status, gate, confirmation, stop and history verified",flush=True)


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
    # Concurrent first activation: only one owner, second call must wait for a
    # verified published endpoint even with browser opening suppressed.
    contender=subprocess.Popen([str(exe)],env=env)
    try:
        path=root/"config.toml"
        lock=root/"monitor.lock"
        def ready():
            if proc.poll() is not None and contender.poll() is not None: raise AssertionError("both startup contenders exited")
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
        owner_pid=fixture_supervisor(root)[0]
        wait(lambda:tray_attached(root,proc.pid) or tray_attached(root,contender.pid))
        if tray_attached(root,contender.pid): proc,contender=contender,proc
        assert owner_pid not in (proc.pid,contender.pid) and contender.wait(timeout=10)==0, "concurrent activation failed"
        assert proc.poll() is None
        config=tomllib.loads(path.read_text(encoding="utf-8"))
        assert config["port"]==0 and "token" not in config and config.get("process",[])==[]
        assert config["network_access"] is False
        assert config["open_dashboard_on_launch"] is False and config["stop_managed_on_exit"] is False
        assert urllib.parse.urlsplit(url).port not in (0,8787)
        # Second invocation must not replace the first monitor or its configuration.
        assert subprocess.run([str(exe)],env=env,timeout=10).returncode==0
        assert proc.poll() is None
        with sync_playwright() as pw:
            browser=pw.chromium.launch(headless=True)
            errors=[]
            # The dashboard needs no credential: a plain URL connects directly.
            plain_page=browser.new_page(viewport={"width":1100,"height":800})
            try:
                plain_page.on("pageerror",lambda e: errors.append(str(e)))
                plain_page.goto(url.split("#")[0])
                expect(plain_page.locator("#dashboard")).to_be_visible(timeout=15000)
                expect(plain_page.locator("#connection")).to_have_text("Connected")
            finally:
                plain_page.close()
            page=browser.new_page(viewport={"width":1100,"height":800})
            page.on("pageerror",lambda e: errors.append(str(e)))
            terminal_requests=[];terminal_ended=[]
            def terminal_request(req):
                if req.url.endswith("/console"):terminal_requests.append(req)
            def terminal_end(req):
                if req.url.endswith("/console"):terminal_ended.append(req)
            page.on("request",terminal_request)
            page.on("requestfailed",terminal_end)
            page.on("requestfinished",terminal_end)
            page.goto(url.split("#")[0])
            expect(page.locator("#dashboard")).to_be_visible(timeout=15000)
            expect(page.locator("#total")).to_have_text("0")
            logo=page.locator("img.brand-mark")
            expect(logo).to_be_visible()
            expect(logo).to_have_js_property("complete",True)
            assert logo.evaluate("(img) => img.naturalWidth > 0"), "brand image failed to load"
            expect(page.locator('link[rel="icon"]')).to_have_attribute("href","/process-monitor.svg")
            asset=page.request.get(urllib.parse.urljoin(page.url,"/process-monitor.svg"))
            assert asset.ok and asset.headers["content-type"]=="image/svg+xml"
            assert asset.body() == (Path(__file__).resolve().parents[1]/"assets/process-monitor.svg").read_bytes()
            assert "#" not in page.url
            theme=page.locator("#theme")
            expect(theme).to_have_value("system")
            page.emulate_media(color_scheme="dark")
            assert page.locator("body").evaluate("(e) => getComputedStyle(e).backgroundColor")=="rgb(17, 19, 32)"
            theme.select_option("light")
            assert page.locator("body").evaluate("(e) => getComputedStyle(e).backgroundColor")=="rgb(245, 246, 250)"
            page.reload()
            expect(page.locator("#dashboard")).to_be_visible(timeout=15000)
            expect(theme).to_have_value("light")
            theme.select_option("system")
            page.emulate_media(color_scheme="light")
            assert page.locator("body").evaluate("(e) => getComputedStyle(e).backgroundColor")=="rgb(245, 246, 250)"
            page.set_viewport_size({"width":320,"height":800})
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "narrow dashboard overflow"
            page.set_viewport_size({"width":1100,"height":800})
            page.screenshot(path="desktop-empty.png",full_page=True)
            page.emulate_media(forced_colors="active", reduced_motion="reduce")
            theme.focus()
            page.keyboard.press("Tab")
            expect(page.locator("#show-processes")).to_be_focused()
            assert page.locator("#show-processes").evaluate("(e) => getComputedStyle(e).outlineStyle")=="solid", "forced-color keyboard focus missing"
            assert page.locator(".brand").evaluate("(e) => getComputedStyle(e,'::before').maskImage")!="none", "forced-color brand missing"
            page.emulate_media(forced_colors="none", reduced_motion="no-preference")
            # Exercise text enlargement separately from the 320px reflow check.
            page.evaluate("document.documentElement.style.fontSize='200%'")
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "enlarged dashboard text overflows"
            expect(page.get_by_role("button",name="Add application")).to_be_visible()
            page.evaluate("document.documentElement.style.removeProperty('font-size')")
            page.get_by_role("button",name="Add application").click()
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
            runtime=page.locator('[data-key="runtime"]')
            expect(runtime).to_be_hidden()
            script=appdir/"Script ü 雪.ps1"
            script.write_text("Write-Output 'UI_SCRIPT_OK'\nexit 0\n",encoding="ascii")
            page.get_by_role("button",name="Browse application…").click()
            choose_picker(owner_pid,"file",script)
            expect(program).to_have_value(str(script))
            expect(runtime).to_be_visible()
            expect(runtime).to_be_empty()
            page.get_by_role("button",name="Find installed interpreters").click()
            choices=page.get_by_role("combobox",name="Available interpreters")
            expect(choices).to_be_visible()
            ps51=system/"WindowsPowerShell"/"v1.0"/"powershell.exe"
            offered=choices.locator("option").evaluate_all("(options) => options.map(o => o.value)")
            matching=[value for value in offered if os.path.samefile(ps51,value)]
            assert len(matching)==1, f"expected one Windows PowerShell interpreter, got {offered!r}"
            choices.select_option(matching[0])
            page.get_by_role("button",name="Use selected interpreter").click()
            # Preserve the exact string explicitly selected in the editor.
            expect(runtime).to_have_value(matching[0])
            ps7=Path(os.environ["ProgramFiles"])/"PowerShell"/"7"/"pwsh.exe"
            page.get_by_role("button",name="Browse interpreter…").click()
            choose_picker(owner_pid,"runtime",ps7)
            expect(runtime).to_have_value(str(ps7))
            page.get_by_role("button",name="Browse interpreter…").click()
            choose_picker(owner_pid,"runtime")
            expect(runtime).to_have_value(str(ps7))
            page.locator('[data-key="name"]').fill("Direct script from UI")
            page.get_by_role("button",name="Save application").click()
            expect(page.get_by_role("heading",name="Direct script from UI")).to_be_visible()
            configured=tomllib.loads(path.read_text(encoding="utf-8"))["process"]
            assert len(configured)==1 and Path(configured[0]["program"])==script and Path(configured[0]["runtime"])==ps7
            page.get_by_role("button",name="Check other instances",exact=True).click()
            expect(page.get_by_text("No matching instance found",exact=False)).to_be_visible(timeout=8000)
            page.get_by_role("button",name="Start",exact=True).click()
            def script_done():
                response=page.request.get(urllib.parse.urljoin(page.url,"/api/processes"),timeout=4000)
                assert response.ok
                item=response.json()[0]
                assert item["phase"]!="failed",f"direct script UI launch failed: {item}"
                return item if item["phase"]=="exited" and item["editable"] else None
            assert wait(script_done)["last_exit"]==0
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Remove",exact=True).click()
            expect(page.locator("#total")).to_have_text("0")
            page.get_by_role("button",name="Add application").click()
            page.locator('[data-key="name"]').fill("Ping from UI")
            expect(runtime).to_be_hidden()
            page.get_by_role("button",name="Browse application…").click()
            choose_picker(owner_pid,"file",selected)
            expect(program).to_have_value(str(selected))
            expect(cwd).to_have_value(str(appdir))
            page.get_by_role("button",name="Browse application…").click()
            choose_picker(owner_pid,"file")
            expect(program).to_have_value(str(selected))
            page.get_by_role("button",name="Browse folder…").click()
            choose_picker(owner_pid,"folder",workdir)
            expect(cwd).to_have_value(str(workdir))
            page.get_by_role("button",name="Browse folder…").click()
            choose_picker(owner_pid,"folder")
            expect(cwd).to_have_value(str(workdir))
            cwd.fill("")
            page.locator('[data-key="program"]').fill(str(system/"PING.EXE"))
            expect(page.locator('[data-key="cwd"]')).to_have_value(str(system))
            page.locator('[data-key="cwd"]').fill(str(system))
            expect(page.locator('[data-key="cwd"]')).to_have_value(str(system))
            for argument in ["-n","120","127.0.0.1"]:
                page.get_by_role("button",name="Add argument").click()
                page.locator("[data-arg]").last.fill(argument)
            page.get_by_role("button",name="Add variable").click()
            page.locator("[data-env-name]").fill("PM_UI_TEST")
            page.locator("[data-env-value]").fill("Unicode 雪")
            page.screenshot(path="desktop-settings.png",full_page=True)
            page.get_by_role("button",name="Save application").click()
            expect(page.get_by_role("heading",name="Ping from UI")).to_be_visible(timeout=10000)
            page.get_by_role("button",name="Start",exact=True).click()
            expect(page.locator("#running")).to_have_text("1",timeout=10000)
            assert not terminal_requests and page.evaluate("typeof globalThis.Terminal")=="undefined", "terminal not lazy"
            assert not page.locator("#processes [data-console=terminal]").count(), "closed rows instantiated terminal controls"
            page.screenshot(path="desktop-smoke.png",full_page=True)
            theme.select_option("dark")
            page.screenshot(path="desktop-dashboard-dark.png",full_page=True)
            theme.select_option("system")
            page.reload()
            expect(page.locator("#running")).to_have_text("1",timeout=10000)
            page.get_by_role("button",name="Console",exact=True).click()
            expect(page.locator("#processes [data-console=status]")).to_contain_text("Live",timeout=10000)
            # The real xterm textarea is read-only and a keyboard action must
            # not send any input request or create another transport.
            input_requests=[]
            def collect_input(req):
                if req.method!="GET" and "/console" in req.url:input_requests.append(req.url)
            page.on("request",collect_input)
            textarea=page.locator("#processes [data-console=terminal] .xterm-helper-textarea")
            expect(textarea).to_have_js_property("readOnly",True,timeout=10000)
            textarea.focus()
            page.keyboard.type("PM_INPUT_MUST_NOT_BE_SENT")
            page.keyboard.press("Enter")
            assert not input_requests
            page.remove_listener("request",collect_input)
            rows=page.locator("#processes [data-console=terminal] .xterm-rows")
            expect(rows).to_contain_text("127.0.0.1",timeout=10000)
            prior=rows.text_content()
            page.wait_for_function("(prior) => document.querySelector(\'#processes [data-console=terminal] .xterm-rows\').textContent !== prior",arg=prior,timeout=10000)
            assert len(terminal_requests)==1,"unexpected duplicate stream"
            page.screenshot(path="desktop-console.png",full_page=True)
            # Keep two independent viewers alive across status refresh and
            # application-list reconciliation; closing one must not close the other.
            first_row=page.locator("#processes article").filter(has_text="Ping from UI")
            first_terminal=first_row.locator(".xterm").element_handle()
            first_button=first_row.get_by_role("button",name="Console",exact=True).element_handle()
            headers={}
            settings=page.request.get(urllib.parse.urljoin(page.url,"/api/settings"),headers=headers).json()
            candidate={k:settings[k] for k in ("instance","revision","port","debug","terminal_retention_mib","process")}
            candidate["process"]=[*settings["process"],{**settings["process"][0],"id":uuid.uuid4().hex,"name":"Parallel terminal","args":["-n","120","127.0.0.2"]}]
            response=page.request.put(urllib.parse.urljoin(page.url,"/api/settings"),headers=headers,data=candidate)
            assert response.ok, response.text()
            second_row=page.locator("#processes article").filter(has_text="Parallel terminal")
            second_row.get_by_role("button",name="Start",exact=True).click()
            second_row.get_by_role("button",name="Console",exact=True).click()
            # xterm.js pauses DOM rendering while a terminal does not intersect
            # the viewport (IntersectionObserver) and repaints once it does. The
            # second inline console opens below the first one, near the bottom
            # edge of the 1100x800 viewport, so look at it as a user would
            # (runs 49835431311 and 50091794446 had parsed bytes but blank rows).
            second_terminal=second_row.locator("[data-console=terminal]")
            box_before=second_terminal.bounding_box()
            second_terminal.scroll_into_view_if_needed()
            try:
                expect(second_row.locator(".xterm-rows")).to_contain_text("127.0.0.2",timeout=10000)
            except AssertionError:
                # Record the viewer, process and session state needed to
                # locate any remaining cause.
                status=second_row.locator("[data-console=status]").text_content()
                connection=second_row.locator("[data-connection]").first.get_attribute("data-connection")
                rows=page.request.get(urllib.parse.urljoin(page.url,"/api/processes"),headers=headers).json()
                sessions=page.request.get(urllib.parse.urljoin(page.url,"/api/console/sessions"),headers=headers).json()
                rendered=second_row.locator("[data-console=status]").get_attribute("data-rendered-bytes")
                second_id=next(r["id"] for r in rows if r["name"]=="Parallel terminal")
                captured=page.request.get(urllib.parse.urljoin(page.url,f"/api/processes/{second_id}/console/download"),headers=headers)
                print("Parallel terminal diagnostics:",json.dumps({"status":status,"connection":connection,"rendered_bytes":rendered,
                    "box_before_scroll":box_before,"box":second_terminal.bounding_box(),"viewport":page.viewport_size,
                    "captured":captured.status,"captured_bytes":repr(captured.body()[:600]) if captured.ok else captured.text()[:200],
                    "rows_text":second_row.locator(".xterm-rows").text_content()[:300],
                    "processes":[{k:r.get(k) for k in ("id","name","phase","root_pid","error")} for r in rows],
                    "sessions":[{k:x.get(k) for k in ("app_id","recording","bytes")} for x in sessions]}),flush=True)
                raise
            print("Parallel terminal position before scroll:",json.dumps({"box":box_before,"viewport":page.viewport_size}),flush=True)
            first_row.locator("[data-console=terminal]").scroll_into_view_if_needed()
            expect(first_row.locator(".xterm-rows")).to_contain_text("127.0.0.1")
            assert first_terminal.evaluate("(node) => node.isConnected")
            assert first_button.evaluate("(node) => node.isConnected")
            assert len(terminal_requests)==2
            # Saturate three viewer slots from the same origin. The fourth
            # viewer is refused, while export and ordinary control still work.
            capacity=page.evaluate("""async ({endpoint})=>{
              const abort=new AbortController();
              const signal=AbortSignal.any([abort.signal,AbortSignal.timeout(8000)]);
              const opts={signal,cache:'no-store'};
              try{
                const stream=await fetch(endpoint+'?capacity=third',opts);
                const [denied,status]=await Promise.all([
                  fetch(endpoint+'?capacity=denied',opts),fetch('/api/processes',opts)]);
                const sessions=await fetch('/api/console/sessions',opts).then(r=>r.json());
                const record=sessions.find(r=>endpoint.includes('/'+r.app_id+'/'));
                const grant=await fetch('/api/console/sessions/'+record.id+'/grant',{...opts,method:'POST'});
                const download=await fetch((await grant.json()).url,{signal});
                const bytes=(await download.arrayBuffer()).byteLength;
                return {stream:stream.status,denied:denied.status,control:status.status,export:download.status,bytes:bytes>0};
              }finally{abort.abort();}
            }""",{"endpoint":"/api/processes/"+settings["process"][0]["id"]+"/console"})
            assert capacity=={"stream":200,"denied":429,"control":200,"export":200,"bytes":True},capacity
            with page.expect_event("requestfailed",predicate=lambda req:req.url.endswith("/console"),timeout=10000):
                second_row.get_by_role("button",name="Console",exact=True).click()
            expect(first_row.locator(".xterm")).to_be_visible()
            page.once("dialog",lambda dialog:dialog.accept())
            second_row.get_by_role("button",name="Stop",exact=True).click()
            expect(second_row.get_by_role("button",name="Remove",exact=True)).to_be_enabled(timeout=10000)
            page.once("dialog",lambda dialog:dialog.accept())
            second_row.get_by_role("button",name="Remove",exact=True).click()
            expect(second_row).to_have_count(0,timeout=10000)
            assert first_terminal.evaluate("(node) => node.isConnected")
            with page.expect_event("requestfailed",predicate=lambda req:req.url.endswith("/console"),timeout=10000):
                page.get_by_role("button",name="Console",exact=True).click()
            assert not page.locator("#processes [data-console=terminal] .xterm").count(),"closed view retained terminal renderer"
            assert len(terminal_requests)==len(terminal_ended)==2,"closed view retained active stream"
            page.get_by_role("button",name="Console",exact=True).click()
            expect(page.locator("#processes [data-console=status]")).to_contain_text("Live",timeout=10000)
            expect(rows).to_contain_text("127.0.0.1",timeout=10000)
            assert len(terminal_requests)==3,"reopened view did not reconnect"
            # Headless Chromium may keep all tabs visible; exercise the real
            # application visibility handler with a controlled document property.
            with page.expect_event("requestfailed",predicate=lambda req:req.url.endswith("/console"),timeout=2000):
                page.evaluate("""() => {Object.defineProperty(document,'hidden',{configurable:true,value:true});
                    document.dispatchEvent(new Event('visibilitychange'));}""")
            expect(page.locator("#processes [data-console=terminal] .xterm")).to_have_count(0,timeout=2000)
            page.evaluate("""() => {delete document.hidden;
                document.dispatchEvent(new Event('visibilitychange'));}""")
            expect(rows).to_contain_text("127.0.0.1",timeout=10000)
            with page.expect_event("requestfailed",predicate=lambda req:req.url.endswith("/console"),timeout=2000):
                page.get_by_role("button",name="Console",exact=True).click()
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Stop",exact=True).click()
            expect(page.locator("#running")).to_have_text("0",timeout=10000)
            page.get_by_role("button",name="Console",exact=True).click()
            expect(page.locator("#process-panel")).to_be_visible()
            expect(page.locator("#processes [data-console=status]")).to_contain_text("Ended",timeout=10000)
            expect(page.locator("#processes [data-console=terminal] .xterm")).to_be_visible()
            expect(page.locator("#processes [data-console=terminal] .xterm-rows")).to_contain_text("127.0.0.1",timeout=10000)
            page.get_by_role("button",name="Diagnostics",exact=True).click()
            expect(page.locator("#processes [data-console=terminal]")).to_have_count(0)
            expect(page.locator("#diagnostic-log")).to_contain_text("settings saved")
            page.get_by_role("button",name="Applications",exact=True).click()
            expect(page.locator("#processes .console-toggle")).to_have_attribute("aria-expanded","true")
            expect(page.locator("#processes [data-console=status]")).to_contain_text("Ended",timeout=10000)
            # A temporary API outage releases viewers without losing the
            # user's expansion choice or enabling stale process controls.
            page.route("**/api/processes",lambda route:route.fulfill(status=503,body="temporary status failure"))
            expect(page.locator("#connection")).to_have_text("Disconnected",timeout=10000)
            expect(page.locator("#processes .xterm")).to_have_count(0)
            expect(page.locator("#processes article")).to_have_count(0)
            page.unroute("**/api/processes")
            expect(page.locator("#connection")).to_have_text("Connected",timeout=10000)
            expect(page.locator("#processes .console-toggle")).to_have_attribute("aria-expanded","true")
            expect(page.locator("#processes [data-console=status]")).to_contain_text("Ended",timeout=10000)
            page.get_by_role("button",name="Console",exact=True).click()
            page.get_by_role("button",name="Diagnostics",exact=True).click()
            page.locator("#show-about").click()
            expect(page.locator("#about-version")).to_contain_text("Version ")
            expect(page.locator("#about-license")).to_contain_text("MIT License")
            expect(page.locator("#about-dependencies")).to_contain_text("matchit")
            page.screenshot(path="desktop-about.png",full_page=True)
            page.locator("#show-diagnostics").click()
            expect(page.locator("#diagnostics-panel")).to_be_visible()
            expect(page.locator("#log-title")).to_have_text("Diagnostics")
            expect(page.locator("#diagnostic-log")).to_contain_text("settings saved")
            page.screenshot(path="desktop-diagnostics.png",full_page=True)
            page.get_by_role("button",name="Applications",exact=True).click()
            page.get_by_role("button",name="Edit",exact=True).click()
            expect(page.locator('[data-key="name"]')).to_have_value("Ping from UI")
            expect(page.locator("[data-env-name]")).to_have_value("PM_UI_TEST")
            expect(page.locator("[data-env-value]")).to_have_value("Unicode 雪")
            # Delayed failed navigation must preserve the editor and its draft.
            page.locator('[data-key="name"]').fill("Unsaved draft")
            def fail_navigation(route):
                if route.request.method=="GET":
                    route.fulfill(status=503,body="temporary load failure")
                else: route.continue_()
            page.route("**/api/settings",fail_navigation)
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Settings",exact=True).click()
            expect(page.locator("#message")).to_have_text("temporary load failure")
            expect(page.locator('[data-key="name"]')).to_have_value("Unsaved draft")
            expect(page.locator("#editor-draft")).to_contain_text("Unsaved")
            page.unroute("**/api/settings",fail_navigation)
            # Another tab writes a competing revision. The original form must
            # retain its draft on 409; no silent overwrite or implicit reload.
            second=browser.new_page(viewport={"width":1100,"height":800})
            second.goto(url)
            expect(second.locator("#dashboard")).to_be_visible(timeout=15000)
            second.get_by_role("button",name="Edit",exact=True).click()
            second.locator('[data-key="name"]').fill("Changed in second tab")
            second.get_by_role("button",name="Save application").click()
            expect(second.get_by_role("heading",name="Changed in second tab")).to_be_visible()
            page.get_by_role("button",name="Save application").click()
            expect(page.locator("#message")).to_contain_text("Settings changed")
            expect(page.locator('[data-key="name"]')).to_have_value("Unsaved draft")
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Discard / reload").click()
            expect(page.locator('[data-key="name"]')).to_have_value("Changed in second tab")
            # Delayed save leaves the full editor inert, not just the submit
            # button. Inspect the real DOM while the HTTP response is held.
            delayed=[]
            def delay_save(route):
                if route.request.method=="PUT": delayed.append(route)
                else: route.continue_()
            page.route("**/api/settings",delay_save)
            page.locator('[data-key="name"]').fill("Ping from UI")
            page.get_by_role("button",name="Save application").click()
            expect(page.locator("#dashboard")).to_have_attribute("inert","")
            expect(page.locator("#operation")).to_contain_text("Saving application")
            expect(page.locator("#dashboard")).to_have_attribute("inert","")
            # Playwright dispatches route callbacks on its owning thread.
            assert delayed, "PUT was not intercepted"
            assert len(delayed)==1
            delayed[0].continue_()
            expect(page.get_by_role("heading",name="Ping from UI")).to_be_visible()
            page.unroute("**/api/settings",delay_save)
            second.close()
            page.get_by_role("button",name="Settings",exact=True).click()
            page.locator("#debug").check()
            expect(page.locator("#open-dashboard-on-launch")).not_to_be_checked()
            page.locator("#open-dashboard-on-launch").check()
            expect(page.locator("#stop-managed-on-exit")).not_to_be_checked()
            page.locator("#stop-managed-on-exit").check()
            page.get_by_role("button",name="Save settings").click()
            expect(page.locator("#general-draft")).to_have_text("No unsaved changes")
            page.screenshot(path="desktop-general.png",full_page=True)
            page.get_by_role("button",name="Applications",exact=True).click()
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Remove",exact=True).click()
            expect(page.locator("#total")).to_have_text("0",timeout=10000)
            # Real BAT/ConPTY workload: write well beyond a pipe buffer with
            # no browser consumer, then replay native colors and cursor updates.
            terminal_script=root/"terminal-fixture.py"
            terminal_script.write_text(
                "import ctypes,sys,time\n"
                "k=ctypes.windll.kernel32\n"
                "k.GetStdHandle.restype=ctypes.c_void_p\n"
                "k.GetConsoleWindow.restype=ctypes.c_void_p\n"
                "ctypes.windll.user32.IsWindowVisible.argtypes=[ctypes.c_void_p]\n"
                "assert sys.stdout.isatty() and not ctypes.windll.user32.IsWindowVisible(k.GetConsoleWindow())\n"
                "k.GetConsoleMode.argtypes=[ctypes.c_void_p,ctypes.POINTER(ctypes.c_uint32)]\n"
                "k.SetConsoleMode.argtypes=[ctypes.c_void_p,ctypes.c_uint32]\n"
                "h=k.GetStdHandle(-11);mode=ctypes.c_uint32()\n"
                "assert k.GetConsoleMode(h,ctypes.byref(mode)) and k.SetConsoleMode(h,mode.value|4)\n"
                "for i in range(2500): print(f'{i:05d} '+('conpty output '*7))\n"
                "print('\\x1b[31mRED_MARKER\\x1b[0m',flush=True)\n"
                "print('PROGRESS 10%',end='',flush=True);time.sleep(.2)\n"
                "print('\\rPROGRESS 100%',flush=True)\n"
                "print('TERMINAL_DONE \\u00fc \\u96ea \\U0001f680',flush=True)\n",encoding="utf-8")
            batch=root/"terminal-fixture.bat"
            batch.write_text('@echo off\n"'+sys.executable+'" "'+str(terminal_script)+'"\nexit /b %errorlevel%\n',encoding="utf-8")
            page.get_by_role("button",name="Add application").click()
            page.locator('[data-key="name"]').fill("Terminal fixture")
            page.locator('[data-key="program"]').fill(str(batch))
            page.locator('[data-key="cwd"]').fill(str(root))
            page.get_by_role("button",name="Save application").click()
            expect(page.get_by_role("heading",name="Terminal fixture")).to_be_visible()
            before_streams=len(terminal_requests)
            page.get_by_role("button",name="Start",exact=True).click()
            # page.wait_for_function requires a synchronous predicate: a
            # Promise resolving to false is still truthy at its first poll
            # (Playwright #29132). Wait on the real HTTP result instead.
            headers={}
            processes=tomllib.loads(path.read_text(encoding="utf-8"))["process"]
            fixture=next(p for p in processes if p["name"]=="Terminal fixture")
            def exited_fixture():
                response=page.request.get(urllib.parse.urljoin(page.url,"/api/processes"),
                    headers=headers,timeout=4000)
                assert response.ok, f"process status HTTP {response.status}"
                row=next(p for p in response.json() if p["id"]==fixture["id"])
                assert row["phase"]!="failed", f"terminal fixture failed: {row}"
                return row if row["phase"]=="exited" and row["last_exit"]==0 else None
            completed=wait(exited_fixture,timeout=30)
            assert completed["active_processes"]==0 and completed["root_pid"] is None
            print("Observed fixture exit and finalized process tree",flush=True)
            assert len(terminal_requests)==before_streams,"closed console opened a stream"
            # Inspect the exact same latest stream before opening the real UI.
            # A finalized native state must never be published as Live.
            response=page.request.get(urllib.parse.urljoin(page.url,"/api/console/sessions"),headers=headers)
            assert response.ok
            session=next(r for r in response.json() if r["app_id"]==fixture["id"])
            assert session["recording"]=="complete",session["recording"]
            endpoint=urllib.parse.urljoin(page.url,"/api/processes/"+fixture["id"]+"/console")
            with urllib.request.urlopen(urllib.request.Request(endpoint,headers=headers),timeout=4) as response:
                status=latest_terminal_status(response,session["id"])
                print("Finalized fixture wire status:",status,flush=True)
                assert status.startswith("Ended"),status
            page.get_by_role("button",name="Console",exact=True).click()
            expect(page.locator("#processes [data-console=status]")).to_contain_text("Ended",timeout=10000)
            expect(page.locator("#processes [data-console=terminal] .xterm-rows")).to_contain_text("TERMINAL_DONE",timeout=20000)
            expect(page.locator("#processes [data-console=terminal] .xterm-rows")).to_contain_text("PROGRESS 100%")
            expect(page.locator("#processes [data-console=terminal] .xterm-rows")).not_to_contain_text("PROGRESS 10%")
            expect(page.locator("#processes [data-console=terminal] .xterm-rows .xterm-fg-1").filter(has_text="RED_MARKER")).to_be_visible()
            tools=page.locator("#processes [data-console=tools]")
            expect(tools).not_to_have_attribute("open","")
            tools.locator("summary").click()
            page.locator("#processes [data-console=search]").fill("TERMINAL_DONE")
            page.get_by_role("button",name="Find next").click()
            expect(page.locator("#processes [data-console=search-status]")).to_contain_text("Match in displayed row")
            expect(page.locator("#processes [data-console=follow]")).to_have_attribute("aria-pressed","false")
            page.get_by_role("button",name="Increase terminal text size").click()
            expect(page.locator("#processes [data-console=zoom-reset]")).not_to_have_text("100%")
            page.get_by_role("button",name="Reset terminal text size").click()
            expect(page.locator("#processes [data-console=zoom-reset]")).to_have_text("100%")
            tools.locator("summary").click()
            page.set_viewport_size({"width":320,"height":844})
            assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth"), "terminal page overflows at 320px"
            page.set_viewport_size({"width":1100,"height":800})
            page.screenshot(path="desktop-console-vt.png",full_page=True)
            # A failed connection must expose its distinct state and allow an
            # explicit reconnect without remounting the application row.
            console_endpoint="**/api/processes/"+fixture["id"]+"/console"
            page.route(console_endpoint,lambda route:route.fulfill(status=503,body="temporary stream failure"))
            page.get_by_role("button",name="Reconnect",exact=True).click()
            expect(page.locator("#processes .console-view")).to_have_attribute("data-connection","error")
            expect(page.locator("#processes [data-console=status]")).to_contain_text("HTTP 503")
            expect(page.locator("#processes .xterm")).to_have_count(0)
            page.unroute(console_endpoint)
            page.get_by_role("button",name="Reconnect",exact=True).click()
            expect(page.locator("#processes [data-console=terminal] .xterm-rows")).to_contain_text("TERMINAL_DONE",timeout=20000)
            response=page.request.get(urllib.parse.urljoin(page.url,"/api/processes/"+fixture["id"]+"/console/download"),headers=headers)
            assert response.ok
            transcript=response.body()
            assert len(transcript)>32768 and "TERMINAL_DONE \u00fc \u96ea \U0001f680".encode("utf-8") in transcript, "high-volume terminal transcript was truncated"
            page.get_by_role("button",name="Console",exact=True).click()
            page.once("dialog",lambda dialog:dialog.accept())
            page.get_by_role("button",name="Remove",exact=True).click()
            expect(page.locator("#total")).to_have_text("0",timeout=10000)
            persisted=tomllib.loads(path.read_text(encoding="utf-8"))
            assert persisted.get("process",[])==[] and persisted["debug"] is True and persisted["open_dashboard_on_launch"] is True and persisted["stop_managed_on_exit"] is True
            page.get_by_role("button",name="Diagnostics",exact=True).click()
            select=page.locator("#terminal-history")
            historic=select.locator("option").filter(has_text="Terminal fixture")
            expect(historic).to_have_count(1)
            select.select_option(historic.get_attribute("value"))
            expect(page.locator("#console-terminal .xterm-rows")).to_contain_text("TERMINAL_DONE",timeout=20000)
            # A removed identity with retained data may not silently become a
            # different application via the settings API.
            headers={}
            settings=page.request.get(urllib.parse.urljoin(page.url,"/api/settings"),headers=headers).json()
            candidate={k:settings[k] for k in ("instance","revision","port","debug","terminal_retention_mib","process")}
            candidate["process"]=[{**fixture,"name":"Unrelated application"}]
            response=page.request.put(urllib.parse.urljoin(page.url,"/api/settings"),headers=headers,data=candidate)
            assert response.status==400 and "identity" in response.text()
            action_scenario(page,root,path)
            assert not errors, errors
            # A narrow, dark dashboard/editor must stay within the viewport.
            page.get_by_role("button",name="Windows Service",exact=True).click()
            expect(page.locator("#service-state")).to_have_text("Not installed")
            expect(page.get_by_role("button",name="Install with LocalService")).to_be_disabled()
            expect(page.locator("#service-source")).to_contain_text("Administrators/SYSTEM")
            expect(page.locator("#service-source")).to_contain_text("No service will be installed from the current location.")
            page.screenshot(path="desktop-service-untrusted.png",full_page=True)
            page.get_by_role("button",name="Applications",exact=True).click()
            page.set_viewport_size({"width":390,"height":844})
            page.emulate_media(color_scheme="dark")
            page.get_by_role("button",name="Add application").click()
            expect(page.locator("#editor-panel")).to_be_visible()
            assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
            page.set_viewport_size({"width":320,"height":844})
            assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth"), "320px editor overflow"
            page.set_viewport_size({"width":390,"height":844})
            page.screenshot(path="desktop-narrow-dark.png",full_page=True)
            page.get_by_role("button",name="Back to applications").click()
            page.set_viewport_size({"width":1100,"height":800})
            page.emulate_media(color_scheme="light")
            # Don't record the secret URL in screenshots or console output.
            exit_monitor(page,proc)
            # A previously configured preferred port must not strand the desktop
            # when it is occupied, nor be silently rewritten during recovery.
            profiles,partial_id=seed_replay_profiles(root)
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
            expect(page.locator("#open-dashboard-on-launch")).to_be_checked()
            expect(page.locator("#stop-managed-on-exit")).to_be_checked()
            expect(page.locator("#port-status")).to_contain_text("unavailable at startup")
            measure_replay(page,browser,profiles,partial_id)
            assert not errors,errors
            exit_monitor(page,proc)
            # Keep the occupied-port fixture until the staging desktop has
            # bound a different port, leaving 8787 free for the actual service.
            # Actual service consent wiring needs a trusted operator-staged
            # copy of the exact tested EXE. The service-specific OS contracts
            # are independently owned by the native integration tests.
            assert os.environ.get("GITHUB_ACTIONS")=="true" and os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
            program_files=Path(os.environ["ProgramFiles"])
            product=program_files/"ProcessMonitor.Service"
            stage=program_files/("pm-ui-"+uuid.uuid4().hex)
            image=stage/"process-monitor.exe"
            assert not product.exists()
            assert subprocess.run(["sc.exe","query","ProcessMonitor"],capture_output=True).returncode==1060
            protected_object(stage)
            activation=None
            try:
                protected_object(image,exe.read_bytes())
                proc=subprocess.Popen([str(image)],env=env)
                staged_url=wait(ready)
                assert urllib.parse.urlsplit(staged_url).port != 8787
                blocker.close()
                page.goto(staged_url)
                expect(page.locator("#dashboard")).to_be_visible(timeout=15000)
                page.get_by_role("button",name="Windows Service",exact=True).click()
                expect(page.locator("#service-state")).to_have_text("Not installed")
                local=page.get_by_role("button",name="Install with LocalService")
                dedicated=page.get_by_role("button",name="Use dedicated account")
                expect(local).to_be_enabled()
                expect(dedicated).to_be_enabled()
                page.screenshot(path="desktop-service-trusted.png",full_page=True)
                def act(button,label,choice,credential_cancel=False):
                    button.click()
                    expect(page.locator("#operation")).to_contain_text("Waiting for native")
                    service_consent([image,product/"process-monitor.exe"],label,choice,credential_cancel)
                    expect(page.locator("#message")).to_contain_text("Native operation cancelled" if choice=="No" or credential_cancel else "Native operation completed",timeout=30000)
                act(local,"service-install-cancel","No")
                expect(page.locator("#service-state")).to_have_text("Not installed")
                act(dedicated,"service-dedicated-cancel","Yes",True)
                expect(page.locator("#service-state")).to_have_text("Not installed")
                act(local,"service-install-local","Yes")
                expect(page.locator("#service-state")).to_have_text("Stopped")
                expect(page.locator("#service-account")).to_contain_text("LocalService",ignore_case=True)
                expect(page.locator("#service-start-type")).to_contain_text("manual")
                expect(page.get_by_role("button",name="Start service")).to_be_enabled()
                expect(page.get_by_role("button",name="Stop service")).to_be_disabled()
                page.screenshot(path="desktop-service-installed.png",full_page=True)
                # Read only the disposable, administrator-protected fixture's
                # actual service credential. Never put it in a URL or capture.
                service_config=tomllib.loads((product/"data"/"config.toml").read_text(encoding="utf-8"))
                service_url=f"http://127.0.0.1:{service_config['port']}/"
                assert service_config["port"]==8787, "unexpected fresh service port"
                # Exercise the actual startup chooser against the installed,
                # stopped service; no silent service start on cancellation.
                activation=subprocess.Popen([str(image)],env=env)
                startup_choice(activation.pid,"Yes","startup-stopped-service-cancel")
                service_consent([image,product/"process-monitor.exe"],"startup-service-start-cancel","No")
                assert activation.wait(timeout=15)==0 and service_state()==1
                activation=subprocess.Popen([str(image)],env=env)
                startup_choice(activation.pid,"Yes","startup-stopped-service")
                service_consent([image,product/"process-monitor.exe"],"startup-service-start","Yes")
                assert activation.wait(timeout=35)==0
                assert service_state()==4
                # Running service choice must really open the native default
                # browser at the SCM-owned port, without a credential fragment.
                service_portal_activation(image,service_config["port"],env)
                def service_ready():
                    with urllib.request.urlopen(service_url,timeout=1) as response:
                        return response.status==200
                wait(service_ready)
                service_page=browser.new_page(viewport={"width":1100,"height":800})
                try:
                    service_page.on("pageerror",lambda e: errors.append(str(e)))
                    service_page.goto(service_url)
                    expect(service_page.locator("#dashboard")).to_be_visible(timeout=15000)
                    expect(service_page.locator("#quit")).to_be_hidden()
                    expect(service_page.locator("#total")).to_have_text("0")
                    service_page.locator("#theme").select_option("dark")
                    service_page.screenshot(path="service-dashboard-dark.png",full_page=True)
                    service_page.get_by_role("button",name="Add application").click()
                    expect(service_page.locator("#editor-panel")).to_be_visible()
                    expect(service_page.get_by_role("button",name="Browse application…")).to_have_count(0)
                    expect(service_page.get_by_role("button",name="Browse folder…")).to_have_count(0)
                    expect(service_page.get_by_role("button",name="Browse interpreter…")).to_have_count(0)
                    expect(service_page.get_by_role("button",name="Find installed interpreters")).to_have_count(0)
                    service_page.locator('[data-key="name"]').fill("Service card check")
                    service_page.locator('[data-key="program"]').fill(str(system/"PING.EXE"))
                    service_page.locator('[data-key="cwd"]').fill(str(system))
                    service_page.get_by_role("button",name="Save application").click()
                    expect(service_page.get_by_role("heading",name="Service card check")).to_be_visible(timeout=10000)
                    expect(service_page.get_by_role("button",name="Open working folder")).to_have_count(0)
                    service_page.once("dialog",lambda dialog:dialog.accept())
                    service_page.get_by_role("button",name="Remove",exact=True).click()
                    expect(service_page.locator("#total")).to_have_text("0",timeout=10000)
                    service_page.get_by_role("button",name="Settings",exact=True).click()
                    expect(service_page.locator("#startup-settings")).to_be_hidden()
                    expect(service_page.locator("#manual-launch-setting")).to_be_hidden()
                    expect(service_page.locator("#exit-policy-setting")).to_be_hidden()
                    expect(service_page.locator("#port")).to_have_value(str(service_config["port"]))
                    service_page.get_by_role("button",name="Windows Service",exact=True).click()
                    expect(service_page.locator("#service-controls")).to_be_hidden()
                    expect(service_page.locator("#service-setup")).to_be_hidden()
                    service_page.get_by_role("button",name="Diagnostics",exact=True).click()
                    expect(service_page.locator("#open-data")).to_be_hidden()
                    service_page.get_by_role("button",name="About",exact=True).click()
                    expect(service_page.locator("#about-version")).to_contain_text("Version ")
                    # Choosing Desktop again reuses its existing owner.
                    record=lock.read_bytes()
                    activation=subprocess.Popen([str(image)],env=env)
                    startup_choice(activation.pid,"No","startup-existing-desktop")
                    assert activation.wait(timeout=15)==0 and lock.read_bytes()==record
                    assert proc.poll() is None and service_state()==4
                    # Use the product's actual editor and TOML serializer.
                    # Appending [[process]] to a serialized empty process=[]
                    # would redefine the existing TOML key and trigger recovery.
                    page.get_by_role("button",name="Applications",exact=True).click()
                    page.get_by_role("button",name="Add application").click()
                    page.locator('[data-key="name"]').fill("Parallel check")
                    page.locator('[data-key="program"]').fill(str(system/"PING.EXE"))
                    page.locator('[data-key="cwd"]').fill(str(system))
                    for argument in ["-n","120","127.0.0.1"]:
                        page.get_by_role("button",name="Add argument").click()
                        page.locator("[data-arg]").last.fill(argument)
                    page.locator('[data-key="autostart"]').check()
                    page.locator('[data-key="restart_policy"]').select_option("on_failure")
                    page.get_by_role("button",name="Save application").click()
                    expect(page.get_by_role("heading",name="Parallel check")).to_be_visible()
                    expect(page.locator(".phase.stopped")).to_have_text("Stopped")
                    seeded=tomllib.loads(path.read_text(encoding="utf-8"))
                    assert seeded["port"]==8787 and len(seeded["process"])==1
                    assert seeded["process"][0]["autostart"] and seeded["process"][0]["restart_policy"]=="on_failure"
                    assert "autorestart" not in seeded["process"][0]
                    # Exit only the old desktop. Exercise clean activation while
                    # the service stays live and continues owning its port.
                    exit_monitor(page,proc)
                    page.close()
                    saved=path.read_bytes()
                    activation=subprocess.Popen([str(image)],env=env)
                    startup_choice(activation.pid,"Cancel","startup-cancel")
                    assert activation.wait(timeout=15)==0
                    assert path.read_bytes()==saved and service_state()==4
                    assert not lock.read_text(encoding="utf-8").strip(), "unexpected second monitor"
                    for login in ("--login","--login-dashboard"):
                        activation=subprocess.Popen([str(image),login],env=env)
                        assert activation.wait(timeout=15)==0
                        assert not lock.read_text(encoding="utf-8").strip()
                        assert path.read_bytes()==saved and service_state()==4
                    # Explicit parallel startup must leave the saved workload
                    # idle and preserve the exact product-generated configuration.
                    separate_config=saved
                    proc=subprocess.Popen([str(image)],env=env)
                    startup_choice(proc.pid,"No","startup-separate-desktop")
                    separate_url=wait(ready)
                    assert fixture_supervisor(root)[0]!=proc.pid
                    wait(lambda:tray_attached(root,proc.pid))
                    assert urllib.parse.urlsplit(separate_url).port != service_config["port"]
                    page=browser.new_page(viewport={"width":1100,"height":800})
                    page.on("pageerror",lambda e: errors.append(str(e)))
                    page.goto(separate_url)
                    expect(page.locator("#dashboard")).to_be_visible(timeout=15000)
                    expect(page.locator("#separate-session")).to_be_visible()
                    expect(page.locator("#running")).to_have_text("0")
                    expect(page.locator("#total")).to_have_text("1")
                    expect(page.locator(".phase.stopped")).to_have_text("Stopped")
                    # An ordinary refresh must not launch the configured workload.
                    page.reload()
                    expect(page.locator("#separate-session")).to_be_visible(timeout=15000)
                    expect(page.locator(".phase.stopped")).to_have_text("Stopped")
                    assert path.read_bytes()==separate_config and service_state()==4
                    page.get_by_role("button",name="Windows Service",exact=True).click()
                    expect(page.locator("#service-state")).to_have_text("Running")
                    assert not errors, errors
                    print("Installed-service startup choices, credential-free portal, separate desktop and silent login verified",flush=True)
                finally:
                    service_page.close()
                    command("sc.exe","stop","ProcessMonitor")
                    wait(lambda:service_state()==1)
                act(page.get_by_role("button",name="Remove service"),"service-remove","Yes")
                expect(page.locator("#service-state")).to_have_text("Not installed")
                exit_monitor(page,proc)
                print("Browser-triggered native service consent, credential cancellation, installation and removal verified",flush=True)
            finally:
                if activation is not None and activation.poll() is None:
                    activation.kill();activation.wait(timeout=10)
                if proc.poll() is None: proc.kill();proc.wait(timeout=10)
                cleanup_desktop_supervisor(root)
                if product.exists():
                    if subprocess.run(["sc.exe","query","ProcessMonitor"],capture_output=True).returncode!=1060:
                        subprocess.run([str(image),"uninstall-service"],check=True,timeout=40)
                    shutil.rmtree(product)
                shutil.rmtree(stage)
            browser.close()
        print("No-argument startup, automatic and occupied preferred ports, reopened instance and real browser CRUD passed")
    finally:
        blocker.close()
        if contender.poll() is None: contender.kill(); contender.wait(timeout=10)
        if proc.poll() is None: proc.kill(); proc.wait(timeout=10)
        cleanup_desktop_supervisor(root)
        if (root/"monitor.log").exists():
            print((root/"monitor.log").read_text(encoding="utf-8",errors="replace")[-2000:])

        if root.exists(): shutil.rmtree(root)

if __name__=="__main__": main()
