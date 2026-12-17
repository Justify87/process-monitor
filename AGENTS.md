# AGENTS.md — Execution & Context Kernel

## 1. Context & Delegation Rules (Mandatory)
- **Zero-History Subagents:** Always spawn subagents with `fork_turns="none"` (use `fork_turns=1` only if the immediate previous turn's output is strictly required).
- **Mandatory Skill:** Before spawning ANY subagent, read and apply `.agents/skills/work-order/SKILL.md`.
- **Minimal Context Packet:** Never instruct a subagent to "read all docs." The orchestrator must pass a bounded **Work Order** containing only:
  1. `GOAL`: Single verifiable outcome.
  2. `FILES`: Exact file paths and line ranges to read/edit.
  3. `CONTRACT_SLICES`: Only the specific `§` sections of `PRODUCT.md` or `DESIGN.md` relevant to the task (omit if pure refactoring/bugfix).
  4. `VERIFY`: Exact narrow command (e.g., `cargo test <test_name>` or `python scripts/generate_icon.py --check`).
- **Context Discipline:**
  - Read files by line range (`sed -n` / sliced read), never dump large files whole.
  - Suppress noisy tool output: pass `--quiet` / narrow test filters; return only failing lines, diffs, and a <120-word summary to the parent.
  - Stop immediately on missing evidence or contract conflict; report the exact blocker without speculation.
- **Architectural Decisions:** Read relevant lines in `.project/DECISIONS.md` before proposing architectural changes or revisiting settled trade-offs. Record new settled trade-offs as one line (`[D-XX] Chose A; rejected B because C`).

## 2. Contract Routing Table (Read ONLY matching slices)
- **UI / CSS / Icons / Layout / A11y:** Read `DESIGN.md` (only affected `§1`–`§8`; read `§2` *only* when touching `assets/process-monitor.svg` or `.ico`).
- **Lifecycle / Tray / Picker / Startup:** Read `.project/PRODUCT.md §1`.
- **ConPTY / Jobs / Instance Guard / Config:** Read `.project/PRODUCT.md §2`.
- **Windows Service (SCM) / Network / Security:** Read `.project/PRODUCT.md §3`.
- **Logs / Terminal Viewer / Retention / Packaging:** Read `.project/PRODUCT.md §4`.
- **CI Dispatch / PR Readiness / Releases:** Read `.project/WORKFLOWS.md` (and `docs/RELEASING.md` only for releases).
- **Active Multi-Step Work:** Read `.project/PLAN.md` if present.

## 3. Core Engineering Invariants
- **Authority:** Explicit current owner instructions > active `.project/PLAN.md` > contracts (`PRODUCT.md`, `DESIGN.md`) > codebase.
- **Design:** KISS, YAGNI, native Windows/host APIs first. One authority per contract. Remove obsolete code cleanly (no shims, archives, or dead fallbacks). Never weaken assertions, extend timeouts, or alter pins to hide failures.
- **Boundaries:** No implicit `main` merge, release, repo-setting change, or host-machine modification. Keep unrelated changes separate. Never leak real user paths, tokens, or secrets into commits, logs, or PRs.
- **Reviewer Isolation:** For material changes, spawn one separate reviewer subagent (`fork_turns="none"`) given *only* `git diff` and the relevant contract `§` slice—never the full document set or implementation rationale.
- **Fresh Review:** Every material change requires one separate `reviewer` subagent (`fork_turns="none"`) given ONLY `git diff` and the affected contract `§`-sections.
- **Completion:** Keep PRs in Draft during work; remove completed `.project/PLAN.md` before marking Ready. Only the latest Ready CI run on the exact candidate head/base counts as integration evidence.
