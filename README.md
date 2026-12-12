<h1 align="center">Process Monitor</h1>

<p align="center"><strong>Keep your Windows applications running.</strong><br>
Start, stop, restart and supervise your local tools from one simple browser dashboard.</p>

<p align="center">Windows 10 / 11 · x64 · Standalone EXE · MIT</p>

<p align="center"><strong><a href="https://github.com/Justify87/process-monitor/releases">↓ Download for Windows</a></strong><br>
<a href="#quick-start">Quick start</a> · <a href="#windows-service">Windows service</a> · <a href="#help--troubleshooting">Help</a></p>

![Process Monitor dashboard showing a running test application, live status and process controls](docs/images/dashboard.png)

*The real dashboard with a sample application from automated Windows testing.*

## What it does

Keep tools such as ComfyUI, local servers and background scripts in one place instead of managing separate terminal windows.

- **One portable EXE:** no installer, separate runtime or manual configuration required. Uses your installed browser.
- **Application control:** start, stop and restart EXE, BAT and CMD applications; view their status and logs.
- **Automatic recovery:** optionally restart an application after it exits and start it when the monitor starts.
- **System tray:** keep supervision running with the browser closed; optionally launch at Windows sign-in.
- **Optional Windows service:** supervise background applications even when nobody is signed in.

## Quick start

1. Open [Releases](https://github.com/Justify87/process-monitor/releases) and download the Windows x64 **.exe** under Assets from the newest published release (including previews). You don't need the source archives.
2. Save it in a folder where you want to keep it, then double-click it. Your browser opens the dashboard and the configuration is created automatically.
3. Click **Add application**. Enter a name, select the application's EXE or batch file and its working directory. Add arguments if needed (one field per argument, EXE only).
4. Enable **Start when monitor starts** or **Restart automatically after exit** if desired. Click **Save application**, then **Start**.

<details>
<summary>Show the application editor</summary>

![Application editor showing executable selection, working directory, arguments and automatic restart options](docs/images/add-application.png)

*Example from the Windows test suite; replace the test program and arguments with your own.*

</details>

To reopen the dashboard, double-click the EXE again or use the Process Monitor icon in the Windows notification area. Closing the browser does **not** stop supervision. To change or remove an application, stop it first. To exit the monitor and stop all its applications, choose **Exit Process Monitor** in the tray.

> [!NOTE]
> Releases are currently previews and the executable is unsigned. Windows may show a SmartScreen warning. Only run a download you trust from this repository; the release also includes a SHA-256 checksum for integrity verification.

## Choose how it starts

| I want my applications to run… | Use |
| --- | --- |
| Whenever I open Process Monitor | Enable **Start when monitor starts** for each application. |
| Automatically after I sign in to Windows | Also enable **Start Process Monitor when I sign in** in **Settings**. The dashboard can stay closed. |
| Even before sign-in or after sign-out | Use the optional **Windows Service** mode below. |

These are separate options. You do not need a Windows service for normal desktop use.

## Windows service

Use this mode for unattended background workloads. Administrator approval is required for setup and service management.

1. Exit the desktop monitor. Place the trusted EXE in a protected folder, for example a dedicated folder inside Windows **Program Files**. The folder and EXE must be owned by Administrators or SYSTEM and not writable by ordinary users. In File Explorer, check **Properties → Security → Advanced** if setup reports an untrusted source. Do not install directly from Downloads.
2. Open that copy normally, go to **Windows Service** and choose **Install with LocalService**. If your application needs its own user-specific files or resources, choose **Use dedicated account** instead and supply an existing local non-administrator account. Confirm the native Windows prompts.
3. Stop desktop-managed workloads and disable their duplicate startup options before starting the service. Desktop and service configurations are separate; applications are not copied automatically.
4. Click **Start service**. Using an administrator-elevated text editor, open the protected configuration at the path shown in the service panel (normally C:\Program Files\ProcessMonitor.Service\data\config.toml). Read its port and token without changing the file or its permissions. Open **http://127.0.0.1:8787** in your browser (or the configured port), then enter the service token to unlock its dashboard.
5. Add the applications in that separate dashboard using trusted local paths. Enter paths manually; the service cannot show a file picker. Enable their startup options as needed and verify they run under the chosen account, including any GPU or network access.
6. In the desktop **Windows Service** panel, choose **Automatic startup** if the service should start at boot. Use **Stop service** or **Remove service** there when needed. Removal retains the service executable, settings and logs.

The initial service startup type is Manual. The service has no tray or browser of its own. Its dashboard is local-only, just like desktop mode. Keep the token and configuration private.

## Help & troubleshooting

| What happened? | What to do |
| --- | --- |
| Dashboard closed or won't open | Double-click the EXE again or select **Open dashboard** in the tray. Check the tray's hidden icons. |
| An application won't start or keeps exiting | Verify its executable, working directory and arguments. Open **Logs** for application output and **Diagnostics** for supervisor errors. |
| I need to find my configuration or logs | Open **Settings** for the data location or **Diagnostics → Open data folder** in desktop mode. Normally this is the ProcessMonitor folder under %LOCALAPPDATA%. |
| I want to change the dashboard port | Use **Settings** and restart the monitor. Desktop mode uses an automatic port by default; service mode requires a fixed port. |
| I want to update or remove the app | In desktop mode, exit before replacing the EXE in the same location. Disable sign-in startup before deleting it. For service updates, stop the service and have an administrator explicitly update the protected executable; preserve permissions and data. |

**Good to know:** stop and restart forcibly terminate the complete owned process tree. Running means a process exists, not that the application is healthy. This is a local supervisor for applications it launches, not a general Task Manager, remote administration tool or health/resource monitor. Application output logs are append-only; archive them while the application is stopped.

## Development & license

Build on Windows with stable Rust (MSVC toolchain and Windows SDK):

~~~sh
cargo test --locked
cargo build --release --locked
~~~

For contributor and release details, see [development rules](AGENTS.md), the [product contract](.project/PRODUCT.md) and [release guide](docs/RELEASING.md). The [Windows CI](https://github.com/Justify87/process-monitor/actions/workflows/windows.yml) validates the packaged executable and its browser and native desktop interfaces.

[MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.txt)
