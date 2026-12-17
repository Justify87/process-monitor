# Design Contract — Sentinel (Process Monitor)

**Identity:** "Quiet Intelligence" — modern native Windows utility aesthetic. Product name stays **Process Monitor**.
**Priority:** Truthful state & safe operation > Accessibility & usability > Identity consistency > Ornament.
**Index:** `§1 Brand & Assets` | `§2 Color & Theme Tokens` | `§3 Typography, Layout & Icons` | `§4 Surface Specs` | `§5 A11y & Hard Constraints`

---

## §1 Brand Mark & Windows Assets (`assets/process-monitor.svg`)
- **Geometry:** 64x64 transparent viewBox (`x=4..60, y=12..52`). Two opposed angular Indigo (`#6366E8`) brackets framing a Teal (`#00A89C`) rounded square. No arrows, text, pupils, shields, gradients, shadows, or opaque tile background. Keep 8-unit clear space in lockups; preserve gaps at 16 px. Monochrome white/black only for forced-colors/monochrome contexts. Never encode runtime state in logo color.
- **Header lockup:** 36 CSS px mark + product name + optional subtitle `"Local Windows supervisor"`. Browser tab title stays `Process Monitor`.
- **Windows ICO (Resource Group 101):** Multi-image 32-bit alpha (`16, 20, 24, 32, 40, 48, 64, 256 px`). Load via Win32 `LoadImageW` + `SM_CXSMICON`/`SM_CYSMICON` with owned-handle cleanup (no `LoadIconMetric` / ComCtl v6 manifest).
- **Regeneration (dev-only):** `python scripts/generate_icon.py` (CairoSVG 2.8.2 + Pillow 12.3.0) and commit derived `.ico`. CI verifies via `python scripts/generate_icon.py --check`.

## §2 Color Semantics & Theme Switching
Define via CSS custom properties in central stylesheet (no component-level hex values):

| Role | Light | Dark | Usage |
| :--- | :--- | :--- | :--- |
| `canvas` / `surface` / `subtle` | `#F5F6FA` / `#FFFFFF` / `#EFF1F7` | `#111320` / `#191C2B` / `#222638` | Workspace / panel / secondary |
| `text` / `muted` | `#181C2B` / `#596278` | `#F1F2FA` / `#A8AEC4` | Primary / secondary copy |
| `border` / `control-border` | `#DDE0EA` / `#838BA1` | `#34394D` / `#727B98` | Dividers / interactive boundaries |
| `brand` / `brand-hover` | `#4F46C9` / `#4038AA` | `#A9A7FF` / `#C3C0FF` | Primary action, active nav |
| `on-brand` / `brand-subtle` | `#FFFFFF` / `#EBEAFE` | `#19173C` / `#302E55` | Primary button text / selected row |
| `focus` | `#4F46C9` | `#A9A7FF` | Keyboard focus ring |
| `teal` / `teal-bg` | `#00796F` / `#E3F5F1` | `#58D9C9` / `#173B3B` | Live connection / active auto-recovery |
| `success` / `success-bg` | `#176B45` / `#E4F4EB` | `#84D8A5` / `#1C382E` | `Running` / confirmed success |
| `warning` / `warning-bg` | `#8A5007` / `#FFF2D8` | `#F6CB7A` / `#40331E` | `Restart scheduled` / caution / `Unknown` |
| `danger` / `danger-bg` | `#B32C46` / `#FCE8ED` | `#FF9DB1` / `#432737` | `Failed` / destructive actions |
| `neutral` / `neutral-bg` | `#596278` / `#EFF1F7` | `#A8AEC4` / `#292D40` | `Stopped` / `Exited` / `Stopping` |

- **Theme control:** Default to OS preference; provide accessible `System / Light / Dark` switcher stored in origin-scoped `localStorage` (graceful storage-failure fallback, zero-flash CSP-safe local script, forced-colors support).

