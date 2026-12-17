---
name: work-order
description: Mandatory context-slicing and prompt template whenever delegating tasks or reviews to subagents with fork_turns="none".
---

# Subagent Work-Order Protocol

Whenever spawning a subagent, construct the task prompt strictly from this template. Never dump entire contract files, full logs, or conversational history into the prompt.

## 1. Pre-Spawn Slicing & Splitting Rules
1. **One Work Order = One Unit:** Each work order has **one** single deliverable and **one** set of acceptance criteria. If a task has two independent "done when" conditions, split it into two sequential work orders.
2. **Locate Exact Targets First:** Run `rg` or inspect file headers in the parent before spawning so you pass exact `path:line` ranges instead of letting the subagent search blindly.
3. **Slice Contracts & Decisions:** Include ONLY the 2–5 specific bullets from `.project/PRODUCT.md`, `DESIGN.md`, or `.project/DECISIONS.md` that apply to this exact unit.
4. **Match Role to Session:**
   - `scout`: Read-only codebase/log lookup; returns `file:line` pointers only.
   - `implementer`: Executes one unit within strict file scope, verifies it, and creates one atomic commit referencing the work order ID.
   - `reviewer`: Separate verification session (`fork_turns="none"`) receiving **only** the acceptance criteria, affected contract `§`-rules, and `git diff`—never the implementer's rationale.

## 2. Mandatory Work-Order Template

```text
Work Order: WO-<ID> — <Short single-unit title>
Role: <scout | implementer | reviewer> (fork_turns="none")

Context Slice:
- Target files: <exact paths + line ranges>
- Contract & decisions: <2–5 exact §-rules from PRODUCT.md/DESIGN.md + relevant 1-line entries from DECISIONS.md>
- Existing helpers/types: <relevant signatures or invariants to reuse>

Task (Single Deliverable):
- <One atomic change or verification goal>

Constraints:
- Do NOT touch <out-of-scope files/modules>.
- No new dependencies, no weakened tests/timeouts, no verbose output dumps.

Acceptance Criteria & Output:
- Done when: <single testable condition + quiet command, e.g. cargo test -q module_name>
- Commit (implementer only): Commit this step locally with message `wo-<ID>: <short summary>` once green.
- Return ONLY (<150 words):
  1. Status: PASS | FAIL | BLOCKER
  2. Changed/Inspected: `<path>:<lines>` (and commit SHA if committed)
  3. Findings/Notes: <bullet summary, no raw file dumps>
```

## 3. Anti-Patterns to Reject
- Never combine two unrelated deliverables into one work order.
- Never write "see above", "as discussed", or "read the contracts".
- Never pass `fork_turns="all"`.
- Never pass implementation explanations to a `reviewer` session.
