# CI, PR & Release Workflows

## 1. PR & Branch Lifecycle
- Open all development PRs as **Draft**.
- **Draft -> Ready sequence:**
  1. Implement all `WO-*` commits (from `.project/PLAN.md` or the OpenSpec change's `tasks.md`) on the feature branch and open a **Draft** PR.
  2. Run narrow CI (`scope=unit`, `scope=browser`, etc.) and fix any failures while still in **Draft**.
  3. Delete completed `.project/PLAN.md` (or run `openspec archive <name>` for an OpenSpec change) and freeze the candidate commit.
  4. Run **one** isolated zero-history `reviewer` pass on the frozen candidate (`git diff main..HEAD`).
  5. Mark **Ready** to trigger full `scope=all` validation.
- **Never push while Ready.** On any failure or base/head drift: switch back to **Draft**, fix/sync, re-run `reviewer` once if code changed, then mark **Ready** again. Only the newest Ready run on the exact candidate counts.

## 2. Narrow CI Iteration (`.github/workflows/windows.yml`)
- Required jobs: `release-logic`, `windows`.
- Never iterate on fixes with full CI runs. Dispatch `windows.yml` on the branch with narrow inputs:
  - `scope`: isolate a single failing step.
  - `test_filter`: target a specific Rust unit test (`unit`) or named section (`smoke`, `native`).
- **Cross-OS early check:** On non-Windows hosts, dispatch `scope=unit` right after Rust work orders are pushed—before moving to pure UI work—so Windows-only compile or test failures surface immediately.
- **Compact CI polling:** Never stream unfiltered `gh run watch` redraw output into agent context.
  - Prefer `gh run watch <id> --compact --exit-status` redirected to a temporary file (reading only the last ~25 lines), or poll with `gh run view <id> --json status,conclusion,jobs --jq '{status,conclusion,jobs:[.jobs[]|{name,conclusion}]}'`.
  - Read failed step logs only, bounded to the failing excerpt (e.g. `gh run view <id> --log-failed` capped to the last ~80 lines).
- Run the full suite **once** after all narrowed checks pass (via **Draft -> Ready**).
- **Evidence verification:** Check jobs/steps and check-run annotations APIs; read **only** logs of failed steps. Confirm `Candidate` notice (`HEAD`, parents, tree, `scope=all`) matches the synthetic merge of current `base` and `head`.

## 3. Release Execution (`docs/RELEASING.md`)
- Trigger via **Actions -> Release** on `main` (leave checkboxes off for standard preview). Merging alone never publishes.
- Stable release checkbox requires completed real-PC acceptance (ComfyUI, SmartGallery, FileBrowser Quantum, ConPTY, UAC, desktop + service modes).

## 4. Work Orders & Independent Verification
- Write one work order for one implementation unit with one cohesive acceptance-criteria section; it may contain multiple checks for that deliverable. Split independent Done-when outcomes into separate orders. Keep work orders short and self-contained; include exact `path:start-end` pointers, relevant contract slices, and narrow verification commands.
- Plan, implementation, and verification happen in separate sessions. Each implementation step ends in one commit whose subject references its work order ID (`wo-<ID>: <summary>`).
- Run the independent zero-history `reviewer` **once** on the frozen candidate after narrow CI passes and `.project/PLAN.md` is removed. Provide only the acceptance criteria, relevant contract slices, and candidate diff—never implementation-chat history or rationale.
- Keep settled decisions in `.project/DECISIONS.md` beside the specification, one concise `chose A; rejected B because C` entry per decision.
