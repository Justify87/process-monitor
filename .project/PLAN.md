# DSS – lifecycle boundary hardening
Goal: resolve review F01–F07 without expanding the architecture; preserve one EXE, existing Windows-2025 CI, service/foreground semantics, Job Object and ConPTY ownership.
- M01/F01: distinguish verified live activation from confirmed detach/stopping; bounded explicit activation coordination, no second owner; defer native tray creation until recovery succeeds.
- M02/F02: preserve cancellation throughout native picker preparation and modal display; no shadow supervisor state.
- M03/F03: close mutation gate then bounded graceful HTTP drain; cancel pending picker on shutdown, preserve workload cleanup and truthful failure.
- M04/F04/F05/F07: bounded responsive native control requests, diagnose essential wake failures, avoid general IPC framework; keep existing small transport.
- M05/F06: extend existing regression tests for activation during detach, native cancellation and real accepted shutdown; investigate run 49404037441 recovery failure without weakening assertions. Review exact candidate, retire plan before Ready validation. No merge/release without explicit authorization.
