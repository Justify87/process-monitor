# Architectural Decisions Log

One line per settled decision (`Chose A; rejected B because C`). Only revisit when new discriminating evidence invalidates the reason.

- [D-01] Chose plain HTTP + strict Host/Origin validation over built-in TLS/auth; rejected self-signed certs/tokens because local/Tailscale UX and single-EXE simplicity outweigh WAN auth (see PRODUCT.md §3).
- [D-02] Chose transient same-EXE STA picker process in a kill-on-close Job Object; rejected in-process COM file dialogs because modal UI must never block or risk the supervisor thread (see PRODUCT.md §1).
