# Implementation Plan — Everyday Convenience (Alltagskomfort)

## 1. Goal & Scope

Deliver three cohesive everyday-usability improvements on the application card and editor while keeping the single-EXE KISS architecture intact:

1. **Web UI quick link per application:** Optional configured HTTP/HTTPS link (or local port + path resolved against the current dashboard host) rendered as a secondary button on running applications.
2. **Duplicate application & reorder applications:** Prefill the editor with a copy of an existing application (fresh IDs, `autostart = false`), and provide keyboard-accessible Move Up / Move Down reordering in the Applications list without interrupting running workloads.
3. **Open working folder:** Desktop-only action to open an application's configured `cwd` in Windows Explorer, reusing the native folder-open helper.

## 2. Binding contracts

- `.project/PRODUCT.md §1`: Tray/desktop UX stays responsive; native Explorer integration is desktop/foreground-only, never through the SCM service interface.
- `.project/PRODUCT.md §2`: Atomic TOML config with `deny_unknown_fields` backward compatibility; edits that do not change a running workload's launch identity (such as list reordering) must preserve running entries without requiring a stop.
- `.project/PRODUCT.md §3`: Same-user execution, existing Host/Origin guard, no credentials/secrets in config or URLs, no Session 0 GUI/Explorer launch.
- `.project/PRODUCT.md §5`: No HTTP/port health probes, no auto-port scraping from logs, no new runtime/build dependencies.
- `DESIGN.md §3–§5`: Use existing `24x24` SVG sprite icons (`open`/`folder`/etc.), `min touch target 24x24px`, WCAG 2.2 AA contrast and keyboard navigation, `aria-live` status feedback, no page-level horizontal scroll at `320px`.
- `.project/DECISIONS.md D-01, D-05`: Plain HTTP + Host/Origin validation; desktop-only native Windows interactions separated from SCM service mode.

## 3. Current architecture map

The plan is grounded in the inspected base; recheck exact lines before each implementation order.

- `src/config.rs:37-60,115-155,236-258`: `ProcessConfig`, `ProcessConfigInput` (`deny_unknown_fields`), and `Config::validate`. Existing configs without new optional fields must keep loading cleanly.
- `src/manager.rs:142-176,571+`: `Snapshot` exposed by `/api/processes`; carries display metadata needed by process cards.
- `src/desktop.rs:103-111`: `open_data_folder(folder: &Path)` opens an absolute existing directory via Win32 `ShellExecuteW` (`"open"`).
- `src/web.rs:357-420,738-747,1000-1039`: `save_settings` (`PUT /api/settings`) validates `candidate.process` and skips stop-checks for entries where `p == e.config()`; `open_data` enforces `app.mode.desktop()`.
- `web/app.js:35-63,180-206,707-755`: `glyphs` / `icon()`, process card action buttons, `renderEditor`, `payload()`, and `openEditor()`.
- `web/style.css` & `scripts/browser_smoke.py`: Responsive card/control styling and Windows browser smoke harness.

## 4. Implementation work orders

Run one order per implementation session, in sequence. Each order has one deliverable and one cohesive acceptance-criteria section; that section may contain multiple checks for that deliverable. Commit each completed step with the given `wo-<ID>` prefix. Do not mark the PR Ready while this plan is active.

### WO-AC-01 — Persist and validate optional Web UI link on `ProcessConfig`

**Files:** `src/config.rs:37-60,115-155,236-258`; `src/manager.rs:142-176,571+`; `src/web.rs` (only if `SettingsUpdate` / snapshot projection needs the field).  
**Deliverable:** Add an optional backward-compatible `web_url` (or structured port/path/URL) field to `ProcessConfig` and `ProcessConfigInput` (`#[serde(default, skip_serializing_if = "Option::is_none")]`) and include it in `Snapshot`. Accept only valid `http://` or `https://` URLs (or valid relative port+path targeting the current host, without embedded userinfo/credentials or `javascript:`/`file:` schemes) and reject malformed values in `Config::validate`.  
**Acceptance criterion:** Existing TOML without the field loads and round-trips unchanged; valid Web UI links round-trip and appear in `Snapshot`, while disallowed schemes (`file:`, `javascript:`, embedded credentials) and invalid URLs are rejected by focused Rust unit tests (`cargo test --locked`).

### WO-AC-02 — Desktop-only "Open working folder" endpoint

