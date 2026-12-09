# Milestone ledger
Semantics: IDs immutable; states PLANNED / IMPLEMENTED / VERIFIED / BLOCKED. Review gates record evidence, risks, and follow-up. No VERIFIED without executed evidence. Separate review pass after each milestone, not an external reviewer.
| ID | Depends | Tasks | Gate | Status |
|---|---|---|---|---|
| M01 | — | T01 repo and shortcut inventory; T02 research; T03 scope/threat model | R01 | IMPLEMENTED |
| M02 | M01 | T04 config validation; T05 process tree ownership; T06 state machine/restart; T07 tests | R02 | IMPLEMENTED |
| M03 | M02 | T08 loopback API/auth; T09 dashboard; T10 SCM lifecycle | R03 | IMPLEMENTED |
| M04 | M03 | T11 example/config/install docs; T12 Windows CI/smoke; T13 final acceptance | R04 | CI verified at 403b4a0; local acceptance open |
| M05 | M04 | [Reliability hardening](M05.md), T14–T20 | G05 | IMPLEMENTED; CI/local gates pending |
| M06 | M05 | [Release automation](M06.md), T21–T24 | R06 | IMPLEMENTED; validation pending |
| M07 | M06 | [Release reliability](M07.md), T25–T30 | G07 | IMPLEMENTED; CI/live gates pending |
| M08 | M07 | [Standalone app](M08.md), T31–T35 | G08 | CI passed at 2d673fe; follow-up and target-PC gates open |
| M09 | M08 | [Complete desktop experience](M09.md), T36–T43 | G09 | PLANNED |
Release gate: Windows CI must pass, lockfile committed, and the actual three local apps must pass manual smoke in foreground and service modes. Do not mark READY solely on static reviews.
