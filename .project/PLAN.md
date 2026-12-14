# Application Identity & Instance Protection (AIIP)

Integrated baseline DSS + NDI (#16); preserve original EXE/BAT/CMD launch, ConPTY, owned process trees, isolated picker lifecycle, and Windows-2025 CI. No external adoption or termination. Native local read-only process snapshot, explicit uncertainty, confirmed detection profile; no BAT parsing or additional periodic scanner.

- AIIP-01: typed native WMI discovery and deterministic matching; validate PID creation identity, path and arguments; dependency lock and pure tests.
- AIIP-02: gate all launch paths with protection and cross-entry reservation, pause conflicts without retry loops; warning for duplicate configurations; migration and explicit override.
- AIIP-03: editor and managed/external learning candidates, confirmed profile, explicit status refresh with timestamps, no raw external command lines; preserve running generations when only detection changes.
- AIIP-04: actual Windows and browser evidence (batch exits, external and distinct Python instances, ambiguity, updates, concurrency, allow multiple, cancellation and service boundaries); review, correct, remove plan only after completed work. No merge or release until owner authorizes.

- AIIP-05: synchronize with merged DSS/NDI and verify internal role exclusion, shutdown bounds, existing test fixtures and exact locked build; final review and full Ready CI. No merge or release authorization.
