---
name: work-order
description: Repository work-order template for one-unit implementation steps and isolated verification sessions.
---
# Work-Order Protocol

Use this template for implementation and verification work, including subagents. Keep each work order self-contained and bounded. Never dump entire contract files, full logs, or conversational history into an implementation or verification context.

Plan, implementation, and verification must run in separate sessions. The verifier must receive only the acceptance criteria, affected contract slices, and diff, without the implementation session's rationale.

## 1. Pre-Spawn Slicing & Splitting Rules
1. **One Work Order = One Unit:** Each work order has **one** single deliverable and **one** set of acceptance criteria. If a task has two independent "done when" conditions, split it into two sequential work orders.
2. **Locate Exact Targets First:** Run `rg -n` or spawn one read-only `scout` (lightweight/fast model tier, zero-history) so the order contains exact `path:start-end` ranges instead of asking the implementer to search blindly or loading >150-line files into the parent session.
3. **Pointers over Copies:** Pass `path:start-end` ranges, symbol names, and 2–5 short contract bullets from `.project/PRODUCT.md`, `DESIGN.md`, or `.project/DECISIONS.md`—never paste full file sections or redundant code blocks into the work order.
4. **Commit per step:** Each implementation order ends with one atomic commit whose subject references the order ID.
5. **Match Role to Session:**
   - `scout`: Read-only codebase/log lookup on a lightweight/fast model tier; returns `path:start-end` pointers only (<100 words).
   - `implementer`: Executes one unit within strict file scope, runs narrow self-checks, and creates one atomic commit referencing the work order ID. Independent verification remains in a separate session.
   - `reviewer`: Single isolated zero-history verification session run **once** on the frozen candidate (after narrow CI passes and `.project/PLAN.md` is removed), receiving **only** the acceptance criteria, affected contract `§`-rules, and `git diff`—never the implementer's rationale or implementation-session history.

## 2. Mandatory Work-Order Template

```text
Work Order: WO-<ID> — <Short single-unit title>
Role: <scout | implementer | reviewer> (isolated zero-history session)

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
- Never share full parent conversation history with a subagent.
- Never pass implementation explanations to a `reviewer` session.
- Never run redundant reviewer passes before narrow CI is green unless explicitly requested.
