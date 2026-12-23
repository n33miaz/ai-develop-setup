# Revisores externos de pull request

`python tools/pr_reviewers.py PR.json` diz se os revisores externos declarados em [`defaults/reviewers.toml`](../defaults/reviewers.toml) liberam um PR. Incluir ou tirar um revisor é só mudar a configuração. A ferramenta só lê o arquivo de entrada: não chama a rede, não comenta no PR e não substitui o `ci-ok`, a resolução de conversas nem a revisão exigida em [CONTRIBUTING.md](../CONTRIBUTING.md). Nenhum job do CI a chama ainda.

## Configuração

| Chave | Padrão | Efeito |
|---|---|---|
| `review_required` | `false` | `true` exige que pelo menos um revisor configurado conclua; revisão pulada não conta. |
| `wait_minutes` | `15` | Sem nenhum sinal, espera este prazo desde a abertura do PR e depois conta o revisor como pulado. |
| `reviewers` | `[]` | Um bloco `[[reviewers]]` por revisor; ao incluir o primeiro, apague a linha `reviewers = []`. |

Campos de cada revisor. Os padrões são expressões regulares sem diferença de maiúsculas; `login` e `check` precisam casar com o nome inteiro. Chave desconhecida ou padrão inválido é erro.

| Campo | Obrigatório | Significado |
|---|---|---|
| `name` | sim | Nome usado no resultado. |
| `login` | sim | Conta do bot. |
| `done` | sim | `"review"`: conclui ao enviar uma revisão. `"check"`: conclui quando o check passa. |
| `check` | se `done = "check"` | Nome do check ou do status. Em andamento segura o PR; com falha, barra. |
| `skip_notice` | não | Comentário do bot que avisa cota esgotada ou revisão pulada. |
| `in_progress_notice` | não | Comentário do bot que avisa revisão em andamento. |
| `blocking_severity` | não | Lista de padrões que barram, se a conversa foi aberta depois do último commit. |
| `minor_severity` | não | Lista de padrões contados como menores, sem barrar. |
| `request_comment` | não | Comentário que pede a revisão. A ferramenta o devolve em `request`; quem chama decide se publica. |

## Exemplos

Os nomes de conta, de check e os textos de aviso são definidos por cada serviço e podem mudar: confira num PR real antes de usar.

```toml
[[reviewers]]
name = "coderabbit"
login = 'coderabbitai(\[bot\])?'
check = 'coderabbit'
done = "check"
skip_notice = 'review limit reached|review rate limited'
blocking_severity = ['\b(Major|Critical)\b']
minor_severity = ['\bMinor\b']
request_comment = "@coderabbitai review"

[[reviewers]]
name = "cubic"
login = 'cubic-dev-ai(\[bot\])?'
check = 'cubic.*'
done = "review"
blocking_severity = ['^\s*\**P[01]\b']
minor_severity = ['^\s*\**P[23]\b']
```

## Entrada e resultado

A entrada é o JSON de `gh pr view <n> --json createdAt,statusCheckRollup,reviews,comments,reviewDecision` acrescido de `lastCommitAt` (data do último commit) e `reviewThreads` (os nós de `pullRequest.reviewThreads` da API GraphQL, de todas as páginas, com `path` e o primeiro comentário: `author.login`, `body`, `createdAt`). Campo ausente é erro, nunca liberação.

A saída é um JSON com `verdict`, o estado de cada revisor, `held_by`, `minor` e `request`.

| `verdict` | Significado | Código de saída |
|---|---|---|
| `pass` | Os revisores não seguram o PR. | 0 |
| `held` | Apontamento grave, check de revisor com falha ou mudança pedida. | 1 |
| `running` | Há revisão em andamento ou na fila. | 1 |
| `waiting` | Dentro do prazo, sem sinal. | 1 |
| `missing` | `review_required = true` e ninguém concluiu. | 1 |
| (sem JSON) | Configuração ou entrada inválida. | 2 |
