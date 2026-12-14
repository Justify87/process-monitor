# Native Dialog Isolation (NDI)

Owner-approved scope: PR #16, one EXE, transient picker role, independent kill-on-close job, no ConPTY or configuration authority in host. Preserve DSS and protected service consent, existing API/UI, workload ownership, data and current CI architecture.

- NDI-M01 — Investigated; exact historical stall not verified. Verify root cause: run 49413243534 / job 152093928849 confirms native recovery and tray modal shutdown passed, then detached picker shutdown timed out after 15 s. HEAD 95934f4f75bb967daebcf3bc27527d21111e3fdc, base f999f80905683d55b8ffbbee592699b93344d816. Source confirms modal Show on the supervisor message thread; exact stalled stage not proven. Inspect artifact and add stage diagnostics to distinguish workload cleanup, HTTP drain, picker termination and runtime exit.
- NDI-M02 — Implemented, Windows evidence pending. Retain COM selection in isolated STA role; atomic JOB_LIST, explicit inherited result handle, bounded protocol, cancellation and verified process exit. No polling, new dependencies or persistent workers.
- NDI-M03 — Implemented, Windows evidence pending. Remove supervisor modal pump coupling, inbox, message IDs and reentrant Close. Keep session notifications and shared native admission for picker/admin. Stop gate and explicit picker cleanup before successful shutdown; preserve existing HTTP contract.
- NDI-M04 — Tests updated; validation pending. Unit protocol/ownership tests and real Windows selection/cancel, host crash, blocked host, request cancellation, shutdown and unexpected supervisor death; verify exact host identity, no duplicate interactions, existing browser/SCM/recovery/Explorer/ConPTY and idle evidence. Do not weaken existing limits.
- NDI-M05 — Fresh static review, correct findings, review corrections, remove plan, freeze and Ready for full exact candidate CI (both jobs, actual merge tree, logs/artifacts). No merge or release without explicit owner authorization.

Development validation: use existing Windows-2025 workflow only; no workflow changes. Fail closed on missing Windows evidence.
