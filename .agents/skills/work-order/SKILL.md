---
name: work-order
description: Mandatory context-slicing and prompt template whenever delegating tasks or reviews to subagents with fork_turns="none".
---

# Subagent Work-Order Protocol

Whenever spawning a subagent, construct the task prompt strictly from this template. Never dump entire contract files, full logs, or conversational history into the prompt.

## 1. Pre-Spawn Slicing Rules

1. **Locate exact targets first:** Run `rg` or inspect file headers in the parent before spawning so you pass exact file paths and line ranges instead of letting the subagent search blindly.
2. **Slice contracts to §-anchors:** Copy or reference ONLY the 2–5 specific bullets from `.project/PRODUCT.md` or `DESIGN.md` that apply to this unit of work.
3. **Match role to task:**
   - **scout / explorer:** Read-only codebase/log lookup; return `file:line` pointers only.
   - **implementer:** Code/test changes within strict file scope.
   - **reviewer:** Fresh audit (`fork_turns="none"`) receiving ONLY `git diff` + affected § rules (never the implementer's explanation).

## 2. Mandatory Work-Order Template

```text
Work Order: <Short action title>
Role: <scout | implementer | reviewer> (fork_turns="none")

Context Slice:
- Target files: <exact paths + line ranges>
- Contract rules: <2–5 exact rules or §-references from PRODUCT.md / DESIGN.md>
- Existing helpers/types: <relevant signatures or invariants to reuse>

Task:
- <Concrete, atomic deliverable 1>
- <Concrete, atomic deliverable 2>

Constraints:
- Do NOT touch <out-of-scope files/modules>.
- No new dependencies, no weakened tests/timeouts, no verbose output dumps.

Verification & Output Format:
- Run: `<quiet command, e.g. cargo test -q module_name>` (inspect full logs ONLY on failure).
- Return ONLY (<150 words):
  1. Status: PASS | FAIL | BLOCKER
  2. Changed/Inspected: `<path>:<lines>`
  3. Findings/Notes: <bullet summary, no raw file dumps>
