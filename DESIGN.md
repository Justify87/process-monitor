# Sentinel — Process Monitor design contract

Status: approved design direction; normative implementation target, not a statement of delivered behavior. Scope: the entire Process Monitor product and its existing public presentation. Product name remains **Process Monitor**. Sentinel is the visual identity, not a new product or subsystem. "Quiet Intelligence" describes the design intent, not an AI/health capability. See [product contract](.project/PRODUCT.md) and [development rules](AGENTS.md). Explicit current owner instructions take precedence; design does not override functional, security, accessibility or distribution contracts.

## 1. Design intent and priority

Communicate quiet supervision, precise control and reliable recovery. Make the ordinary operations and actual state obvious without requiring technical knowledge. Prefer semantic clarity, restrained geometric character, optical balance, consistency and small-size recognition to decoration. Priorities: truthful state and safe operation > accessibility and usability > identity consistency > visual ornament. The interface should feel like a modern native Windows utility, not a marketing dashboard, mobile game or a monitoring/health analytics suite.

MUST = binding; SHOULD = default unless a documented, evidenced usability or technical reason warrants deviation; MAY = optional only with actual benefit. Do not copy illustrative prototype behavior into the product. Use existing real product data and operations only.

## 2. Brand mark and assets

The canonical color vector is [assets/process-monitor.svg](assets/process-monitor.svg): transparent 64-unit viewBox, two opposed angular indigo brackets framing a teal rounded square. The brackets mean continuous supervision; the square represents the controlled process. Preserve its three-part silhouette, relative geometry, horizontal symmetry and negative space. Main colors are Indigo #6366E8 and Teal #00A89C. Do not add a circular arrow, process list, letter PM, eye pupil, shield, gradients, glow, bevel, shadows, text or opaque app-tile background to the mark. The previous Process Loop/Return concepts are rejected. A restart arrow is appropriate for the actual Restart control, not the brand.

- Use the canonical SVG in the web header and repository README; derive the favicon and Windows ICO from the same geometry. For small sizes pixel-aware optical adjustment is allowed only to preserve the same three-part silhouette; do not invent a separate logo. Keep the four corners transparent, center the artwork optically, avoid clipping and retain separations at 16 px. At 64 units the mark spans x=4..60, y=12..52; reserve this breathing room rather than adding an opaque background. In larger lockups maintain at least 8 units of clear space around the viewBox when practical.
- Provide monochrome black/white renditions only where required by contrast/forced-color or actual monochrome context; derive from canonical paths, preserving the gaps. Do not encode runtime state in the logo color; it is not a health light. No red/green tray icon variants without a separately authorized product contract.
- Windows ICO must be a valid multi-image 32-bit alpha resource containing at least 16, 24, 32, 48, 64 and 256 px; 20 and 40 px are useful target sizes. Use embedded resource group 101 for Explorer/EXE and tray, select actual system-appropriate small size via supported Win32 API. Use LoadImageW with SM_CXSMICON/SM_CYSMICON and owned-handle cleanup; do not import LoadIconMetric without a Common Controls v6 manifest. This utility does not need such a manifest merely for the tray icon. Handle native owned/shared icon lifetime correctly. Preserve Explorer restart, keyboard and notification-area interaction. OS-owned dialogs, context menus, credential/UAC and system file pickers retain native styling; use product identity only where the OS supports it without custom replacements.
- Use one reproducible development-only rasterization path (maintained SVG renderer + ICO encoder, exact versions and a concise command). Keep necessary derived resource(s) committed so normal Cargo builds require no new runtime/build tooling. CI must detect incorrect/stale resource identity at an appropriate layer without a separate branding pipeline. No redundant image libraries, network assets, data URI copies or hand-drawn alternative rasterizations.
- Header lockup: mark 36 CSS px, product name and optional short subtitle "Local Windows supervisor". Browser tab title and accessible names remain Process Monitor. README uses the same mark and actual screenshots. Use in About only if it improves product identification without repeating the header. No wallpaper-style repeating logos or logo on each application card.

### Asset regeneration (development only)

