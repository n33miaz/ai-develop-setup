# Review guide

The project rules live in `AGENTS.md` (principles P1 to P8 and the safety rules) and `CONTRIBUTING.md` (branches, commits, tests and public text). This guide only sets review priorities.

## Priorities

1. Data loss: anything that can delete, move or overwrite user files without the gate's decision.
2. Security: secrets, credentials and personal data must not reach logs, error messages, child process environments or public text.
3. A fixed bug comes with a regression test that fails without the fix.
4. A choice with more than one reasonable option becomes a parameter with a default (P8).

## Sensitive areas

- `crates/core/src/gate/**`: decides what may delete, move or overwrite files. Flag any path that can reach outside the workspace and any change without a regression test.
- `crates/adapters/fs/**`: runs only what the gate licensed. Flag deletions or moves without a gate decision.
- `crates/storage/**`: sensitive fields stay encrypted per column and users stay isolated. Flag plaintext secrets, logs of sensitive data and cross-user reads.
- `crates/daemon/**`: runs as a regular user, authenticates the local API and never collects or forwards AI CLI credentials. Flag leaks into child process environments.
- `crates/shell/**`: the bridge sends the token only after the daemon proof. Flag any widening of what reaches the window over IPC.
- `contracts/schemas/**`: the generated Rust and TypeScript types come from these schemas; never edit generated code by hand.
- `**/*.md`: public text describes the subject and the outcome, with no internal process history, planning codes, personal data or local machine paths.

## Comments

Report defects with a concrete failure scenario (input, state, wrong result). Skip formatting and lint preferences already enforced by rustfmt, clippy and CI.
