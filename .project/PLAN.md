# Milestone ledger
Semantics: IDs immutable; states PLANNED / IMPLEMENTED / VERIFIED / BLOCKED. Review gates record evidence, risks, and follow-up. No VERIFIED without executed evidence. Separate review pass after each milestone, not an external reviewer.
| ID | Depends | Tasks | Gate |
|---|---|---|---|
| M01 | — | T01 repo and shortcut inventory; T02 research; T03 scope/threat model | R01 |
| M02 | M01 | T04 config validation; T05 process tree ownership; T06 state machine/restart; T07 tests | R02 |
| M03 | M02 | T08 loopback API/auth; T09 dashboard; T10 SCM lifecycle | R03 |
| M04 | M03 | T11 example/config/install docs; T12 Windows CI/smoke; T13 final acceptance | R04 |
Status: M01 IMPLEMENTED, M02–M04 PLANNED. Review files are authoritative for verification.