On Linux with libcairo installed, create a Python virtual environment, install `scripts/icon-requirements.txt`, then run `python scripts/generate_icon.py` from the repository root. Commit the generated ICO alongside changes to its SVG master. `python scripts/generate_icon.py --check` compares decoded RGBA pixels of every frame; CI executes that check. The initial committed asset was rendered with CairoSVG 2.8.2, Cairo 1.18.4 and Pillow 12.3.0, using independent renders at each size. Binary PNG compression may vary by environment; decoded pixels and the actual embedded ICO payload are checked separately. No development graphics dependencies are shipped. CairoSVG and Pillow are invoked as development tools, not linked to or bundled with the executable.

## 3. Color semantics

Use CSS custom properties with role names, not per-component hex values. These values define the target palette; the implemented central stylesheet is the runtime authority and must agree with this contract. The two fixed logo colors above are not automatically suitable as text/button colors. Use the role foreground on its corresponding background; verify every actual pairing. Neutral boundaries that merely group content can be subtle, but boundaries needed to identify controls and focus must be distinguishable.

| Token | Light | Dark | Purpose |
| --- | --- | --- | --- |
| canvas | #F5F6FA | #111320 | workspace |
| surface | #FFFFFF | #191C2B | panel / control |
| subtle | #EFF1F7 | #222638 | secondary surfaces |
| text | #181C2B | #F1F2FA | primary text |
| muted | #596278 | #A8AEC4 | secondary text |
| border | #DDE0EA | #34394D | decorative separators |
| control-border | #838BA1 | #727B98 | identifiable control boundaries |
| brand | #4F46C9 | #A9A7FF | primary action, active navigation |
| brand-hover | #4038AA | #C3C0FF | primary hover |
| on-brand | #FFFFFF | #19173C | primary button text/icon |
| brand-subtle | #EBEAFE | #302E55 | selected surface |
| focus | #4F46C9 | #A9A7FF | keyboard focus |
| teal / teal-bg | #00796F / #E3F5F1 | #58D9C9 / #173B3B | actual connection or enabled recovery capability |
| success / success-bg | #176B45 / #E4F4EB | #84D8A5 / #1C382E | running or confirmed success |
| warning / warning-bg | #8A5007 / #FFF2D8 | #F6CB7A / #40331E | waiting, caution or unknown state |
| danger / danger-bg | #B32C46 / #FCE8ED | #FF9DB1 / #432737 | errors and destructive actions |
| neutral / neutral-bg | #596278 / #EFF1F7 | #A8AEC4 / #292D40 | stopped/exited and neutral information |

Use system light/dark preference by default. Provide a small accessible System / Light / Dark control in the actual workspace, with browser-local preference scoped to the current origin (an automatically assigned new port may reset it; not supervisor or service configuration, no credential coupling), safe storage-failure behavior and live system changes when System selected. No theme flash if reasonably preventable using existing CSP-compatible local script; no inline-script exception. If forced colors is active let system colors win for text, controls, outlines and icons, provide a recognizable high-contrast logo treatment if needed. No independent color theme editor. Use color plus label and, where useful, a distinct icon for all meaningful states.

## 4. Typography, spacing and shape

- Segoe UI Variable, Segoe UI, system-ui, sans-serif; no webfont downloads. Consolas, ui-monospace, monospace only for logs/technical text. English interface and existing terminology; no new localization project.
- Target sizes: page heading 22 px/1.2 weight 650; product name 21 px/1.3 weight 650; subsection 16 px/1.4 weight 600–650; body/controls 14 px/1.5; metadata 12–13 px/1.5. Use rem-equivalent sizing and browser text zoom. Tabular numerals for counters and PIDs as appropriate. Do not make critical warnings, labels or instructions tiny.
- Use a compact inline application-count summary, a stable context-sensitive primary start/stop action and labelled icon actions for restart, edit and remove. Preserve the alternate start/stop action when both are valid; keyboard focus must stay on the same primary control across status updates.
- 4 px base spacing; practical steps 4/8/12/16/20/24/32. Control radius 6 px, surface radius 10 px. Controls typically 32–34 px high, navigation 34–36 px, target area at least 24 by 24 CSS px unless a WCAG exception applies. Cards separated by space or fine borders; no heavy shadows, gradient chrome, glass effects, oversized hero blocks or gratuitous animations.
- Responsive workspace max-width about 1440 px, desktop padding 12–20 px, small-screen 12 px. Use compact horizontal wrapping navigation at all widths to maximize available application and console width. Do not introduce a modal hamburger merely for visual effect. Allow long real paths, names, errors and logs to wrap; no page-level horizontal overflow at 320 CSS px except an essential two-dimensional region if justified. Preserve reading order and visible focus.

