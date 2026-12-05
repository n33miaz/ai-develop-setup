<!-- PR title: descriptive, in English, like the issue title (no type(scope): prefix, no trailing period, up to 72 characters). The commit format applies to commits only. -->

## What changed

## Why

## How to test

## Checklist
- [ ] P1 Cohesion: each module touched has a single responsibility, stated in one sentence
- [ ] P2 Coupling: only contracts between modules; `core/` does not import `adapters/`
- [ ] P3 Security: no secret, credential or other user's data exposed
- [ ] P4 Prevention: what stops this error from coming back is in the code, the hook or CI
- [ ] P5 Mitigation: worst case, ceiling and plan B are known
- [ ] P6 Repair: the change can be undone and the failure detected; a fixed bug comes with a regression test
- [ ] P7 Continuous improvement: I know what to measure to tell whether it got better
- [ ] P8 Parameterization: a choice with more than one reasonable option became a key with a default and instructions
- [ ] tests run and behavior exercised (compiling is not enough)
- [ ] no personal or employer data, and no internal planning codes

Closes #
