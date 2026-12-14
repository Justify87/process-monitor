# Active implementation plan — tray-first and inline console (PR #15)

Scope: owner means the monitor EXE itself, not managed workloads. Preserve the existing GUI subsystem, ConPTY launcher, SCM and one Windows-2025 CI runner. No speculative window-hiding flags.

- M01 / F01,F03,R02,R03: isolated native shell-launch observation, positive and negative controls, manual and login flag precedence matrix, repeat activation; record unresolved events and host identity. Investigate actual failure before changing product launch; no production observation or hooks.
- M02 / F02,F04,F08,F09,R01,R04: three viewer permits and one independent export permit, no redundant grant cap; explicit connection state and lazy native module. Preserve security, transcript semantics and control capacity.
- M03 / F05,F06,F07,R05–R07: compact font with adjustable zoom, fixed VT geometry, xterm-owned scrolling, native Tools disclosure; reuse detached rows across temporary disconnect, clear on auth change; exercise browser behavior.
- M04 / F10: replace obsolete README screenshots with actual validated captures.
- M05: review, run existing Windows validation, remove plan before frozen Ready candidate, verify acceptance. No merge or release without explicit authorization.

Status: R01–R07 implemented, with native and browser regression coverage added. v0.2.2 tag attestation confirms the shipped asset is GUI subsystem 2, matching its SHA-256. No speculative ConPTY or CLI changes; machine-specific flash remains unreproduced. R08: obsolete README references removed, current captures still pending Windows execution. Final acceptance requires the existing Windows validation; no new runner or workflow.