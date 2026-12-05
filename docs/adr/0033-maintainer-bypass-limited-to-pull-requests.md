# 0033. Maintainer bypass limited to pull requests

Status: aceita em 05/12/2026; substitui a [ADR 0028](0028-maintainer-push-exception.md)

## Contexto

A ADR 0028 mantinha no ruleset `protected-branches-base` um bypass do papel de administrador com `bypass_mode: always`, que permitia push direto em `develop`, `homolog` e `main`. As junções do repositório passam por pull request com `ci-ok` verde e não dependem de push direto.

## Decisão

O bypass do papel de administrador (`RepositoryRole` com `actor_id` 5) passa a `bypass_mode: pull_request`. Push direto nas três branches é recusado para todos, inclusive o mantenedor. **Agentes nunca usam o bypass**: seguem por PR com `ci-ok` verde, sem `--admin`.

## Consequências

- Toda mudança nas três branches protegidas passa por um pull request.
- O mantenedor ainda pode usar o bypass para juntar um PR que não cumpra as regras.
- Correção urgente também abre PR.

## Condição de reversão

Se uma correção não puder passar por PR, volte o bypass para `always` enviando o ruleset com esse valor (veja [docs/rulesets.md](../rulesets.md)).
