# 0030. Commits só do mantenedor

Status: aceita em 30/11/2026. Substitui a [ADR 0024](0024-agent-authored-commits.md) quanto à autoria dos commits.

## Contexto
A [ADR 0024](0024-agent-authored-commits.md) fez da conta do agente a autora dos commits, com o mantenedor como coautor (`ai_attribution = "agent-author"`). O mantenedor decidiu que, daqui em diante, os commits do projeto têm um autor só: ele.

## Decisão
- `ai_attribution` passa a `"executor"`, sem `ADS_AI_AUTHOR`: o hook não acrescenta coautor, e o commit é feito com o Git diretamente, com a identidade do mantenedor.
- `tools/commit-as-agent.sh` deixa de ser usado.
- O modo `"executor"` é transitório: ele ainda aceita os commits antigos com coautor que estão em PRs abertos, então nenhum PR trava. Quando não houver mais PR aberto com esses commits, `ai_attribution` passa a `"none"`, que recusa qualquer `Co-authored-by`.
- Os commits do Dependabot continuam sendo a única exceção: o workflow `dependabot-coauthor.yml` acrescenta o mantenedor como coautor em PRs `dependabot/*` ainda não juntados (conforme `CONTRIBUTING.md`, "Dependências").
- A forma de junção (merge commit) não muda.

## Consequências
- Commits novos com coautor ou com autor diferente do mantenedor são erro de processo e devem ser refeitos antes do PR.
- O histórico já juntado não é reescrito.
