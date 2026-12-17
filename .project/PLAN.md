# Implementation Plan — Per-Application Actions

**Status:** Approved product direction; implementation not started  
**Base inspected:** main at 55be820d3575088e104358ca7e0bd961a80fc155  
**Scope:** Add manually invoked, per-application one-shot actions (for example a ComfyUI update batch file) to Process Monitor.

## 1. Outcome

A user can configure occasional actions for a managed application, see them in its process card, run them with truthful progress and result status, and inspect each run's output in a separate retained terminal session.

## 2. Binding contracts

- .project/PRODUCT.md §1: actions are user-invoked and available only in desktop/foreground mode.
- .project/PRODUCT.md §2: action configuration, launch validation, process ownership, duplicate-run gate, stopped-app condition, and no automatic start/stop.
- .project/PRODUCT.md §3: same-user execution, existing Host/Origin boundary, no elevation, and no SCM execution.
- .project/PRODUCT.md §4: separate terminal sessions under the existing retention limits.
- DESIGN.md §3–§5: named built-in SVG icons, responsive action controls, accessible labels/status, and no arbitrary icon markup.
- .project/DECISIONS.md D-03–D-09: configured IDs are the command authority; reuse execution/logging infrastructure; desktop-only; one-shot lifecycle.

## 3. Current architecture map

The plan is grounded in the inspected base above; recheck exact lines and open changes before each implementation order.

- src/config.rs:5-107 owns Config, ProcessConfig, and the strict TOML input boundary. Existing process entries are deny-unknown-fields and have no action collection.
- src/launch.rs:35-64,127-160 validates supported targets and builds the canonical Windows command. BAT/CMD arguments are currently rejected; preserve this rule.
- src/manager.rs:141-199 owns managed process snapshots and per-entry terminal output. Avoid representing an action as a fake long-running application or changing application state on action exit.
- src/history.rs:14-35,149+ persists bounded terminal sessions and currently associates each session with an application ID/name.
- src/web.rs:85-96,961-997 defines desktop/foreground/service modes, the guarded router, settings routes, and existing process action routes.
- web/app.js:40-50,130-238,282-465,497-513 contains the icon lookup, process cards, process editor, and start/stop/restart calls.
- web/index.html and web/style.css define the dashboard surfaces and visual system.
- scripts/smoke_test.py is the current Windows end-to-end smoke harness. .github/workflows/windows.yml is the established Windows runner; keep its runner and dispatch model.

## 4. Implementation work orders

Run one order per implementation session, in sequence. Each order has one deliverable and one cohesive acceptance-criteria section; that section may contain multiple checks for the same deliverable. Commit each completed step with the given wo-<ID> prefix. Do not mark the PR Ready while this plan is active.

### WO-PA-01 — Persist and validate action definitions

**Files:** src/config.rs:5-107,149-203,327-456; src/launch.rs:33-65,127-174,256-303; inspect any existing config example only if the feature needs a user-facing sample.  
**Deliverable:** Add a backward-compatible action configuration model under each process, including stable per-app ID, label, built-in icon key, program/runtime, working directory, ordered args, stopped-app gate, and confirmation setting; validate uniqueness, fields, supported target/runtime pairs, and existing command constraints.  
**Acceptance criterion:** Existing TOML without an actions field still loads and round-trips with no actions, while valid action definitions round-trip and invalid/duplicate definitions are rejected by focused config/launch tests.

### WO-PA-02 — Execute and supervise configured actions

**Files:** src/launch.rs:67-174; src/job.rs:167-239,245-331; src/manager.rs:141-199,247-525,526-792; src/supervisor.rs:58-123; src/terminal.rs:41-128,139-183,184-332; src/history.rs:14-35,149-434,435-554; src/web.rs:1-77,85-120,135-158,417-455,541-621,961-997,1164-1283; add a small action module only if a focused review shows this keeps responsibilities clearer.  
**Deliverable:** Implement ID-based action invocation and a one-shot lifecycle using a shared validated launch request, existing command construction, ConPTY, Job Object ownership, shutdown policy, and terminal-history store. Do not construct fake ProcessConfig values or duplicate command resolution. Enforce desktop/foreground-only execution, one active action per application, the configured managed-app-stopped gate, duplicate rejection, and no elevation or implicit application lifecycle changes; include action identity in a distinct retained output session while preserving readability of existing history records. Do not accept program paths, arguments, or shell text in the run request.  
**Acceptance criterion:** Focused Windows tests prove a configured action runs and reports its own exit/result/output session, while duplicate runs, invalid IDs, a failed stopped-app gate, and service-mode invocation are rejected without changing managed-app state.

### WO-PA-03 — Configure and run actions in the dashboard

**Files:** src/web.rs:62-77,85-103,269-396,961-997,1164-1283; web/app.js:40-50,130-238,282-465,467-513,681-700; web/index.html:1-118; web/style.css:1-155; scripts/browser_smoke.py:205-965; scripts/smoke_test.py:637-973.  
**Deliverable:** Add an accessible action editor and process-card controls. Use the existing built-in icon map only; show the first two secondary action buttons in configured order and place remaining actions in an Actions menu, collapsing all actions into that menu on narrow screens. Provide keyboard-accessible action reordering. Show confirmation when configured, running/result state separately from process state, and link action output to its own history session. Preserve dirty-state protection and the existing API Host/Origin guard.  
**Acceptance criterion:** The existing browser smoke harness passes an end-to-end action configuration/run scenario using only persisted IDs and verifies keyboard-accessible controls and reordering, separate action status, stopped-app/confirmation behavior, and desktop/narrow layouts.

## 5. Independent verification session

After the implementation orders are committed, open a fresh verification session. Give it only this section's acceptance criteria, the changed diff, and the applicable contract slices; do not provide implementation-session history or rationale.

The verifier must establish that:

1. Old configurations load unchanged and action config validation is strict.
2. EXE, BAT/CMD, PS1, and PY actions follow the existing launch resolver constraints, including no BAT arguments, concrete interpreters, absolute paths, no PATH/alias lookup, and no visible console.
3. Action requests select only persisted application/action IDs; malformed IDs and arbitrary command payloads cannot select a command.
4. SCM mode cannot invoke actions; desktop execution uses the current user's token and never requests elevation.
5. The process tree is owned by a kill-on-close Job; stopping an action kills its tree; a failed action does not alter managed-app lifecycle state; application-stopped gating is truthful and never stops the application itself.
6. Action output has separate history metadata, existing retained sessions remain readable, and the existing quota, count, gap, and truncation rules still apply.
7. Concurrent action invocation, supervisor shutdown, dirty settings, and service-installed desktop activation retain existing behavior.
8. The dashboard uses named sprite icons, keyboard focus and accessible status, respects responsive layout, and does not mix output with the managed application's live console.
9. Existing process start/stop/restart, ConPTY, tray, service, and release-logic acceptance remains intact.

Run the narrowest relevant unit and Windows smoke checks first, then the existing full validation once on the final candidate. Use the existing Windows runner and follow .project/WORKFLOWS.md exactly. Do not merge or release as part of this plan.

## 6. Out of scope

No action templates, arbitrary Unicode/custom image icons, multi-step workflows, variables or shell interpolation, automatic update scheduling, action autostart/retries, health checks, automatic app stop/start, service-mode action execution, UAC elevation, or new CI runner/dependencies.
