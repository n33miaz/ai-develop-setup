# 0028. Maintainer direct push exception

Status: aceita em 28/11/2026; em vigor de 15/11/2026 a 05/12/2026; substituída pela [ADR 0033](0033-maintainer-bypass-limited-to-pull-requests.md)

## Contexto

O ruleset `protected-branches-base` cobre `develop`, `homolog` e `main` com as mesmas regras: PR obrigatório, check `ci-ok`, sem force-push, sem exclusão de branch. A regra original (ADR 0014) previa que valesse também para o administrador. Em 15/11/2026 o mantenedor decidiu permitir o bypass do administrador para poder fazer push direto quando necessário.

## Decisão

A exceção de bypass do papel de administrador do repositório (`RepositoryRole` com `actor_id` 5, `bypass_mode: always`) fica no ruleset. Só o mantenedor a usa; **agentes nunca a usam**. Agentes seguem sempre por PR com `ci-ok` verde, sem `--admin` e sem push direto.

## Consequências

- O mantenedor pode fazer push direto nas três branches protegidas quando precisar (ex.: correção urgente de configuração, hotfix de CI, ajuste de ruleset).
- Agentes continuam obrigados ao fluxo PR → `ci-ok` → junção automática (ou merge commit para commits de autoria de agente, conforme ADR 0024).
- A ADR 0014 passa a registrar que a regra de PR obrigatório **não** vale para o administrador; esta ADR é a referência da exceção.
- A proteção continua ativa para todos os outros atores.

## Condição de reversão

Se o mantenedor quiser que a regra valha também para ele, remova a exceção enviando o ruleset com `"bypass_actors": []` (veja `docs/rulesets.md`).

## Referências

- [ADR 0014](0014-pull-request-with-auto-merge-into-develop.md) — regra de PR obrigatório (agora com exceção do administrador)
- [docs/rulesets.md](../rulesets.md) — detalhes do ruleset aplicado e comandos de conferência
