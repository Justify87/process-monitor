<p align="center"><img src="assets/process-monitor.svg" width="100" height="100" alt="Process Monitor logo"></p>
<h1 align="center">Process Monitor</h1>

<p align="center"><strong>Keep your Windows applications running.</strong><br>
Manage your local tools from one simple browser dashboard.</p>

<p align="center">Windows 10 / 11 · x64 · Standalone EXE · MIT</p>

<p align="center"><strong><a href="https://github.com/Justify87/process-monitor/releases">↓ Download for Windows</a></strong><br>
<a href="#quick-start">Quick start</a> · <a href="#access-from-other-devices">Other devices</a> · <a href="#windows-service">Windows service</a> · <a href="#help">Help</a></p>

The compact dashboard includes application controls, expandable live consoles and Light, Dark and System appearance options. Real dashboard captures are produced by [Windows validation](https://github.com/Justify87/process-monitor/actions/workflows/windows.yml) in the `desktop-ui-evidence` artifact.

## What it does

Keep ComfyUI, local servers and other background applications in one place.

- **One portable EXE** — no installer, separate runtime or manual configuration; just Windows and your installed browser.
- **Application control** — start, stop and restart EXE, BAT and CMD applications, PowerShell scripts (PS1) and Python scripts (PY) in a native background pseudoconsole; expand the read-only live Console directly in each application row; use Diagnostics for retained session history.
- **Duplicate protection** — by default, the monitor will not start an application that is already running, either as another managed entry or outside the monitor. See [Scripts and duplicate protection](#scripts-and-duplicate-protection).
- **Environment overrides** — optional process-local variables in desktop/foreground mode, without changing the monitor or other applications. Protected service mode rejects overrides; do not store credentials in application settings.
- **Automatic recovery** — choose **Never**, **On failure** (nonzero exit or a transient start error) or **Always**; at most five retries five seconds apart, reset after one minute of stable running.
- **System tray** — keep supervising when the browser is closed and launch at Windows sign-in if desired.
- **Optional Windows service** — run background workloads without a signed-in user.

## Quick start

1. Open [Releases](https://github.com/Justify87/process-monitor/releases) and download the Windows x64 **.exe** under Assets from the newest release (including previews). No source archive is needed.
2. Save the EXE in a permanent folder and double-click it. Process Monitor starts in the system tray; settings are created automatically. Open the dashboard from the tray or double-click the running EXE again. Enable **Open dashboard on manual launch** in Settings if you prefer automatic browser opening.
3. Click **Add application**. Enter a name, select the EXE, batch file or script and working directory, and add arguments if needed (one field per argument; not for BAT/CMD). For a script, also select its interpreter.
4. Click **Save application**, then **Start**.

To reopen the dashboard, double-click the running EXE again or use the tray icon. Use the labelled icon actions to restart, edit or remove an application; stop it before editing or removing it. **Exit Process Monitor** closes the tray. By default, active applications continue running in a background supervisor (the same EXE), including automatic recovery and console capture. Open the EXE again to reconnect to the same applications. In General settings, enable **Stop managed applications when Process Monitor exits** to terminate the owned application trees instead. Windows logoff/shutdown, stopping the protected Windows service, and exiting the foreground CLI mode still stop their owned applications. Force-ending only the tray does not terminate the supervisor; the saved stop preference applies to confirmed exits. After a confirmed keep-running exit, the supervisor closes automatically when the last application and any scheduled recovery have ended. If you force-end the tray instead, even an idle supervisor may remain available; reopen the EXE to reconnect. Ending the background supervisor itself (rather than the tray) terminates its owned applications. The dashboard remains available while the supervisor is running.

Native file and folder selection uses a temporary instance of the same executable, isolated from the background supervisor. Stopping or losing the background supervisor closes the picker without waiting for the dialog.

> [!NOTE]
> Releases are previews; real workloads, GPU access and login/logout behavior still need validation on your PC. The EXE is unsigned, so Windows may show a SmartScreen warning. Only run trusted downloads; a SHA-256 checksum is provided.

## Scripts and duplicate protection

**Scripts.** PS1 files run with the selected `powershell.exe` (Windows PowerShell 5.1) or `pwsh.exe` (PowerShell 7) using `-NoProfile -NonInteractive -File`; your execution policy stays in effect and is never bypassed. PY files run with the selected `python.exe`, for example from the project's `.venv`. Click **Find installed interpreters** to choose from installed or nearby interpreters, or enter the absolute path. The saved interpreter never changes automatically. If an application ships its own BAT/CMD launcher, prefer that launcher. In the protected service, Python runs in isolated mode and both engines need administrator-protected interpreter, module and startup paths; unsupported layouts are rejected with an explanation.

**Duplicate protection.** Before each start, the monitor checks whether the same application is already running: the same script (regardless of interpreter, arguments or path alias), the same batch launcher, or the same EXE with identical arguments. Other scripts using the same interpreter are not affected. A start is blocked, without automatic retries, when a match is running in another managed entry or outside the monitor, or when the check cannot be completed reliably. Use **Check other instances** on a stopped application to see the current result. The monitor never stops or adopts processes it did not start. To run intentional copies, for example on different ports, enable **Allow multiple instances** for those entries. Saving warns when two entries identify the same application.

**Child process (optional).** A batch file usually starts the real program and the monitor cannot know which one. While the application is running, open **Edit**, select **Detect from running application** and choose the long-running program, or enter it manually. Keep only the arguments that identify it (all listed arguments must appear in this order). The child process can be changed while the application keeps running; other changes require stopping it first.

The check covers processes of the same Windows user and session and is not a guarantee against starts made at the same moment by other tools.

## Automatic startup

| When should my applications start? | Setting |
| --- | --- |
| When I open Process Monitor | Enable **Start when monitor starts** for each application. |
| When I sign in to Windows | Also enable **Start Process Monitor when I sign in** in **Settings**. Opening the dashboard is optional. |
| At boot, even without sign-in | Set up the optional Windows service below. |

## Access from other devices

By default, the dashboard is only reachable on this PC (http://127.0.0.1). To open it from your phone, laptop or another PC in your home network or Tailscale network:

1. Open **Settings**, enable **Allow access from the local network** and keep a fixed port (the current port is suggested).
2. Save and restart Process Monitor. On the first start, Windows asks whether to allow Process Monitor through the firewall; allow it for private networks.
3. **Settings** then lists the addresses to open on the other device, for example `http://192.168.1.20:8787/` or `http://my-pc:8787/`. With Tailscale, the 100.x address and the MagicDNS name (`my-pc.<tailnet>.ts.net`) also work.

> [!WARNING]
> There is no sign-in. Every device that can reach this port has full control of Process Monitor, including adding and starting applications. Only enable network access on networks you trust and never expose the port to the internet.

Links from other websites cannot control the dashboard: requests from foreign websites and from unknown host names are rejected. A separate desktop session (see below) always stays local. Disable the setting and restart to return to local-only access. Network access uses IPv4 only. MagicDNS names are matched against the Windows computer name; if the machine has a different name in Tailscale, use its 100.x address.

Earlier versions protected the dashboard with a sign-in token. That sign-in has been removed: an old `token` entry in the configuration is ignored and dropped on the next save, and old dashboard links containing a token simply open the dashboard.

## Windows service

Normal desktop use does **not** require a service. Set one up only for unattended background workloads:

1. Exit the monitor. Copy the trusted EXE into a dedicated folder in **Program Files**. The folder and EXE must be owned by Administrators or SYSTEM and protected from ordinary-user writes. Check **Properties → Security → Advanced** if setup reports an untrusted source.
2. Double-click that copy, open the dashboard from the tray, select **Windows Service** and select **Install with LocalService**. Alternatively, use **Use dedicated account** with an existing local non-administrator account if your workload needs specific resources. Confirm the native Windows prompts.
3. Stop desktop-managed applications and disable duplicate startup. Click **Start service**. The service dashboard uses port 8787 unless an administrator changes it in the protected configuration shown in the service panel (normally C:\Program Files\ProcessMonitor.Service\data\config.toml).
4. Open http://127.0.0.1:8787 (or the configured port) to reach the separate service dashboard. Add applications manually; the service cannot display file pickers. Use administrator-protected local program paths, working directories and referenced files. Verify access under the selected account.
5. Enable each application's **Start when monitor starts** option as needed. Back in the desktop **Windows Service** panel, choose **Automatic startup** to start the service at boot.

Once the service is installed, double-clicking Process Monitor offers a choice: open the service dashboard (or explicitly request starting the stopped service), open the existing desktop monitor or start a separate desktop session, or cancel. A new separate desktop session uses an automatically chosen free port without changing your saved preference, and skips automatic application startup. Only start distinct workloads. Windows sign-in startup does not create another desktop supervisor while the service is installed; the optional dashboard startup opens the service portal only if it is running.

Desktop applications and credentials are not copied to the service. Setup starts with Manual startup. The same panel can stop or remove the service; removal retains its executable, configuration and logs. Keep both configurations private. Network access for the service is set in the service dashboard's own **Settings**. Windows shows no firewall prompt for services: an administrator allows the protected service EXE once under **Windows Defender Firewall → Allow an app through the firewall**.

## Help

| What happened? | What to do |
| --- | --- |
| Dashboard closed | Double-click the EXE or select **Open dashboard** in the tray. |
| Application fails to start | Check its path, working directory, interpreter and arguments; open **Console** and **Diagnostics**. |
| Start blocked as already running | Stop the other instance, or enable **Allow multiple instances** if copies are intended, then start again. |
| Need configuration or logs | See **Settings** for the data location or **Diagnostics → Open data folder** in desktop mode (normally %LOCALAPPDATA%\ProcessMonitor). |
| Other devices cannot connect | Check that network access is enabled and active in **Settings**, that you use one of the addresses listed there, and that the other device is in the same network or Tailscale network. If Windows' firewall prompt was declined, allow Process Monitor under **Windows Defender Firewall → Allow an app through the firewall**. |
| Need a different port | Change it in **Settings**, then restart. Desktop ports are automatic by default; services require a fixed port. |
| Updating or removing the desktop app | Exit first. Replace the EXE at the same path, or disable sign-in startup before deleting it. |

Service updates require an administrator to stop the service and explicitly replace the protected executable without weakening permissions or overwriting data. If a service cannot start because its port is occupied, an administrator must select a free nonzero port in its configuration while stopped.

**Limitations:** Stop and restart forcibly terminate the complete owned process tree. Running is process existence, not application health; a launcher that exits normally is not treated as proof that its child is healthy. Process Monitor works on this PC and, if enabled, in your local network, supervises applications it starts and is not a Task Manager or resource monitor. The read-only Console connects only while visible. Up to three terminal viewers and one independent transcript export are available across the monitor. Closing another viewer frees its slot; an export does not require closing a console. Expand the latest session directly in Applications, or choose a retained historical session in Diagnostics, including history of removed applications. Expand **Tools** in the console to search and copy displayed rows, adjust text zoom or download retained raw VT bytes. Follow, reconnect and full screen are directly accessible. Application output can contain secrets: export only to trusted locations. History retains up to 16 MiB per session, 128 session records and 256 MiB total by default; change the total quota (16–1024 MiB) in Settings, effective after restarting Process Monitor. Older eligible sessions are pruned; active or pinned sessions are not. Existing process-*.log files remain separate original downloads outside automatic pruning. The transcript is a retained ConPTY UTF-8/VT prefix, not an exact log of stdout/stderr calls; incomplete capture or history is indicated. Applications requiring interactive terminal input are not supported. Input is never simulated; a workload waiting for input may remain blocked until you stop or restart it. A native pseudoconsole needs Windows 10 version 1809 or later; independent GUI windows explicitly opened by applications are not hidden.

## Development & license

Build on Windows with stable Rust, MSVC and the Windows SDK:

~~~sh
cargo test --locked
cargo build --release --locked
~~~

Pull requests start as drafts. The full [Windows validation](https://github.com/Justify87/process-monitor/actions/workflows/windows.yml) runs when a pull request is ready for review (opened as ready or switched from draft) and on every push to `main`. During development, run it manually on your branch and narrow it with the `scope` and `test_filter` inputs to the step or test that failed; run the full suite once at the end. Smoke and screenshot outputs are written to the repository root, ignored by Git and uploaded only as CI artifacts. Releases are published only through the Release workflow, never by merging.

[Development rules](AGENTS.md) · [Product contract](.project/PRODUCT.md) · [Design contract](DESIGN.md) · [Decisions](.project/DECISIONS.md) · [CI & PR workflow](.project/WORKFLOWS.md) · [Release guide](docs/RELEASING.md)

[MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.txt)
