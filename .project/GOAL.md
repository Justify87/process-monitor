# Goal PM-01
Deliver a small, native Windows 10/11 x64 supervisor as one Rust executable, with foreground and SCM service modes, loopback web dashboard and configurable processes (EXE and BAT/CMD). No database, JS build chain, Docker, or app-specific logic.
## Acceptance
- A01: Start, stop, restart configured entries; distinguish stopped, running, stopping, failed and restart wait; display root PID, active tree count and last exit.
- A02: Windows Job Object owns the entire launched tree from creation; prevent orphan descendants and duplicate starts; stopping and restarting never overlap generations.
- A03: Optional autostart and capped automatic restart; explicit stop cancels restart. No adoption of unmanaged processes.
- A04: Native SCM start/stop/shutdown with a dedicated non-admin account recommended; config absolute, working directories explicit.
- A05: Loopback-only UI, token-authenticated API, no arbitrary execution via HTTP; no real user paths or secrets in public repo.
- A06: Windows CI, actual smoke tests and deployment instructions; report unverified runtime behavior. Native SCM management of already-installed third-party services is out of v0.1 scope (use executable mode after disabling old service).
## Non-goals
Remote administration, GUI/tray apps in Session 0, health probes, resource metrics, log streaming/rotation, online config editing, graceful app-specific shutdown.
