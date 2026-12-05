# Process Monitor

A small Windows 10/11 process supervisor in Rust. One executable, embedded local web UI, no Node, database, Docker or external service wrapper.

**v0.1 preview:** do not deploy until the Windows validation workflow passes. See .project/PLAN.md for evidence and outstanding acceptance checks.

## Features
- Start, stop and restart configured EXE, BAT and CMD entries.
- Native Windows Job Objects: atomic process-tree assignment, descendant tracking and kill-on-close.
- Root PID, active tree process count, uptime, last root exit code, launch/query errors.
- Optional autostart and automatic restart (5 retries, 5-second delay; budget resets after 60 seconds running).
- Process stdout and stderr appended to logs/process-ID.log.
- Localhost-only browser dashboard, token-protected API; native Windows service or foreground mode.

## Quick start (PowerShell)
1. Download the versioned Windows ZIP from [GitHub Releases](https://github.com/Justify87/process-monitor/releases) (or the package from a **successful** CI run) or build from source using stable Rust and the MSVC C++ Build Tools: cargo build --release --locked.
2. Extract into a permanent directory, e.g. C:\ProcessMonitor. Keep it separate from application directories.
3. Run:
```powershell
.\scripts\New-Config.ps1
notepad .\config.toml
.\process-monitor.exe run (Resolve-Path .\config.toml).Path
```

For a source build, the executable is at .\target\release\process-monitor.exe instead. Paste the token from config.toml into http://127.0.0.1:8787/. Press Ctrl+C to stop the monitor. Test each entry before installing as a service. Do not start a second supervisor or application instance on the same ports.

## Configuration
Copy config.example.toml or use New-Config.ps1 to generate a cryptographically random token. Each [[process]] section contains id (unique lowercase ASCII letters, digits and hyphens), name, absolute program, absolute cwd, optional args array (EXE only), autostart, autorestart. Paths can be TOML literal strings (single quotes) so backslashes need no escaping. Batch scripts use the system cmd.exe and cannot receive separate arguments in this version. Use a wrapper batch for arguments or environment setup. Changes take effect after restarting the monitor.

ComfyUI: point program to run_nvidia_gpu.bat and cwd to its portable directory. SmartGallery: point to run_smartgallery.bat and its directory. FileBrowser Quantum: use its actual executable and arguments/config path; do not assume the stock example matches your installation. If an app is already a Windows SCM service or scheduled task, stop it and disable its old autostart before bringing it under supervision. This version does not control pre-existing SCM services by name.

## Native service
From an elevated PowerShell after validating foreground mode:
```powershell
$credential = Get-Credential
.\scripts\Install-Service.ps1 -Executable .\process-monitor.exe -Config .\config.toml -Credential $credential -Automatic
Start-Service ProcessMonitor
Get-Service ProcessMonitor
Stop-Service ProcessMonitor
# Remove only the monitor's service registration:
.\scripts\Uninstall-Service.ps1
```

Use a dedicated non-administrator account with Log on as a service, access to the applications/model folders and the required environment. A Windows Hello PIN is not the account password. Grant the account read/execute rights to the EXE, config and batch files; modify rights only to required app data/logs. Restrict write permissions on executable, config, scripts, working directories and DLL/module paths to trusted administrators/operators. Do not run as LocalSystem for normal use. The install script registers but does not start the service. Start it explicitly after checking permissions. Service startup failures are best-effort recorded beside config.toml as config.error.log.

Windows services run in Session 0: no interactive GUI, no user-mapped network drives, potentially different PATH/profile/cache locations. GPU/driver access, prompts in BAT scripts, external process launchers and required app credentials must be tested on the actual PC. CI uses LocalSystem on a disposable runner and does not validate the dedicated account or the three actual apps. Test each under the intended account: start, stop, restart, unexpected exit, service stop/restart; verify the app port, logs, GPU and data integrity. ComfyUI's batch may end with pause; remove such interactive commands in a dedicated service wrapper. Do not blindly change the original script. Prefer direct foreground/server executables.

## Semantics and limitations
Running = a process in the job is alive, not necessarily application readiness. The root PID can become empty while children remain running. Exit code refers to the root process only. Stop/restart is forceful (TerminateJobObject), not a graceful database shutdown; save work and use only for apps that tolerate it. Restart waits for zero active processes and a signaled root handle. Service shutdown rejects new actions and waits up to 10 seconds for owned jobs; on timeout it reports failure and uses kill-on-close as fallback. This does not guarantee application data was flushed or all OS resources have been released. No takeover of existing processes, remote/LAN mode, TLS, browser log viewer, log rotation, CPU/RAM/GPU statistics or persistent run history. The config token is a local secret; never commit it. The API does not accept commands or paths from clients. Local malware and administrators remain outside the threat model.

Logs are append-only and may grow indefinitely during a single run. For a small private installation, check the logs directory and free disk space regularly. To archive logs, stop the corresponding process in the dashboard, wait for Stopped, then run e.g. `Move-Item .\logs\process-comfyui.log .\logs\process-comfyui.old.log -Force` from the configuration directory; the next start creates a fresh log. Delete old archives when no longer needed. Do not truncate files while a process is writing. Automatic rotation is deliberately out of scope. Do not expose the port via reverse proxy or port forwarding. A local app or browser extension that obtains the token can operate the supervisor.

## Development
Windows stable toolchain: cargo test --locked, cargo build --release --locked. The Windows workflow runs unit tests and real process-tree, API and service lifecycle smoke tests. Cargo.lock is committed and CI uses --locked for tests and release builds. Update dependencies deliberately with cargo update and review the lockfile diff.

Release procedure: [Release guide](https://github.com/Justify87/process-monitor/blob/main/docs/RELEASING.md). Check the executable version with `process-monitor.exe --version`.

Architecture and reviews: .project/GOAL.md, .project/PLAN.md, .project/reviews/.
