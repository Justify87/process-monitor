# CI, PR & Release Workflows

## 1. PR & Branch Lifecycle
- Open all development PRs as **Draft**.
- **Draft -> Ready:** Complete implementation and isolated review, delete completed `.project/PLAN.md`, freeze candidate, mark **Ready** to trigger full validation.
- **Never push while Ready.** On any failure or base/head drift: switch back to **Draft**, fix/sync, re-review, then mark **Ready** again. Only the newest Ready run on the exact candidate counts.

## 2. Narrow CI Iteration (`.github/workflows/windows.yml`)
- Required jobs: `release-logic`, `windows`.
- Never iterate on fixes with full CI runs. Dispatch `windows.yml` on the branch with narrow inputs:
  - `scope`: isolate a single failing step.
  - `test_filter`: target a specific Rust unit test (`unit`) or named section (`smoke`, `native`).
- Run the full suite **once** after all narrowed checks pass.
- **Evidence verification:** Check jobs/steps and check-run annotations APIs; read **only** logs of failed steps. Confirm `Candidate` notice (`HEAD`, parents, tree, `scope=all`) matches the synthetic merge of current `base` and `head`.

## 3. Release Execution (`docs/RELEASING.md`)
- Trigger via **Actions -> Release** on `main` (leave checkboxes off for standard preview). Merging alone never publishes.
- Stable release checkbox requires completed real-PC acceptance (ComfyUI, SmartGallery, FileBrowser Quantum, ConPTY, UAC, desktop + service modes).

## 4. Work Orders & Independent Verification
- Write one work order for one implementation unit with one cohesive acceptance-criteria section; it may contain multiple checks for that deliverable. Split independent Done-when outcomes into separate orders. Keep work orders short and self-contained; include exact files, relevant contract slices, and narrow verification commands.
- Plan, implementation, and verification happen in separate sessions. Each implementation step ends in one commit whose subject references its work order ID (wo-<ID>: <summary>).
- The independent verifier receives only the acceptance criteria, relevant contract slices, and candidate diff. Do not provide implementation-chat history or rationale.
- Keep settled decisions in .project/DECISIONS.md beside the specification, one concise chose A; rejected B because C entry per decision.
