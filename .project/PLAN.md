# Desktop supervisor lifecycle (DSL)

Goal: optional desktop exit policy, default keep-running, with one portable EXE and one authoritative supervisor. Existing SCM/foreground shutdown and Job Object/ConPTY ownership stay intact.

- DSL-01: split tray activation and native supervisor, verified endpoint and event-based detach, preserve startup/service choice and native picker.
- DSL-02: persist and expose the desktop exit policy, serialize confirmation with the actual saved setting, preserve existing data and API callers.
- DSL-03: adapt Windows/native/browser evidence to distinguish tray and supervisor identity, test real application PID/tree/terminal survival, reattach, stop policy, forced tray exit, cleanup and repeated activation.
- DSL-04: review race/cleanup/security behavior and UI, verify exact candidate on existing Windows CI; remove plan only when implementation/review complete. No merge or release without explicit authorization.

Implementation and first review corrections committed, including credential-safe event names and serialized reattachment. Native tests now cover the new two-process identity and lifecycle; Windows execution and a final review are still required. Initial implementation is not acceptance. Validate all native lifecycle behavior on the existing Windows-2025 runner.
