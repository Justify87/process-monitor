# Active implementation plan — tray-first and inline console (PR #15)

Scope: owner means the monitor EXE itself, not managed workloads. Preserve the existing GUI subsystem, ConPTY launcher, SCM and one Windows-2025 CI runner. No speculative window-hiding flags.

- M01 / F01,F03: observe native cold shell launch before readiness, positive control, fresh and saved opt-in config, repeat activation; investigate actual failure before changing product launch. Verify packaged GUI binary and actual startup.
- M02 / F02,F04,F08,F09,R01,R04: three viewer permits and one independent export permit, no redundant grant cap; explicit connection state and lazy native module. Preserve security, transcript semantics and control capacity.
- M03 / F05,F06,F07,R05–R07: compact font with adjustable zoom, fixed VT geometry, xterm-owned scrolling, native Tools disclosure; reuse detached rows across temporary disconnect, clear on auth change; exercise browser behavior.
- M04 / F10: replace obsolete README screenshots with actual validated captures.
- M05: review, run existing Windows validation, remove plan before frozen Ready candidate, verify acceptance. No merge or release without explicit authorization.

Status: M01 native cold/repeat startup observer, short-lived positive control and opt-in test implemented. Published v0.2.2 tag attestation confirms the shipped asset is already GUI subsystem 2, matching its SHA-256; no speculative ConPTY or CLI changes. Reported machine-specific flash remains unreproduced. M02/M03 implemented with targeted browser capacity, failure/reconnect, lazy instantiation and navigation regressions. M04 obsolete README screenshots no longer referenced; actual replacement images must come from the current Windows evidence. Existing CI runner/workflow unchanged. M05 Windows execution, image replacement and final acceptance remain pending.
