# Proteção das branches

Regras de proteção das branches `develop`, `homolog` e `main`, **como estão aplicadas no repositório**. Este documento descreve o estado real e guarda os comandos; mudar a proteção é decisão do mantenedor. Os comandos usam o `gh` e a API de rulesets do GitHub; troque `<dono>/<repo>` pelo repositório.

Ruleset conferido em 15/11/2026 e opções de junção do repositório conferidas em 20/11/2026 pela API. O bypass do administrador foi conferido de novo em 05/12/2026. Veja os comandos de leitura em [Conferir](#conferir). Se a resposta deles divergir deste texto, o que vale é a resposta, e este arquivo tem de ser corrigido.

## Resumo

Há **um** ruleset, `protected-branches-base`, ativo, que cobre as três branches com as mesmas regras:

| Regra | Valor aplicado |
|---|---|
| Branches | `develop`, `homolog` e `main` |
| Pull request | obrigatório; nenhum aprovador exigido (mantenedor único) |
| Check obrigatório | `ci-ok`; **sem** exigir branch atualizada; não cobrado na criação da branch; fixado ao app do GitHub Actions só depois do passo em [Fixar o `ci-ok` ao GitHub Actions](#fixar-o-ci-ok-ao-github-actions) |
| Exclusão da branch | bloqueada |
| Force-push | bloqueado |
| Forma de junção | o ruleset e o repositório permitem rebase e merge commit. PRs com commits de autoria de agente são juntados com merge commit ([ADR 0024](adr/0024-agent-authored-commits.md)) |
| Exceção (bypass) | o papel de **administrador do repositório**, só na junção de pull request |

A exceção do administrador é do mantenedor e vale só para pull request ([ADR 0033](adr/0033-maintainer-bypass-limited-to-pull-requests.md)): push direto nas três branches é recusado também para ele. Ela **diverge da ADR 0014**, que registra a regra valendo também para o administrador; a substituição parcial da ADR trata apenas da forma de junção. A exceção é do mantenedor: agentes nunca a usam, seguem sempre por PR com `ci-ok` verde, sem `--admin` e sem push direto (ver `AGENTS.md`).

No modo expresso (`profile = "express"` em `defaults/devflow.toml`) a `develop` é a produção; `homolog` e `main` existem, sob a mesma proteção, e ficam sem uso. Elas não estão travadas contra atualização: um PR com `ci-ok` verde entraria. Sair do modo expresso é religar as promoções develop → homolog → main; a proteção já serve. Gatilho para exigir "branch atualizada": a `develop` ficar vermelha duas vezes por PRs incompatíveis entre si.

Como contar as ocorrências: todo push na `develop` roda o CI completo, então cada execução de push (`gh run list --workflow ci.yml --branch develop --event push`) mostra o estado da branch naquele commit, sem job pulado pelo filtro de caminho.

- Uma ocorrência começa na primeira execução de push que fica vermelha depois de uma verde. As vermelhas seguintes, até a `develop` voltar ao verde, são a mesma ocorrência; uma falha de outra causa no meio desse intervalo é contada à parte.
- Ela conta para o gatilho quando a causa é a combinação de PRs que passaram, cada um, no próprio CI.
- Não conta: falha de runner ou de rede, teste instável (o mesmo commit passa ao ser executado de novo), aviso de segurança novo sobre uma dependência, nem falha que um PR já tinha sozinho e que o CI dele não viu porque o filtro de caminho pulou o job (essa pede ajuste do filtro).

## Regra de promoção (para quando o modo expresso terminar)

Quando a `main` voltar a receber mudanças, a regra é:

- `main` só recebe mudanças a partir de `homolog` (PR `homolog` → `main` com `ci-ok` verde).
- `homolog` só recebe mudanças a partir de `develop` (PR `develop` → `homolog` com `ci-ok` verde).
- Push direto nas três branches segue bloqueado para todos, inclusive o administrador (ADR 0033).

Aplicar esta regra na plataforma (ruleset ou branch protection separada por branch) é outro passo; **este documento não declara que está aplicada**.

## Conferir

Só leitura. Foram estes os comandos executados na conferência de 15/11/2026:

```bash
# lista os rulesets, com o id de cada um
gh api repos/<dono>/<repo>/rulesets

# detalhe de um ruleset: regras, branches cobertas e exceções
gh api repos/<dono>/<repo>/rulesets/<id>

# regras que valem de fato para uma branch
gh api repos/<dono>/<repo>/rules/branches/develop

# configurações do repositório que completam a proteção
gh api repos/<dono>/<repo> -q '{default_branch,allow_rebase_merge,allow_squash_merge,allow_merge_commit,allow_auto_merge,delete_branch_on_merge,security_and_analysis}'

# relato privado de vulnerabilidade
gh api repos/<dono>/<repo>/private-vulnerability-reporting
```

Resultados da conferência, com as opções de junção atualizadas em 20/11/2026:

- um ruleset só, `protected-branches-base`, `enforcement: active`, com o conteúdo da seção [Ruleset aplicado](#ruleset-aplicado), sem o `integration_id` do `ci-ok`;
- `rules/branches/develop` e `rules/branches/homolog`: `deletion`, `non_fast_forward`, `pull_request` e `required_status_checks`;
- repositório: `default_branch: develop`, `allow_rebase_merge: true`, `allow_squash_merge: false`, `allow_merge_commit: true`, `allow_auto_merge: true`, `delete_branch_on_merge: true`; `secret_scanning` e `secret_scanning_push_protection` ligados;
- relato privado de vulnerabilidade: ligado;
- a proteção de branch clássica (`gh api repos/<dono>/<repo>/branches/develop/protection`) responde 404: não há; tudo vem do ruleset.

## Ruleset aplicado

Transcrição do que a API devolve para o ruleset (sem os campos de identificação e de data), no formato que a criação aceita, com uma diferença: o `integration_id` do `ci-ok`, que só passa a valer quando o mantenedor enviar este JSON (ver [Fixar o `ci-ok` ao GitHub Actions](#fixar-o-ci-ok-ao-github-actions)):

```json
{
  "name": "protected-branches-base",
  "target": "branch",
  "enforcement": "active",
  "bypass_actors": [
    { "actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "pull_request" }
  ],
  "conditions": {
    "ref_name": {
      "include": ["refs/heads/develop", "refs/heads/homolog", "refs/heads/main"],
      "exclude": []
    }
  },
  "rules": [
    { "type": "deletion" },
    { "type": "non_fast_forward" },
    {
      "type": "pull_request",
      "parameters": {
        "required_approving_review_count": 0,
        "dismiss_stale_reviews_on_push": false,
        "required_reviewers": [],
        "require_code_owner_review": false,
        "require_last_push_approval": false,
        "required_review_thread_resolution": false,
        "require_extra_approval_for_unattributed_changes": true,
        "allowed_merge_methods": ["rebase", "merge"]
      }
    },
    {
      "type": "required_status_checks",
      "parameters": {
        "strict_required_status_checks_policy": false,
        "do_not_enforce_on_create": true,
        "required_status_checks": [ { "context": "ci-ok", "integration_id": 15368 } ]
      }
    }
  ]
}
```

Como ler:

- `bypass_actors`: `RepositoryRole` com `actor_id` 5 é o papel de administrador do repositório; `pull_request` vale só para a junção de um PR; push direto continua recusado. Lista vazia faria a regra valer também para o administrador.
- `integration_id: 15368` é o app do GitHub Actions: só o check ou o status `ci-ok` publicado por um workflow do repositório satisfaz a regra.
- `strict_required_status_checks_policy: false` é o "sem exigir branch atualizada".
- `do_not_enforce_on_create: true` deixa criar a branch sem o check.
- `allowed_merge_methods` lista `merge` e `rebase`, ambos habilitados nas configurações do repositório.

## Fixar o `ci-ok` ao GitHub Actions

Sem `integration_id`, qualquer check run ou status de commit chamado `ci-ok`, vindo de qualquer app ou token com escrita em checks ou statuses, satisfaz a regra. Com `integration_id: 15368`, só vale o que o app do GitHub Actions publica. No repositório, isso é o job `ci-ok` do `ci.yml`; já o status `ci-ok` que o `dependabot-coauthor.yml` copia para o commit reescrito de um PR do Dependabot é um commit status postado com o token do workflow (`GITHUB_TOKEN`), sem atribuição do app GitHub Actions (ver o passo 4 de verificação e a instrução de rollback abaixo); o teste abaixo reprova um terceiro.

O 15368 é o `app.id` dos check runs `ci-ok` dos commits da `develop`:

```bash
gh api "repos/<dono>/<repo>/commits/<sha>/check-runs?check_name=ci-ok" --jq '.check_runs[] | [.app.id, .app.slug]'
```

Passo do mantenedor, uma vez:

1. Ache o id do ruleset com `gh api repos/<dono>/<repo>/rulesets`.
2. Salve o JSON de [Ruleset aplicado](#ruleset-aplicado) em `ruleset.json` e envie com `gh api -X PUT repos/<dono>/<repo>/rulesets/<id> --input ruleset.json`.
3. Confira com `gh api repos/<dono>/<repo>/rules/branches/develop`: o `ci-ok` tem de aparecer com `"integration_id": 15368`.
4. No próximo PR do Dependabot, confira que o status `ci-ok` copiado para o commit reescrito libera a junção.

Até o passo 2, a API devolve o `ci-ok` sem `integration_id`, e vale a resposta da API. Para desfazer, envie o mesmo JSON sem o campo `integration_id`. O teste `tools/test_rulesets_doc.py` reprova se o JSON deste arquivo perder o campo e se outro workflow passar a publicar um check ou um status chamado `ci-ok`.

## Recriar ou mudar

Estes comandos **não foram executados** na conferência de 15/11/2026 (ela só leu). O corpo é o JSON acima, com o `integration_id` do `ci-ok`; rode e confira a resposta da API.

```bash
# recriar em outro repositório: salve o JSON acima em ruleset.json
gh api -X POST repos/<dono>/<repo>/rulesets --input ruleset.json

# mudar o que existe (o PUT substitui o ruleset inteiro)
gh api -X PUT repos/<dono>/<repo>/rulesets/<id> --input ruleset.json

# configurações do repositório
gh api -X PATCH repos/<dono>/<repo> \
  -F default_branch=develop \
  -F allow_rebase_merge=true \
  -F allow_squash_merge=false \
  -F allow_merge_commit=true \
  -F allow_auto_merge=true \
  -F delete_branch_on_merge=true

# varredura de segredos e push protection (segunda camada depois do gitleaks)
gh api -X PATCH repos/<dono>/<repo> --input - <<'JSON'
{"security_and_analysis":{"secret_scanning":{"status":"enabled"},"secret_scanning_push_protection":{"status":"enabled"}}}
JSON

# relato privado de vulnerabilidade (o SECURITY.md depende disto)
gh api -X PUT repos/<dono>/<repo>/private-vulnerability-reporting
```

Ordem num repositório novo: primeiro push, criar `develop`, `homolog` e `main` a partir do mesmo commit, configurações do repositório, ruleset, conferência. `default_branch` só pode apontar para uma branch que já exista no remoto. O check `ci-ok` só pode ser escolhido como obrigatório depois de ter rodado ao menos uma vez; se a API recusar, abra um PR de teste antes.

Para tirar a exceção do administrador, envie o ruleset com `"bypass_actors": []`.

## Desfazer

Também não executados na conferência.

```bash
gh api -X DELETE repos/<dono>/<repo>/rulesets/<id>
```

Para desligar sem apagar, troque `enforcement` para `disabled` com `gh api -X PUT`.

## Segredo do job `terms`

```bash
gh secret set FORBIDDEN_TERMS --repo <dono>/<repo> < lista-de-termos.txt
```

A lista fica fora do git. Uma regra por linha; `#` comenta; o prefixo `re:` marca expressão regular. O job `terms` só roda com a variável de repositório `TERMS_CHECK = on`; ligado e sem o segredo, ele reprova (falha fechada).
