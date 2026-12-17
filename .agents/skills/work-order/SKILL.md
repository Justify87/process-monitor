---
name: work-order
description: Repository work-order template for one-unit implementation steps and isolated verification sessions.
---

# Work-Order Protocol

Use this template for implementation and verification work, including subagents. Keep each work order self-contained and bounded. Never dump entire contract files, full logs, or conversational history into an implementation or verification context.

Plan, implementation, and verification must run in separate sessions. The verifier must receive only the acceptance criteria, affected contract slices, and diff, without the implementation session's rationale.

## 1. Pre-Spawn Slicing & Splitting Rules
1. **One Work Order = One Unit:** Each work order has **one** single deliverable and **one** set of acceptance criteria. If a task has two independent "done when" conditions, split it into two sequential work orders.
2. **Locate Exact Targets First:** Run `rg` or inspect file headers before opening an implementation session so the order contains exact `path:line` ranges instead of asking the implementer to search blindly.
3. **Slice Contracts & Decisions:** Include ONLY the 2–5 specific bullets from `.project/PRODUCT.md`, `DESIGN.md`, or `.project/DECISIONS.md` that apply to this exact unit. Keep settled decisions in `.project/DECISIONS.md` beside the specification, one concise line per decision.
4. **Commit per step:** Each implementation order ends with one atomic commit whose subject references the order ID.
5. **Match Role to Session:**
   - `scout`: Read-only codebase/log lookup; returns `file:line` pointers only.
   - `implementer`: Executes one unit within strict file scope, runs narrow self-checks, and creates one atomic commit referencing the work order ID. Independent verification remains in a separate session.
   - `reviewer`: Separate verification session (`fork_turns="none"`) receiving **only** the acceptance criteria, affected contract `§`-rules, and `git diff`—never the implementer's rationale or implementation-session history.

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
- Done when: <one acceptance section containing the checks required to prove this deliverable, plus narrow verification commands>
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
