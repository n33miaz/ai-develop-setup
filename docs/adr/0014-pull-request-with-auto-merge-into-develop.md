# 0014. Pull request with auto-merge into develop

Status: aceita em 14/11/2026; substituída em parte pela [ADR 0024](0024-agent-authored-commits.md) em 19/11/2026, quanto à forma de junção dos PRs com commits de autoria de agente; a exceção de push direto do administrador esteve na [ADR 0028](0028-maintainer-push-exception.md) de 15/11/2026 a 05/12/2026; desde então o bypass do administrador vale só para pull request ([ADR 0033](0033-maintainer-bypass-limited-to-pull-requests.md))

## Contexto
O fluxo é develop → homolog → main, e por enquanto a develop é a produção: o que entra nela é o que o computador do mantenedor passa a rodar.

## Decisão
"(a) PR obrigatório com o check verde e junção automática por rebase".

## Consequências
- Develop é a branch padrão: PR obrigatório, check `ci-ok`, junção automática por rebase, histórico linear, sem push forçado, regra válida também para administrador, sem revisor humano obrigatório e sem exigir branch atualizada.
- Homolog e main existem, protegidas e paradas, até o fim do período expresso.
- Branch de trabalho `feature/<issue>-<assunto>` ou `fix/<issue>-<assunto>`, apagada depois da junção.
- Nota de 21/11/2026: o fluxo também usa os prefixos `ci/` e `docs/`; a lista vigente está no [CONTRIBUTING.md](../../CONTRIBUTING.md#fluxo-de-branches).
- Antes de juntar, confere-se o resultado da execução mais recente do commit exato.

## Condição de reversão
Ligar "branch atualizada" se a develop ficar vermelha duas vezes por PRs incompatíveis; exigir revisor humano quando houver um segundo mantenedor; religar as promoções quando o mantenedor encerrar o período expresso.
