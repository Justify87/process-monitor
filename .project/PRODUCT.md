# Product Contract — Process Monitor

**Target:** Single portable native Windows 10/11 x64 Rust EXE with embedded browser dashboard (local + optional LAN/Tailscale), interactive per-user tray mode, and optional native SCM service mode.
**Index:** `§1 Lifecycle & Tray` | `§2 Processes, ConPTY & Config` | `§3 Service & Security` | `§4 Diagnostics & Packaging` | `§5 Non-Goals`

---

## §1 User Experience & Lifecycle
- **Zero-install startup:** Double-click launch, no installer/scripts/runtimes, zero visible monitor console. First launch creates safe user config and starts in tray without opening browser; cold manual dashboard open is opt-in and separate from Windows logon autostart.
- **Single-instance coordination:** Verified exclusive owner + bounded activation coordination. Second manual launch activates existing monitor. Departing tray lock does not count as an attached client.
- **Process separation:** Tray process owns Explorer integration/UI only; background supervisor owns config, API, Jobs, and ConPTY (independent window procedures/message loops). Tray remains responsive during bounded local API calls and survives Explorer restarts/browser close.
- **Native STA file/folder picker:** Delegated to a transient same-EXE STA host inside an atomically assigned kill-on-close Job Object. Has *only* the result pipe (no config/API/terminal/workload authority, same user identity). Supervisor owns lifetime and terminates it on cancel/shutdown; never run modal dialogs on supervisor thread.
- **Browser launch:** Respect default HTTP browser (`--no-first-run` when Microsoft Edge); do not alter browser associations.
- **Service-installed desktop activation:** Show native choice before creating desktop owner: (1) open service dashboard (start stopped service only via explicit native UAC consent), (2) open existing desktop owner, (3) start isolated desktop session on OS-assigned free port (leaves saved port intact, all apps idle, persistent duplicate-workload warning), or (4) cancel. Discover service listener via verified SCM process identity—never hardcode port `8787`. Silent login activation never spawns a second desktop monitor when service is installed.
- **Autostart & exit:** Own Windows logon autostart is opt-in/silent, separate from managed-app autostart and SCM start. Explicit exit protects dirty edits and truthfully reports shutdown.

## §2 Process Ownership, Isolation & Config
- **ConPTY execution (Win10 1809+):** Run EXE directly; BAT/CMD via system `cmd.exe`; PS1 via confirmed absolute `powershell.exe -NoProfile -NonInteractive -File` (respect execution policy); PY via confirmed absolute `python.exe` (`-I` isolated mode in protected service). No `PATH`/alias/association lookup, no silent runtime switch, no visible console host, no interactive web shell.
- **Job Objects & lifecycle:** Windows Job Objects own entire process trees from creation (no breakaway/orphans/overlapping generations, no foreign process adoption). States: `starting`, `stopped`, `running`, `stopping`, `failed`, `restart_wait` (report root PID, active tree count, last exit code—never app health). Stop/restart is forceful. Explicit stop cancels queued restarts.
- **Exit & shutdown semantics:** Desktop exit keeps active/queued workloads running by default (saved option to stop all immediately). Reopening attaches without restarting workloads. Confirmed exit shuts down supervisor once active/queued workloads reach zero (including open picker). Tray crash/kill is not a confirmed exit. Supervisor shutdown blocks new ops, cancels retries/pickers, drains accepted HTTP responses within bound, kills owned trees, and reports outcome.
- **Instance guard (default ON):** Block start (no auto-retry) if app is active/in-flight in supervisor, definitely/possibly running externally in user/session, or discovery fails. Identity: EXE + exact args; BAT/CMD path; script entry path; plus optional user-confirmed child process (EXE + ordered arg tokens, learned or manual, editable while running). Read-only observation on launch/request only.
- **Restart policy:** `never` | `on_failure` | `always` (treat unknown exit codes honestly).
- **TOML configuration:** Atomic writes, exclusive ownership, backup/reset recovery on corrupt data. Reject active/queued edits that require stop; preserve running entries. Desktop/foreground allows case-insensitive validated Unicode env overrides; protected SCM mode rejects arbitrary env overrides. Automatic free port by default in desktop; fixed nonzero port required for service mode or LAN access.

## §3 Windows Service (SCM) & Security
- **SCM management:** Native install/start/stop/shutdown/start-type/remove with explicit UAC elevation, least privilege, dedicated non-admin account option, separate protected storage, and app-owned minimum ACLs. Uninstall preserves data by default. No Session 0 GUI/tray.
- **Network & browser security:** Unauthenticated plain HTTP dashboard/API. Loopback-only by default; explicit persisted toggle binds all interfaces (including Tailscale) with plain full-control warning and native Windows Firewall consent.
- **DNS rebinding & CORS protection:** Accept only `Host` headers matching IP literals, `localhost`, or this machine's hostnames (including Tailscale MagicDNS); reject cross-origin requests.
- **Data hygiene:** No passwords/secrets in browser, CLI args, logs, or repo artifacts. Same-user malware is out of scope.

## §4 Diagnostics, Terminal Viewer & Distribution
- **Read-only terminal viewer:** Per-row expandable xterm.js viewer (max 3 concurrent viewers + 1 export/download grant, preserving control API capacity). UTF-8/VT, latest-session follow + retained history (including removed apps), event-driven streaming *only* while visible. Capture runs independently of viewers; surface gaps/truncation explicitly.
- **Retention quotas:** Contiguous prefix <= 16 MiB/session; total managed quota 256 MiB default (configurable 16–1024 MiB), max 128 session records. Prune oldest finalized unpinned sessions first. Preserve legacy `process-*.log` outside quota for raw export. Keep supervisor logs separate. Warn before raw export (may contain secrets). Interactive stdin prompts are unsupported (blocked prompts remain visible until stopped).
- **Single-binary delivery:** Embedded UI, ICO resource group 101, accessible MIT + third-party notices in UI/CLI, optional `SHA256SUMS.txt`.

## §5 Strict Non-Goals
No internet exposure, auth/user accounts, built-in TLS, database, external installer, frontend build toolchain, runtime scripts, generic privileged execution, third-party SCM adoption, health probes, CPU/RAM telemetry, online updates, app-specific graceful shutdown, or Session 0 UI.
