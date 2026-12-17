# AGENTS.md — Execution & Context Kernel

## 1. Work-Order & Session Rules (Mandatory)
- **One work order = one unit:** Each order has one deliverable and one cohesive acceptance-criteria section, which may contain multiple checks for that deliverable. Split independent deliverables into sequential orders; if an order needs two independent Done-when outcomes, split it. Each implementation step gets its own commit referencing the order ID (`wo-<ID>: <summary>`).
- **Existing plan authority:** When `.project/PLAN.md` already defines numbered `WO-*` units, treat it as the active plan; do not re-read full source files just to rewrite the plan.
- **OpenSpec for new work:** Plan new features and behavior changes as OpenSpec changes in `openspec/changes/<name>/` (project-local Codex skills in `.agents/skills/openspec*`, rules in `openspec/config.yaml`, usage in `docs/OPENSPEC.md`). An active change's `tasks.md` is its plan and holds the `WO-*` work orders; finish work already planned in `.project/PLAN.md` there. Never keep the same work in both.
- **Separate sessions:** Plan, implement, and verify in separate sessions. A verification session receives only the acceptance criteria, relevant contract slices, and the diff; omit implementation-chat history and rationale.
- **Decision record:** Keep settled architectural decisions in `.project/DECISIONS.md`, beside the product specification. Record each as one short line: `chose A; rejected B because C`. Read the relevant entries before proposing architectural changes.

## 2. Context & Delegation Rules (Mandatory)
- **Zero-History Subagents:** Always spawn subagents in an isolated, zero-history session with no parent conversation history (pass only the immediate prior turn's output if strictly required).
- **Mandatory Skill:** Before spawning ANY subagent, read and apply `.agents/skills/work-order/SKILL.md`.
- **Minimal Context Packet:** Never instruct a subagent to "read all docs." The orchestrator must pass a bounded **Work Order** containing only:
  1. `GOAL`: Single verifiable outcome.
  2. `FILES`: Exact file paths and line ranges to read/edit.
  3. `CONTRACT_SLICES`: Only the specific `§` sections of `PRODUCT.md` or `DESIGN.md` relevant to the task (omit if pure refactoring/bugfix).
  4. `VERIFY`: Exact narrow command (e.g., `cargo test <test_name>` or `python scripts/generate_icon.py --check`).
- **Context Discipline:**
  - **Orchestrator Read Budget:** Never read files >150 lines whole in the parent session. Locate targets with search (`rg -n`) first and read `<=60`-line slices, or spawn one read-only `scout` on a lightweight/fast model tier to return only `path:start-end` pointers (<100 words).
  - Suppress noisy tool output: pass `--quiet` / narrow test filters; return only failing lines, diffs, and a <120-word summary to the parent.
  - Stop immediately on missing evidence or contract conflict; report the exact blocker without speculation.
- **Architectural Decisions:** Read relevant lines in `.project/DECISIONS.md` before proposing architectural changes or revisiting settled trade-offs. Record new settled trade-offs as one line (`[D-XX] Chose A; rejected B because C`).

## 3. Contract Routing Table (Read ONLY matching slices)
- **UI / CSS / Icons / Layout / A11y:** Read `DESIGN.md` (only affected `§1`–`§8`; read `§2` *only* when touching `assets/process-monitor.svg` or `.ico`).
- **Application actions:** Read `.project/PRODUCT.md` lifecycle, process, security, and diagnostics rules plus `DESIGN.md §3`–`§5` as applicable.
- **Lifecycle / Tray / Picker / Startup:** Read `.project/PRODUCT.md §1`.
- **ConPTY / Jobs / Instance Guard / Config:** Read `.project/PRODUCT.md §2`.
- **Windows Service (SCM) / Network / Security:** Read `.project/PRODUCT.md §3`.
- **Logs / Terminal Viewer / Retention / Packaging:** Read `.project/PRODUCT.md §4`.
- **CI Dispatch / PR Readiness / Releases:** Read `.project/WORKFLOWS.md` (and `docs/RELEASING.md` only for releases).
- **Active Multi-Step Work:** Read `.project/PLAN.md` if present, or the active change's `openspec/changes/<name>/tasks.md` (plus only the proposal, design, or spec deltas its work order names).

## 4. Core Engineering Invariants
- **Authority:** Explicit current owner instructions > active `.project/PLAN.md` or active OpenSpec change > contracts (`PRODUCT.md`, `DESIGN.md`) > `openspec/specs/` > codebase.
- **Design:** KISS, YAGNI, native Windows/host APIs first. One authority per contract. Remove obsolete code cleanly (no shims, archives, or dead fallbacks). Never weaken assertions, extend timeouts, or alter pins to hide failures.
- **Boundaries:** No implicit `main` merge, release, repo-setting change, or host-machine modification. Keep unrelated changes separate. Never leak real user paths, tokens, or secrets into commits, logs, or PRs.
- **Single Frozen Review:** Every material change requires **one** separate zero-history `reviewer` subagent run **once** on the frozen candidate (`git diff main..HEAD`) *after* narrow CI is green and completed `.project/PLAN.md` is removed (or the OpenSpec change is archived)—given *only* `git diff`, acceptance criteria, and the affected contract `§`-slices (never implementation rationale or full docs). Re-review only if code changes after that review.
- **Completion:** Keep PRs in Draft during work; remove completed `.project/PLAN.md` or archive the completed OpenSpec change (`openspec archive <name>`) before marking Ready. Only the latest Ready CI run on the exact candidate head/base counts as integration evidence.
