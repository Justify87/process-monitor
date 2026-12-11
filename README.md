# Process Monitor

A small native Windows 10/11 x64 process supervisor. One EXE, embedded browser interface, no installer, PowerShell, Python, Node, database or external service wrapper needed at runtime.

## Get started

1. Download the Windows EXE from [GitHub Releases](https://github.com/Justify87/process-monitor/releases) (or the executable from a successful CI artifact).
2. Put it in a permanent directory and double-click it. The default browser opens automatically. If it is Microsoft Edge, Process Monitor supplies `--no-first-run` to avoid its initial setup wizard; no browser policy or default-app settings are changed.
3. Choose **Add application**, choose or enter the application's executable or BAT/CMD path and working directory, optionally add individual arguments and enable autostart/automatic restart.
4. Save, then Start. Use Edit on an application to change it, or Settings for the monitor’s own preferences. Stop an application and cancel scheduled restarts before editing or removing it. Saves are scoped to the current editor and reject stale revisions.

The first run creates a randomly authenticated local configuration in the Windows LocalAppData known folder (`ProcessMonitor\config.toml`), plus `monitor.log` and per-process logs. The default dashboard port is automatic (configuration value 0). An existing nonzero desktop port remains a preference; if unavailable at startup, the monitor uses a free loopback port for that session without overwriting the preference. Settings displays the active endpoint. Windows service mode requires a fixed nonzero port and never silently falls back. Changes to dashboard port and managed-application autostart apply on the next monitor start. Closing the browser does not stop applications. The Windows notification area has Open dashboard, Settings, Diagnostics and Exit Process Monitor. Exit requests stop all managed trees; the tray disappears when cleanup finishes. Double-click the EXE again to reopen the running dashboard. Do not copy tokens or configuration to public locations. If the configuration is invalid, desktop startup offers an explicit backup-and-reset, opening the configuration folder, or cancelling without changes. Do not edit the file externally while the monitor is running; use Settings instead.

The browser receives a random per-run access token in the URL fragment (not a server request), removes it from the visible URL, and keeps it in tab session storage. This automatic credential expires when the monitor stops; the configuration token is only needed for explicit/manual authentication. The active endpoint is recorded in the user-protected lock file while running. The API requires the token and checks local Host/Origin. This is a local tool, not a remote administrator; malware under the same user account is outside the threat model.

Own Windows login startup is optional and disabled by default. Enable it under Settings; the dashboard stays closed on login unless explicitly selected. Registration is shown from the actual current-user Run value and does not guarantee Windows will execute it on every login.

## Protected service installation (administrator)

Service setup requires an explicitly administrator-protected source EXE, for example a trusted copy placed in Program Files. Do not install the service directly from Downloads. `process-monitor.exe install-service` provisions a separate protected image and private data directory under the Windows Program Files known folder (`ProcessMonitor.Service`), with LocalService read/execute on the image and modify access only to its data. It registers Manual start; no automatic workload migration. An optional absolute, administrator-protected TOML import receives a new service access token; retained service data is never overwritten. Stop the previous supervisor/workloads before configuring or starting the service. Only trusted local non-reparse application paths and working directories are accepted; review the application-specific meaning of its arguments and dependencies. `uninstall-service` stops and removes only the matching protected registration and retains its files.

## Diagnostics

Open **Diagnostics** in the UI for recent monitor events, including startup, configuration saves, process launches, exits and failures. The `monitor.log` file is written by tracing/tracing-subscriber; size-based rotation during operation keeps a current and previous file of at most 2 MiB each. Unavailable monitor diagnostics are reported in the dashboard without stopping supervision. Enable Verbose diagnostics in Settings (applies after restart), or set PM_LOG=debug (or trace) before launching. Each application has a Logs button for recent stdout/stderr. A startup error is shown in a Windows dialog instead of silently closing. Per-application stdout/stderr is in `logs\process-ID.log`; logs are append-only and should be archived while the process is stopped.

## Optional native Windows service

Normal desktop operation requires no administrator rights. Service mode remains explicit because Windows services run in Session 0 under a different account. Advanced users can register the same EXE from an elevated command prompt using `process-monitor.exe install-service C:\ProtectedDirectory\config.toml`, then grant LocalService read/execute access to the EXE and application paths, read/write access to the protected configuration and log directory, and start it in Windows Services. Keep executable/config/application paths writable only by trusted operators and the required service account. The installer uses LocalService, not LocalSystem, and registers manual startup. Use `process-monitor.exe open C:\ProtectedDirectory\config.toml` as an authorized user to open its running dashboard; `process-monitor.exe uninstall-service` stops and removes the registration. It retains data. Service mode does not launch a browser or expose UI quit. GPU access, network drives, batch pauses and application data integrity must be verified under the real service account.

Explicit foreground operation: `process-monitor.exe run C:\absolute\config.toml`. A missing config is created. Version: `process-monitor.exe --version`. For explicit headless operation use `run` with the configuration path. `PM_NO_BROWSER=1` suppresses automatic browser launch for isolated desktop validation; the desktop tray remains available.

## Behavior and limitations

Native Windows Job Objects own complete launched process trees. Start/stop/restart, capped recovery, live status and logs are retained. Stop/restart is forceful, not application-specific graceful shutdown. Running means a process exists, not readiness. No adoption of already-running apps or existing SCM services. No remote access, online updates, health checks or resource metrics. EXE files are not Authenticode-signed. Preview until actual application and GPU validation on the target machine is complete.

## Development

Windows Rust stable: cargo test --locked, cargo build --release --locked. CI uses Python standard-library smoke tests and packaging, plus a pinned Playwright Chromium browser test; Python is not shipped with or required by the app. Release procedure: [Release guide](docs/RELEASING.md). See [development rules](AGENTS.md) and [product contract](.project/PRODUCT.md) for development and intended behavior; this README describes the current implementation.
