# Implementation Plan — System Tray & Background Monitoring

## 1. Goal & Scope

Add native background monitoring feedback and quick per-application control directly in the Windows system tray while preserving strict process separation, zero idle CPU overhead, and the single-EXE KISS architecture:

1. **Optional native Windows failure notification (`Notify when an application fails`):** Opt-in desktop-only setting (`notify_on_failure = false` by default, immediate apply on save) using the existing Win32 `Shell_NotifyIconW` API (`NIF_INFO`, `NIIF_ERROR | NIIF_RESPECT_QUIET_TIME`). Triggers only on a genuine transition into terminal `failed` (never during intermediate `restart_wait` auto-recovery retries, never re-alerting on duplicate updates, tray reattach, or toggling the setting on). Clicking the notification (`NIN_BALLOONUSERCLICK`) opens the dashboard.
2. **Live tray tooltip:** Updates `NOTIFYICONDATAW.szTip` via `Shell_NotifyIconW(NIM_MODIFY)` (`NIF_TIP | NIF_SHOWTIP`) to show `"Process Monitor"` when 0 applications are configured, `"Process Monitor — <N> running"` when none need attention, and `"Process Monitor — <N> running, <M> needs attention"` (`<M> need attention` for `M > 1`) when applications are in `failed`, `unknown`, or `restart_wait` — matching the dashboard counters and preserving the `"Process Monitor"` prefix for users and UI Automation.
3. **Quick-control right-click tray menu:** Compact list of up to 20 configured applications (in saved order) inside the tray context menu with plain accessible status text (`"<Name> — <Status>"`, `&` escaped to `&&`, no emoji) and a per-application `Start` / `Stop` / `Restart` submenu executed directly (no extra `MessageBoxW` confirmation dialog — Option A confirmed by owner; `Exit Process Monitor` keeps its existing confirmation) via the existing bounded, non-blocking off-STA local HTTP calls (`POST /api/processes/{id}/{verb}`). If more than 20 applications are configured, append `"<N> more in dashboard…"` opening the dashboard.

## 2. Binding contracts

- `.project/PRODUCT.md §1`: Strict tray/supervisor separation; tray remains responsive during bounded local API calls and survives Explorer restarts and browser close; native tray interactions exist only in desktop mode (never Session 0 SCM).
- `.project/PRODUCT.md §2`: Atomic TOML config with `deny_unknown_fields` backward compatibility (`notify_on_failure` defaults to `false` when omitted); `Start`/`Stop`/`Restart` reuse existing supervisor lifecycle semantics (`Stop`/`Restart` forceful; explicit stop cancels retries); one-shot application action failures never alter managed application state and must not trigger managed-app failure notifications.
- `.project/PRODUCT.md §3`: Existing Host/Origin guard applies to `/api/desktop/tray` (cross-origin rejected with `403`); desktop-only endpoint returns `404` in service/foreground modes; no credentials/secrets in notifications, tooltips, or URLs.
- `.project/PRODUCT.md §5`: No new runtime/build dependencies, no health probes, no CPU/RAM telemetry, no Session 0 UI.
- `DESIGN.md §3–§5`: No emoji in UI or native tray labels; truthful backend state labels (`Running`, `Starting`, `Stopping`, `Restart scheduled`, `Failed`, `Unknown`, `Exited`, `Stopped`); WCAG 2.2 AA and no horizontal overflow at `320px` in General Settings.
- `.project/DECISIONS.md`: Record `[D-10]` (named Win32 auto-reset `TrayState` kernel event + bounded `GET /api/desktop/tray` over periodic polling or long-lived HTTP streams) and `[D-11]` (supervisor-side monotonic `failure_seq` on terminal `Phase::Failed` over tray-side phase diffing).

## 3. Current architecture map

Grounded in the inspected base; recheck exact lines before each implementation order.

