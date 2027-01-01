# Architecture decision records

Uma decisão por arquivo. Número nunca é reutilizado; decisão substituída ganha um registro novo que aponta para o antigo.

| Nº | Decisão | Status |
|---|---|---|
| [0001](0001-proprietary-source-available-license.md) | 0001. Proprietary, source-available license | aceita |
| [0002](0002-rust-for-the-core.md) | 0002. Rust for the core | aceita |
| [0003](0003-separate-pty-host-process.md) | 0003. Separate PTY host process | aceita |
| [0004](0004-local-sqlite-no-cloud-database.md) | 0004. Local SQLite, no cloud database for now | aceita |
| [0005](0005-column-level-encryption.md) | 0005. Column-level encryption at rest | aceita |
| [0006](0006-urn-namespace-for-contracts.md) | 0006. URN namespace for contracts | aceita |
| [0007](0007-tauri-shell-from-the-first-milestone.md) | 0007. Tauri shell from the first milestone | aceita |
| [0008](0008-relay-worker-as-first-remote-transport.md) | 0008. Relay Worker as the first remote transport | aceita |
| [0009](0009-elevation-by-uac-signed-broker-later.md) | 0009. Elevation by UAC now, signed broker later | aceita |
| [0010](0010-api-key-for-automation-agy-headless-on-demand.md) | 0010. API key for automation, headless agy only on demand | substituída em parte |
| [0011](0011-single-ai-co-author-per-commit.md) | 0011. Single AI co-author per commit | substituída em parte |
| [0012](0012-dco-blocks-commit-signature-warns.md) | 0012. DCO and format block, commit signature warns | aceita |
| [0013](0013-only-fast-checks-block.md) | 0013. Only fast checks block | aceita |
| [0014](0014-pull-request-with-auto-merge-into-develop.md) | 0014. Pull request with auto-merge into develop | substituída em parte |
| [0015](0015-ci-built-artifact-with-verified-self-update.md) | 0015. CI-built artifact with verified self-update | aceita |
| [0016](0016-sanitized-public-issue-per-delivery.md) | 0016. Sanitized public issue per delivery | aceita |
| [0017](0017-date-and-commit-versioning-during-express.md) | 0017. Date-and-commit versioning during the express period | substituída pela 0025 |
| [0018](0018-mpl-2-0-exception-for-the-tauri-dependency-tree.md) | 0018. MPL-2.0 exception for the Tauri dependency tree | aceita em 24/11/2026 |
| [0019](0019-descriptive-issue-and-pr-titles.md) | 0019. Descriptive issue and pull request titles | aceita |
| [0020](0020-local-api-authentication.md) | 0020. Local API authentication | aceita em 24/11/2026 |
| [0021](0021-storage-atomic-file-and-cipher.md) | 0021. Atomic storage file and authenticated column encryption | aceita em 24/11/2026 |
| [0022](0022-account-profile-folders-and-automatic-switching.md) | 0022. Account profile folders and automatic account switching (substitui em parte a 0010) | substituída em parte pela 0031 |
| [0023](0023-remote-session-encryption.md) | 0023. Remote session encryption | aceita em 24/11/2026; escolha da biblioteca Noise em aberto |
| [0024](0024-agent-authored-commits.md) | 0024. Agent-authored commits (substitui em parte a 0011 e a 0014) | aceita |
| [0025](0025-semver-dev-prereleases-until-first-installer.md) | 0025. SemVer dev pre-releases until the first installer (substitui a 0017) | aceita |
| [0026](0026-operating-system-vault.md) | 0026. Operating system vault for product secrets | aceita em 28/11/2026 |
| [0027](0027-session-handoff.md) | 0027. Session handoff | aceita em 28/11/2026 |
| [0028](0028-maintainer-push-exception.md) | 0028. Maintainer direct push exception | substituída pela 0033 |
| [0029](0029-installer-v0-1-0.md) | 0029. Installer for v0.1.0 | aceita em 06/12/2026 |
| [0030](0030-maintainer-only-commit-authorship.md) | 0030. Commits só do mantenedor | aceita em 30/11/2026 |
| [0031](0031-managed-instructions-block-exception.md) | 0031. Managed block in tool instructions files (substitui em parte a 0022) | aceita em 03/12/2026 |
| [0032](0032-host-tuning-defaults-for-executors.md) | 0032. Host tuning defaults for agent executors | proposta |
| [0033](0033-maintainer-bypass-limited-to-pull-requests.md) | 0033. Maintainer bypass limited to pull requests (substitui a 0028) | aceita em 05/12/2026 |
| [0034](0034-resume-after-usage-limit.md) | 0034. Resume after the usage limit (esclarece a 0027) | proposta |
| [0035](0035-tool-access-for-headless-agents.md) | 0035. Tool access for headless agents (CLI first, MCP on demand) | proposta |
| [0036](0036-memory-layers.md) | 0036. Memory layers: one source per kind of information (complementa a 0027 e a 0031) | aceita em 01/01/2027 |
| [0037](0037-queue-task-execution.md) | 0037. Queue task execution (`queue.add` e executor, em duas fatias) | aceita em 01/01/2027 |
| [0038](0038-worker-role-for-a-second-machine.md) | 0038. Worker role for a second machine (complementa a 0023 e a 0037) | proposta |
| [0039](0039-daemon-readiness-check-after-update.md) | 0039. Daemon readiness check after an update (detalha a 0015) | aceita em 01/01/2027 |
| [0040](0040-native-session-recorder.md) | 0040. Native session recorder (complementa a 0036) | aceita em 01/01/2027 |
| [0041](0041-status-line-settings-writes.md) | 0041. Status line settings writes (substituiria em parte a 0031 e a 0022) | proposta |
