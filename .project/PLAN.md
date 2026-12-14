# Desktop supervisor lifecycle (DSL)

Goal: optional desktop exit policy, default keep-running, with one portable EXE and one authoritative supervisor. Existing SCM/foreground shutdown and Job Object/ConPTY ownership stay intact.

- DSL-01: split tray activation and native supervisor, verified endpoint and event-based detach, preserve startup/service choice and native picker.
- DSL-02: persist and expose the desktop exit policy, serialize confirmation with the actual saved setting, preserve existing data and API callers.
- DSL-03: adapt Windows/native/browser evidence to distinguish tray and supervisor identity, test real application PID/tree/terminal survival, reattach, stop policy, forced tray exit, cleanup and repeated activation.
- DSL-04: review race/cleanup/security behavior and UI, verify exact candidate on existing Windows CI; remove plan only when implementation/review complete. No merge or release without explicit authorization.

Implementation and first review corrections committed, including credential-safe event names and serialized reattachment. Native tests now cover the new two-process identity and lifecycle; Windows execution and a final review are still required. Initial implementation is not acceptance. Validate all native lifecycle behavior on the existing Windows-2025 runner.

## Application Identity & Instance Protection (AIIP)

Stacked on DSL; preserve original EXE/BAT/CMD launch, ConPTY, owned process trees, and Windows-2025 CI. No external adoption or termination. Native local read-only process snapshot, explicit uncertainty, confirmed detection profile; no BAT parsing or additional periodic scanner.

- AIIP-01: typed native WMI discovery and deterministic matching; validate PID creation identity, path and arguments; dependency lock and pure tests.
- AIIP-02: gate all launch paths with protection and cross-entry reservation, pause conflicts without retry loops; warning for duplicate configurations; migration and explicit override.
- AIIP-03: editor and managed/external learning candidates, confirmed profile, explicit status refresh with timestamps, no raw external command lines; preserve running generations when only detection changes.
- AIIP-04: actual Windows and browser evidence (batch exits, external and distinct Python instances, ambiguity, updates, concurrency, allow multiple, cancellation and service boundaries); review, correct, remove plan only after completed work. No merge or release until owner authorizes.