- `src/config.rs:5-26,200-204,525-545`: `Config` (`#[serde(deny_unknown_fields)]`), `Config::create`, and default/TOML round-trip tests.
- `src/manager.rs:7-28,178-195,312-343,402-418,439-488,518-566`: `MAX_RETRIES = 5`, `Phase`, `Entry`, `retry`, `launch_failed`, `complete_generation`, `observe`, `tick`, and `action`.
- `src/desktop_session.rs:7-67,70-179,181-246`: `ExitEvent` / `ExitWaiter` (SHA-256-derived `Local\` Win32 events), `DesktopPreferences`, bounded synchronous HTTP/1.1 client `request()` (3 s deadline, `Connection: close`), and unit tests.
- `src/web.rs:14-77,135-155,267-287,305-433,898-907,995-1060,1088-1128,1280-1345`: `App`, `SettingsState`, `Settings`, `SettingsUpdate`, `list`, `action`, `settings_view`, `settings_candidate`, `apply_settings`, `save_settings`, `desktop_preferences`, `run()` setup/routes/500 ms `tick()` loop, and test literals.
- `src/tray.rs:1-30,55-187,191-227,262-343,347-468`: `TrayWindow`, `window_proc` (`PENDING` bitmask, `TaskbarCreated` recovery), `add_icon`, `menu`, off-STA `Control` worker, `activate`, and `run` message loop & teardown.
- `web/index.html:46-60` & `web/app.js:68,354-356,380,788,885-917`: General settings form (`#settings-form`), phase labels, `#attention` counter (`failed`/`unknown`/`restart_wait`), `payload()`, `renderGeneral()`, and submit handler.
- `scripts/smoke_test.py:1554-1605`, `scripts/browser_smoke.py:515-520,889-893,998-1000,1053-1055`, `scripts/native_surfaces.py:70-124,166-228`: Exact `/api/desktop/preferences` assertion (must remain backward-compatible), General Settings Playwright assertions, and UIA tray lookup (`"Process Monitor"`) & menu assertions (`Open dashboard`, `Settings`, `Diagnostics`, `Exit Process Monitor`).

## 4. Implementation work orders

Run one order per implementation session, in sequence. Each order has one deliverable and one cohesive acceptance-criteria section; commit each completed step locally with `wo-tm-<NN>: <short summary>`. Per `.project/WORKFLOWS.md §2`, dispatch narrow Windows CI (`scope=unit`) right after `WO-TM-04` is pushed to the Draft PR before starting UI/smoke work. Do not mark the PR Ready while this plan is active.

### WO-TM-01 — Contracts, decision record & `notify_on_failure` config field

**Files:** `.project/PRODUCT.md` (`§1`), `DESIGN.md` (`§4`), `.project/DECISIONS.md`, `src/config.rs:5-26,200-204,525-545`.  
**Deliverable:**
- Update `.project/PRODUCT.md §1` and `DESIGN.md §4` to specify live tray tooltip, opt-in failure notification (`notify_on_failure`, immediate apply, terminal `failed` transition only, click opens dashboard), and compact per-application tray quick-control submenu.
- Append settled decisions `[D-10]` (Win32 auto-reset `TrayState` event + bounded `GET /api/desktop/tray`) and `[D-11]` (supervisor-side monotonic `failure_seq` on terminal `Phase::Failed`) to `.project/DECISIONS.md`.
- Add `#[serde(default)] pub notify_on_failure: bool` (default `false`) to `Config` in `src/config.rs` and cover default/legacy-load/round-trip in `config::tests`.

**Acceptance criterion:** Existing TOML without `notify_on_failure` loads with `false`, `notify_on_failure = true` round-trips cleanly, contracts and `[D-10]`/`[D-11]` match the design, and `cargo test --locked config::tests` passes.

### WO-TM-02 — Terminal failure tracking & desktop tray protocol

**Files:** `src/manager.rs:7-28,178-195,312-343,402-418,439-488`; `src/desktop_session.rs:7-67,70-179,181-246`.  
**Deliverable:**
- In `src/manager.rs`: add monotonic `static FAILURE_SEQ: AtomicU64` and `failure_seq: u64` on `Entry`, incremented via `record_terminal_failure()` only when `self.phase == Phase::Failed` after `launch_failed`, `complete_generation`, or `Worker::Launch`/`Worker::Close` panic (never when `retry()` schedules `Phase::RestartWait`). Expose `tray_summary() -> TrayProcess` (truncating `error` to <=160 chars), `is_running()`, `needs_attention()` (`Failed | Unknown | RestartWait`), and `failure_seq()`.
- In `src/desktop_session.rs`: generalize event naming to `derived_event_name(kind, token)` (`TrayExit` unchanged; add auto-reset `TrayStateEvent` + `SYNCHRONIZE`-only `TrayStateWaiter` for `TrayState`, plus `TrayStateEvent::anonymous()` for tray internal refresh). Define typed `TrayPhase`, `TrayProcess`, `TraySnapshot` (`deny_unknown_fields`). Parameterize `request()` body limits so `owner_preferences` stays bounded at 1024 bytes, `tray_snapshot(url)` reads `GET /api/desktop/tray` up to 64 KiB (`200 => Some`, `404 | 503 => None`), and `process_action(url, id, verb)` validates `id` (lowercase ASCII/digit/`-`, 1..=48) and `verb` (`start`|`stop`|`restart`) before calling `POST /api/processes/{id}/{verb}` (reading up to 512 bytes of error text on `409`/`404`/`503`).

**Acceptance criterion:** Unit tests in `manager::tests` and `desktop_session::tests` prove: (1) `on_failure` retries 1..5 (`RestartWait`) do not increment `failure_seq`, while exhaustion (`Failed`) increments it once; (2) permanent/blocked failure increments once, normal exit/explicit stop never increment, and restart->re-failure increments again; (3) `TrayStateEvent`/`TrayStateWaiter` auto-reset wakeups, `tray_snapshot` bounded JSON parsing, and `process_action` validation/error paths pass (`cargo test --locked manager::tests` & `desktop_session::tests`).

### WO-TM-03 — Supervisor settings wiring, `GET /api/desktop/tray` & event signaling

**Files:** `src/web.rs:14-77,135-155,267-287,305-433,898-907,995-1060,1088-1128,1280-1345`.  
**Deliverable:**
- Wire `notify_on_failure` through `Settings`, `SettingsUpdate` (`Option<bool>`), `settings_view` (`app.mode.desktop() && state.config.notify_on_failure`), `settings_candidate` (updated in desktop mode only, preserved unchanged in service/foreground modes; applies immediately without restart), and existing `Config` test literals.
- Keep `GET /api/desktop/preferences` wire format untouched.
- Create `tray_changed: Option<TrayStateEvent>` on `App` in `Mode::Desktop` alongside `desktop_exit`, track `last_tray_digest: u64` on `SettingsState`, and add `sync_tray_signal(state, event)` hashing `(notify_on_failure, entries: (id, name, phase, failure_seq))` and signaling `tray_changed` only on change from `interval.tick()`, `list()`, `action()`, and `save_settings()`.
- Add `GET /api/desktop/tray` (`desktop_tray`): `404` outside desktop mode, `503` while shutting down, calls `e.observe()`, syncs tray signal, and returns `Json(TraySnapshot)` with `max_failure_seq` across all entries.

**Acceptance criterion:** Unit tests in `web::tests` verify `/api/desktop/tray` returns `404` in non-desktop modes, rejects cross-origin with `403`, reports accurate counts/`max_failure_seq`/`notify_on_failure` immediately after settings save, and preserves `notify_on_failure` across non-desktop `settings_candidate` saves (`cargo test --locked web::tests`).

### WO-TM-04 — Native tray live tooltip, failure notifications & quick-control submenu

**Files:** `src/tray.rs:1-30,55-187,191-227,262-343,347-468`.  
**Deliverable:**
- Add pure, unit-testable helpers: `encode_fixed_wide<const N: usize>` (surrogate-pair-safe UTF-16 truncation with `…` and NUL termination), `format_tooltip(&TraySnapshot)`, `NotificationTracker` (`new(cold: bool)`, `observe(&mut self, &TraySnapshot) -> Option<(String, String)>` handling reattach baseline, retry suppression, off->on toggle suppression, rapid re-failure detection, and multi-app failure coalescing), `format_menu_app_label` (control-char sanitization, 48-char truncation, `&` -> `&&` escaping, `" — <Status>"`), `can_start`/`can_stop`, and `decode_menu_command`.
- Extend `TrayWindow`:
  - `set_tooltip(&mut self, text: &str)` updating `self.icon.szTip` and calling `Shell_NotifyIconW(NIM_MODIFY)` with `NIF_TIP | NIF_SHOWTIP` only when changed (leaving `self.icon` free of `NIF_INFO` so `TaskbarCreated` Explorer recovery restores the live tooltip without re-firing alerts).
  - `notify_failure(&self, title: &str, body: &str)` sending `Shell_NotifyIconW(NIM_MODIFY)` on a temporary copy with `NIF_INFO` and `NIIF_ERROR | NIIF_RESPECT_QUIET_TIME`.
  - Handle `1029 /* NIN_BALLOONUSERCLICK */` in `window_proc` -> `PostMessageW(hwnd, OPEN, 0, 0)`, and `STATUS_UPDATE` (`WM_APP + 10`) via `PENDING |= 8` (never disrupting an open menu or modal dialog).
  - Upgrade `menu(&self, packed: WPARAM, apps: &[TrayProcess]) -> Result<MenuChoice>` to show up to 20 apps with `Start`/`Stop`/`Restart` submenus (proper `DestroyMenu(submenu)` on any error path) plus `"<N> more in dashboard…"` when `apps.len() > 20`, keeping `"Open dashboard"`, `"Settings"`, `"Diagnostics"`, `"Exit Process Monitor"` intact and decoding against the exact slice that built the menu.
- Open `TrayStateWaiter` in `activate()`, run a single persistent `tray-status` thread waiting on `[cancel, state_event, refresh]` (immediate initial fetch, `u32::MAX` idle wait on success, 2 s backoff only on transient HTTP error, clean exit on `cancel`/`404`/`503`), add `Control::ProcessAction { id, name, verb }` executing `desktop_session::process_action` directly (Option A: no extra confirmation popup) and signaling `refresh` on completion (showing `owner.error(...)` on failure), and join both `watcher` and `status_worker` before `owner` drops.

**Acceptance criterion:** Unit tests in `tray::tests` cover UTF-16 surrogate truncation, tooltip formatting, every `NotificationTracker` edge case, `&`/control-char menu label sanitization, and submenu command decoding; Windows CI `scope=unit` builds cleanly and passes all unit tests on the Draft PR.

### WO-TM-05 — Dashboard General Settings UI (`Notify when an application fails`)

**Files:** `web/index.html:46-60`; `web/app.js:788,885-917`.  
**Deliverable:**
- Add desktop-only `#notify-failure-setting` (`<input id="notify-on-failure" type="checkbox">Notify when an application fails`) and `#notify-failure-help` (explaining default off, terminal `Failed` only, immediate apply) right below `#exit-policy-help` in `web/index.html`.
- Wire `notify_on_failure` into `payload()`, `renderGeneral()` (hidden when `!s.desktop`), and `#settings-form` submit in `web/app.js` without changing existing non-desktop or dirty-state behavior.

**Acceptance criterion:** `node --check web/app.js` passes, `#notify-on-failure` is visible only in desktop mode, defaults unchecked, marks General Settings dirty on toggle, persists via `PUT /api/settings`, and causes no horizontal overflow at `320px`.

### WO-TM-06 — End-to-end CI verification (`smoke_test.py`, `browser_smoke.py`, `native_surfaces.py`)

**Files:** `scripts/smoke_test.py:1554-1650`; `scripts/browser_smoke.py:515-520,889-893,998-1000,1053-1055`; `scripts/native_surfaces.py:166-228` (and focused tray test section).  
**Deliverable:**
- `scripts/smoke_test.py`: verify `GET /api/desktop/tray` defaults, cross-origin `403`, service mode `404`, live running/attention counts, immediate `notify_on_failure` reflection, and `failure_seq` advancing only on terminal `failed` (not during `restart_wait`), while `/api/desktop/preferences` remains unchanged.
- `scripts/browser_smoke.py`: verify `notify_on_failure` defaults `false`, toggling and saving `#notify-on-failure` persists to `config.toml` and survives reload, and General Settings stays clean at `320px`.
- `scripts/native_surfaces.py`: verify with a real configured fixture app that the tray tooltip updates with live status while keeping the `"Process Monitor"` UIA prefix, and that right-clicking the tray menu displays `<Name> — Stopped`/`Running` and starts/stops the real supervised process via the native submenu without opening the browser; keep all existing tray/Explorer-restart/exit checks passing.

**Acceptance criterion:** `python3 -m py_compile` and `python3 -m unittest discover -s scripts/tests` pass locally, and narrow Windows CI scopes (`scope=unit`, `scope=smoke`, `scope=browser`, `scope=native`) all pass on the Draft PR.

## 5. Independent verification session

After all implementation orders are committed and narrow Windows CI (`unit`, `smoke`, `browser`, `native`) is green while in Draft, delete `.project/PLAN.md`, freeze the candidate commit, and run **one** isolated zero-history `reviewer` session on `git diff main..HEAD` given only this section's acceptance criteria, the candidate diff, and the affected contract slices (no implementation history or rationale).

The verifier must establish that:

1. `notify_on_failure` defaults to `false`, loads legacy TOML configs unchanged, applies immediately on save in desktop mode, and is never clobbered or exposed in Windows service mode.
2. `failure_seq` increments strictly on terminal `Phase::Failed` transitions (never during `RestartWait` retries 1..5, normal exits, explicit stops, or one-shot application action runs), and `NotificationTracker` prevents duplicate alerts, reattach replay, and off->on stale alerts.
3. Tray updates use the native Win32 auto-reset `TrayState` event + short bounded `GET /api/desktop/tray` requests (`Connection: close`, 3 s deadline) with zero periodic polling, zero long-lived HTTP connections, and clean thread join before `DestroyWindow`.
4. `Shell_NotifyIconW` keeps `self.icon` free of `NIF_INFO` (safe across tooltip updates and `TaskbarCreated` Explorer restarts), truncates UTF-16 buffers without splitting surrogate pairs, handles `NIN_BALLOONUSERCLICK` to open the dashboard, and keeps the `"Process Monitor"` tooltip prefix intact.
5. Right-click quick-control menu escapes `&` and control characters, caps inline entries at 20 with `"N more in dashboard…"`, frees submenu `HMENU` handles on error, executes `Start`/`Stop`/`Restart` off-STA via `POST /api/processes/{id}/{verb}` directly (Option A), and preserves `"Open dashboard"`, `"Settings"`, `"Diagnostics"`, and `"Exit Process Monitor"`.
6. Dashboard General Settings UI, accessibility/320px layout, and `/api/desktop/preferences` backward compatibility remain intact.

Once the single frozen review passes, mark the PR **Ready** to trigger full `scope=all` validation (`release-logic` + `windows`). Do not merge or release as part of this plan.

## 6. Out of scope

No WinRT/Toast XML SDK or external notification crates, no notification history center, no per-app notification rules, no extra confirmation dialog on tray `Start`/`Stop`/`Restart` (Option A), no one-shot application actions inside the tray menu, no Session 0 tray/notifications, no periodic HTTP polling or long-lived tray SSE streams, and no new runtime/build dependencies.
