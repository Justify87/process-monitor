# Active implementation plan — tray-first and inline console (PR #15)

Scope: owner means the monitor EXE itself, not managed workloads. Preserve the existing GUI subsystem, ConPTY launcher, SCM and one Windows-2025 CI runner. No speculative window-hiding flags.

- M01 / F01,F03: observe native cold shell launch before readiness, positive control, fresh and saved opt-in config, repeat activation; investigate actual failure before changing product launch. Verify packaged GUI binary and actual startup.
- M02 / F02,F04,F08,F09: bounded shared viewer budget, explicit connection state, lazy components, native module separation when useful. Preserve security and transcript semantics.
- M03 / F05,F06,F07: single coherent terminal viewport, preserve expansion across navigation, compact action layout, exercise browser behavior.
- M04 / F10: replace obsolete README screenshots with actual validated captures.
- M05: review, run existing Windows validation, remove plan before frozen Ready candidate, verify acceptance. No merge or release without explicit authorization.

Status: M01 native observer and opt-in test implemented; reported machine-specific flash not yet reproduced. M02/M03 initial consolidation implemented; static review, runtime evidence, screenshots and final acceptance pending.
