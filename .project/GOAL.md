# Goal PM-01
Deliver a small native Windows 10/11 x64 supervisor as one Rust executable, with an interactive per-user tray mode, optional native SCM service mode, loopback browser dashboard and configurable processes (EXE and BAT/CMD). No database, JS build chain, Docker, external installer, runtime scripts or app-specific logic.
## Acceptance
- A01: Start, stop, restart configured entries; distinguish stopped, running, stopping, failed and restart wait; display root PID, active tree count and last exit.
- A02: Windows Job Object owns the entire launched tree from creation; prevent orphan descendants and duplicate starts; stopping and restarting never overlap generations.
- A03: Optional managed-app autostart and capped automatic restart; explicit stop cancels restart. No adoption of unmanaged processes.
- A04: Native SCM start/stop/shutdown with a dedicated non-admin account option; protected configuration and explicit account context, guided native setup with explicit elevation. No interactive service in Session 0.
- A05: Loopback-only UI, token-authenticated API, no arbitrary execution via HTTP; no real user paths or secrets in public repo.
- A06: Windows CI, actual smoke tests and deployment instructions; report unverified runtime behavior. Native SCM management of already-installed third-party services remains out of scope.
- A07: Double-click startup, automatic safe configuration/recovery, complete editable and intuitive UI, native notification-area lifecycle and optional per-user Windows logon autostart (silent by default when enabled; opt-in).
- A08: Persistent useful diagnostics, bounded monitor logs, accessible embedded licenses, tested single EXE distribution, no extra runtime dependencies without justification.
## Non-goals
Remote administration, interactive GUI in Session 0, generic privileged execution, health probes, in-app resource monitoring, online updates, third-party service adoption, graceful app-specific shutdown.