**Files:** `src/desktop.rs:103-111`; `src/web.rs:738-747,1000-1039`.  
**Deliverable:** Generalize the existing `ShellExecuteW` folder-opening helper in `src/desktop.rs` so it can open a configured application's `cwd` cleanly, and expose `POST /api/processes/{id}/open-folder`. Enforce `app.mode.desktop()` (return `404` in service/foreground-non-desktop mode if applicable), shutdown guard (`503`), unknown-ID (`404`), and verify `cwd` is an absolute existing directory before calling `ShellExecuteW`.  
**Acceptance criterion:** Focused Rust tests confirm non-desktop modes reject `/api/processes/{id}/open-folder` with `404`, unknown IDs return `404`, and non-existent/non-directory `cwd` paths fail cleanly without invoking `ShellExecuteW`.

### WO-AC-03 — Dashboard UI for Web UI quick link, Open working folder, and Duplicate application

**Files:** `web/app.js:35-63,180-206,707-755`; `web/style.css`; `scripts/browser_smoke.py`.  
**Deliverable:**
1. Add an optional Web UI URL input to the application editor (`renderEditor`/`readEditor`) and render an accessible "Open Web UI" link/button (`target="_blank" rel="noopener noreferrer"`) on the process card when configured and running (resolving host-relative ports against `window.location.hostname` so LAN/Tailscale access works seamlessly).
2. Add a desktop-only "Open working folder" button/action on the process card calling `POST /api/processes/{id}/open-folder` (hidden when `!s.desktop`).
3. Add a "Duplicate" action on the process card that opens the editor prefilled with a copy of the application (`id: crypto.randomUUID()`, `name: "<Name> (Copy)"`, `autostart: false`, and fresh UUIDs for any copied `action` entries) while respecting dirty-state checks (`mayLeave()`).
**Acceptance criterion:** Browser smoke tests verify adding/editing a Web UI link, rendering the safe `http(s)` link on a running card, hiding "Open working folder" in non-desktop/service mode, and duplicating an application into a separate entry with a distinct ID and `autostart = false`.

### WO-AC-04 — Keyboard-accessible application reordering

**Files:** `web/app.js:180-206,735`; `web/style.css`; `src/web.rs:357-420` and `src/manager.rs` (verify/adjust only if `state.entries` order is not already updated to match `candidate.process` on `PUT /api/settings`).  
**Deliverable:** Add keyboard-accessible Move Up / Move Down controls on each application card (disabled at list boundaries) that persist the new `process` order via `PUT /api/settings` with existing `instance`/`revision` conflict protection, without requiring running applications to stop or altering dirty editor/settings state.  
**Acceptance criterion:** Focused Rust and browser smoke tests prove reordering applications persists across `/api/processes` and `/api/settings` reloads, preserves running workloads uninterrupted, and rejects stale-revision conflicts (`409`).

## 5. Independent verification session

After all implementation orders are committed, open a fresh verification session (`fork_turns="none"`). Give it only this section's acceptance criteria, the candidate `git diff`, and the applicable contract slices; do not provide implementation-session history or rationale.

The verifier must establish that:

1. Old configurations without `web_url` load and round-trip unchanged; invalid URL schemes (`javascript:`, `file:`, credentials in URL) are rejected.
2. `Open working folder` is strictly unavailable in Windows Service mode, validates `cwd` as an existing directory, and reuses native `ShellExecuteW` without spawning shells or blocking the HTTP/supervisor thread.
3. `Duplicate` creates a distinct `id` (and distinct action IDs), sets `autostart = false`, and respects unsaved-changes protection (`mayLeave()`).
4. Application reordering is keyboard-accessible, persists in `config.toml` and `Snapshot` order, preserves running processes uninterrupted, and enforces `instance`/`revision` concurrency checks.
5. Responsive layout (`320px` width, no horizontal overflow), `24x24` SVG sprite icons, WCAG 2.2 AA contrast, and existing start/stop/restart/actions/ConPTY/tray/service behavior remain intact.

Run narrow unit/smoke checks first (`cargo test --locked`, `scripts/browser_smoke.py`), then dispatch `.github/workflows/windows.yml` once with `scope=all` on the final candidate. Follow `.project/WORKFLOWS.md` strictly: delete `.project/PLAN.md` before marking the PR Ready, and do not merge or release as part of this plan.

## 6. Out of scope

No HTTP/port health checks, no scraping ports from terminal output, no Explorer launch in SCM service mode, no custom URL schemes, no drag-and-drop-only reordering without keyboard buttons, and no telemetry or new dependencies.