## §3 Typography, Layout & Iconography
- **Fonts:** `Segoe UI Variable, Segoe UI, system-ui, sans-serif`; `Consolas, ui-monospace, monospace` for logs/PIDs/paths. `rem` sizing, `tabular-nums` for counters/PIDs.
- **Scale & Geometry:** Page H1 `22px/1.2` (650), Product `21px/1.3` (650), H2 `16px/1.4` (600–650), Body/Controls `14px/1.5`, Meta `12–13px/1.5`. Spacing: `4px` base (`4/8/12/16/20/24/32`). Radius: `6px` controls, `10px` surfaces. Control height `32–34px`, nav `34–36px`, min touch target `24x24px`.
- **Responsive shell:** Max width `1440px`, desktop padding `12–20px`, mobile `12px`. Compact horizontal wrapping nav (no hamburger drawer). No page-level horizontal scroll at `320px` width.
- **Icons:** Single reusable SVG sprite/map (`24x24` viewBox, `1.8` stroke, `currentColor`, `18–20px` UI / `14px` status). No emoji, icon fonts, or external CDNs. Action icon selection uses only named built-in sprite entries; do not accept arbitrary Unicode, SVG markup, image paths, or untrusted strings as icons. Never interpolate untrusted strings into SVG/HTML.

## §4 Surface & State Specifications
- **Shell:** Header + wrapping nav (`aria-current` on active tab) + persistent global notices/disconnect state. One primary action per region; destructive buttons secondary/danger with confirmation.
- **Applications:** 3 counters (`Running`, `Configured`, `Needs attention`). Process cards with status, PID/tree count, uptime/exit/recovery info, stable primary Start/Stop button (preserve focus across state flips), and labelled Restart/Edit/Remove actions. Optional bracket-motif empty state illustration.
- **Configured actions:** Show the first two configured actions as labelled secondary buttons beside the process controls; put remaining actions in a labelled Actions menu. Let the user change action order in the editor. On narrow screens, place all actions in the menu. Keep action run/status separate from the managed process status, show progress and truthful completion/failure (including exit code), and expose changes via aria-live. Disable that action while it is running and reject duplicate invocations for the application.
- **Add/Edit Form:** Grouped by Identity, Paths (native browse + manual input), Script runtime (scripts only), Args, Env overrides (desktop only, no secrets), Autostart, Restart policy, Instance protection, Child process. Dirty-state & conflict protection. Running apps lock all fields except Child process with explanatory note.
- **Application actions editor:** Add/edit/remove actions in a compact list grouped under the owning application. Fields: name, built-in icon, program/runtime, working directory, arguments, Require managed app stopped, and Ask before running. Make the stopped-app condition and its limits explicit. Lock action configuration while the managed application or any of its actions is active. Validate IDs, paths, target/runtime combinations, and icon keys before saving. Provide keyboard-accessible move up/down controls for action order. Existing configurations with no actions remain unchanged.
- **General Settings:** Sign-in startup, Dashboard/LAN & logging, Data directory, Desktop exit behavior (`keep running` default vs `stop all`).
- **Windows Service:** Observed SCM state/account/start-type/path, guided setup, UAC boundary notice, handover warnings (no custom password prompts).
- **Diagnostics & Console:** Monitor logs + embedded read-only `xterm.js` per app row (11px default font, zoom, follow/pause, fullscreen, reconnect, expandable Tools with search/copy/download, retained session selector including deleted apps, explicit gap/truncation badges, legacy `.log` raw export, lazy init + no streaming when hidden). Action output uses a distinct retained session labelled with action and parent application; action output never appears in the managed app's live console.
- **Backend State Mapping:** `running` -> Success ("Running"); `stopped`/`exited` -> Neutral (distinct labels); `stopping` -> Neutral progress; `restart_wait` -> Warning ("Restart scheduled" + actual timer); `failed` -> Danger ("Failed"); `unknown` -> Warning ("Unknown").

## §5 Accessibility & Technical Boundaries
- **WCAG 2.2 AA:** >= 4.5:1 normal text, >= 3:1 large text & UI/focus borders in both themes; 200% text zoom; full keyboard navigation; `aria-live` status updates; `prefers-reduced-motion` respected.
- **Strict Prohibitions:** No runtime network calls, webfont downloads, frontend build tools, UI frameworks, mock telemetry/charts, or prototype demo artifacts.
