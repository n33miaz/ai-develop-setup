# Review style guide

Write every review comment in English, technical and factual. Report only
defects with real impact; do not restate the diff and do not suggest
cosmetic changes.

The binding rules are in [AGENTS.md](../AGENTS.md) and
[CONTRIBUTING.md](../CONTRIBUTING.md). Read them first; this file only sets
priorities and does not replace them.

## Priorities by area

- `crates/core`, `crates/child-env`: policy and logic must not depend on
  `crates/adapters`. Child processes must not inherit authentication
  variables.
- `crates/adapters`: adapters only adapt. Flag any read, copy, log or change
  of a tool's login material, and any login or logout command.
- `crates/storage`, `crates/e2e`: sensitive columns stay encrypted; keys and
  secrets never reach logs or errors; remote commands stay signed.
- `crates/daemon`, `crates/ptyhost`, `crates/launcher`, `crates/private-dir`:
  least privilege, private folder permissions, user isolation, no
  destructive action without dry-run and confirmation.
- `contracts/schemas`: a change to a published schema needs a new version,
  golden files and regenerated types in the same commit.
- `ui`: user-facing text goes through i18n (en, pt-BR); no hard-coded text.
- `.github`, `defaults`, `tools`: actions pinned by commit SHA, no new
  secret exposure, behavior with more than one reasonable choice stays a
  documented setting with a default.

## Everywhere

- A bug fix without a regression test that fails without the fix.
- Secrets, tokens, `.env` files, databases, logs or personal data in the
  diff.
- Names of people, employers or private projects, and internal planning
  codes, in code, comments, tests or docs.
- Dependencies with a license incompatible with closed distribution (GPL,
  AGPL).
- Missing tests for new behavior, or tests that only check that code
  compiles.

Generated files and lockfiles are ignored; review their source instead.