## 5. Functional iconography and illustrations

Use one small coherent set of original or appropriately licensed SVG icons, 24x24 viewBox, nominal 1.8-unit rounded strokes and joins, currentColor, 18–20 px normal presentation, about 14 px in status labels. Optically align strokes and simplify at smaller sizes. Prefer outline with selective filled geometry when it improves clarity; reserve two-tone for brand. Never render status/action meaning through emoji, inconsistent font glyphs or an unlabelled unfamiliar shape. Use text labels for consequential actions; decorative SVG is hidden from assistive technology and not focusable. Any genuine icon-only control has an accessible name and visible affordance; tooltip is supplemental, not the only label.

| Role | Metaphor |
| --- | --- |
| Applications | four-cell grid |
| Settings | sliders |
| Windows Service | stacked service/server |
| Diagnostics / logs | document with lines |
| About | information circle |
| Start / Stop / Restart | play triangle / square / circular restart arrow |
| Add / Edit / Remove | plus / pencil / trash |
| Browse / Open folder / Copy | folder / folder-open / overlapping sheets |
| Lock / Exit / Back / Refresh | conventional lock / exit / back / refresh |
| Running / Stopped / Exited / Stopping | check / square / neutral terminal state / progress indicator with label |
| Restart scheduled / Failed / Unknown | clock / alert / question or warning |
| Connection / Recovery enabled | actual connection indicator / recovery capability with text |
| Theme | sun / moon / system display |

Retain only icons actually consumed, with a single local reusable definition mechanism for HTML and dynamically rendered controls. No arbitrary SVG/HTML interpolation from untrusted names, paths, errors or logs; use text nodes and a trusted fixed icon map. No framework or external icon CDN.

One restrained optional illustration for the empty applications state: indigo bracket motif and outlined/dashed teal process core on a subtle neutral surface; accompanying actual text and primary Add application action. For documentation or an existing public project page, a small supervision diagram may show several processes connected to the bracket motif, without implying health telemetry or automatic restart when disabled. Decorative illustrations must not replace instructions; no stock art or fake metric charts. Do not ship illustrative assets without a real consumer.

## 6. UI composition and actual state semantics

A compact header, horizontal wrapping navigation and workspace shell; authenticated navigation stays available across all main panels, editor belongs to Applications, active item uses aria-current and visible indication. Main content headings and semantic landmarks, clear page actions; lock/disconnect and global notices remain visible. Login is a focused branded unlock form, not a marketing screen. Use one prominent primary action per region; destructive operations are labelled and visually secondary/destructive, with existing confirmations. Preserve all capability-based visibility and service/desktop distinctions.

| Surface | Required design treatment |
| --- | --- |
| Unlock / reconnect | shared lockup, explicit token field and connection feedback; preserve draft handling; no token in screenshots |
| Applications | actual three counters (Running, Configured, Needs attention), readable process cards with name, status, PID/tree count, uptime/exit/recovery fields currently provided, direct contextual controls, real empty/loading/error states |
| Add/edit application | focused form grouped by identity, paths, script runtime (scripts only), arguments, optional process-local environment overrides (desktop/foreground only, no credentials), managed-app startup, restart policy select, instance protection and optional child process; labels, help, field validation, browse controls, visible draft/save/discard states. A running entry opens with only the child process section enabled and an explanatory note |
| General settings | separate sign-in startup, dashboard/logging and data-location sections; real observed registration and immediate/restart effects; desktop-only saved exit preference with truthful confirmations, background supervision explanation and keep-running default |
| Windows Service | observed SCM state/account/start type/path, setup guidance, explicit privileged boundary, current mode restrictions, workload handover and errors; no fake credentials field or custom elevation flow |
| Diagnostics | readable actual monitor logs, refresh/copy/open-data, path and retention text; expanded application rows and retained-session history reuse one embedded xterm.js component with independent viewer lifecycles; Console uses a restrained dark technical surface with distinct process, connection, session and recording states; current/latest versus explicit retained session, including removed applications; fixed native cell geometry with xterm-owned vertical scrolling and horizontal overflow, smaller default inline font (11px, independently adjustable), direct follow/pause, fullscreen and reconnect, native expandable Tools containing displayed-row search, copy, zoom and native download; explicit partial/unavailable indicators and separate original legacy-file export; read-only input boundary, lazy rendering and no live subscription when hidden |
| About | product name/identity, actual version, MIT and locked third-party notices, accessible expandable license content |
| Native shell | shared icon, native menu/confirmation/chooser/error controls; native startup-mode selection when the protected service is installed, with explicit service/desktop/cancel choices; no custom UI for OS-owned prompts |
| Existing public surfaces | current README logo/screenshots, existing release notes and documentation where relevant; no newly invented website, publishing workflow, installer or store listing |

