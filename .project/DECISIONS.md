# Architectural Decisions Log

One line per settled decision (`Chose A; rejected B because C`). Only revisit when new discriminating evidence invalidates the reason.

- [D-01] Chose plain HTTP + strict Host/Origin validation over built-in TLS/auth; rejected self-signed certs/tokens because local/Tailscale UX and single-EXE simplicity outweigh WAN auth (see PRODUCT.md §3).
- [D-02] Chose transient same-EXE STA picker process in a kill-on-close Job Object; rejected in-process COM file dialogs because modal UI must never block or risk the supervisor thread (see PRODUCT.md §1).
- [D-03] Chose per-application one-shot actions stored in the user's process configuration and invoked by stable IDs; rejected command text supplied by the browser because persisted configuration must remain the execution authority.
- [D-04] Chose the existing launch resolver, ConPTY, Job Objects, and terminal-history store for action runs; rejected a second execution and logging stack because it would duplicate safety and lifecycle behavior.
- [D-05] Chose desktop/foreground-only action execution; rejected SCM support because service identity, Session 0, and protected storage have different security and interaction boundaries.
- [D-06] Chose an optional stopped-app gate and optional confirmation, with no automatic app stop/start; rejected hidden lifecycle changes because an action click must not alter the managed application's state without an explicit user command.
- [D-07] Chose named built-in SVG icons; rejected arbitrary Unicode/emoji and user-provided artwork because it conflicts with the existing icon contract and produces inconsistent rendering and accessibility.
- [D-08] Chose one-shot action runs without autostart, restart/retry policy, or health checks; rejected treating actions as managed applications because they are occasional operations, not long-running workloads.
- [D-09] Chose to extend the existing terminal-history metadata compatibly for action identity; rejected a separate action log store because that would split retention, truncation, and viewer behavior.