State mapping is driven by backend phase, not inferred from color or optimistic action:
- running: success, "Running"; process existence only, not healthy.
- stopped and exited: neutral, distinct actual label; no assertion of fault solely from exited.
- stopping: neutral progress + text, not completed.
- restart_wait: warning, "Restart scheduled"; show actual retry timing only when available, explicit stop can cancel per product contract.
- failed: danger, "Failed"; unknown: warning with explicit "Unknown", not running or failed without evidence.
- connection and recovery: teal only for actually established connection or configured automatic recovery; disconnected and failed requests visibly distinct. Do not let a branded icon imply verified runtime health.
- preserve all real data and UI flows, dirty drafts, validation/errors, request busy states, disabled reasons, conflict reload/discard, native selection and cancellation, and forced process-tree termination warning. Do not introduce mock entries, invented health scores, memory/CPU charts or pretend service data.

## 7. Accessibility, motion and quality

Target applicable WCAG 2.2 AA criteria; no claim of formal certification. Normal text contrast >=4.5:1 (large text >=3:1), required UI/meaningful non-text contrast >=3:1, including real control boundaries and focus against adjacent surfaces. Check both themes and actual hover/active/disabled/error states (disabled exceptions do not justify poor usability). Logo as brand is not a substitute for functional contrast; confirm recognizable silhouette against light/dark and actual Windows tray backgrounds. Verify 16/20/24/32/48/64/256 raster renderings, native shell, 320 CSS px reflow, representative desktop/narrow layouts, 200% text zoom, keyboard traversal, visible/unobscured focus, labels, accessible names/live announcements, no color-only meaning and forced-colors. Respect reduced motion; avoid animated decoration and continuous animations except essential progress indicator with reduced-motion treatment. Keep semantic HTML and system controls; no new accessibility library unless evidence justifies it.

## 8. Maintenance and boundaries

Design is permanent; implementation plans are temporary. Read this contract before any visible product change. Change this document and relevant canonical assets/tokens coherently when an authorized design change requires it; do not retain superseded design variants or separate historical design ledgers. Prefer shared CSS roles/components and one mark authority, not a large design framework. Keep original or licensed source provenance/notice requirements and reproducible derived assets. The prototype was a design study, not product code; its demo data, Design System page, placeholder buttons and demo-only navigation are not features. No runtime network calls, font download, frontend build toolchain, new UI framework, extra EXE or separate runtime file. Real screenshots in README must be sanitized captures of the verified product, not prototypes. Development/acceptance follows AGENTS.md and PRODUCT.md.

References: [Fluent 2 design tokens](https://fluent2.microsoft.design/design-tokens/), [iconography](https://fluent2.microsoft.design/iconography), [typography](https://fluent2.microsoft.design/typography/), [Windows icon design](https://learn.microsoft.com/en-us/windows/apps/design/iconography/app-icon-design), [Windows icon construction](https://learn.microsoft.com/en-us/windows/apps/design/style/iconography/app-icon-construction), [notification area](https://learn.microsoft.com/en-us/windows/win32/shell/notification-area), [WCAG 2.2](https://www.w3.org/TR/WCAG22/).
