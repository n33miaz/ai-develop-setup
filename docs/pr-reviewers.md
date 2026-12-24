# Revisores externos de pull request

`python tools/check_pr_reviewers.py <número>` busca os dados de um PR pelo `gh` e diz se os revisores externos declarados em [`defaults/reviewers.toml`](../defaults/reviewers.toml) liberam esse PR. `python tools/pr_reviewers.py PR.json` faz a mesma avaliação a partir de um arquivo, sem rede. Incluir ou tirar um revisor é só mudar a configuração. Os dois comandos só leem: não comentam no PR e não substituem o `ci-ok`, a resolução de conversas nem a revisão exigida em [CONTRIBUTING.md](../CONTRIBUTING.md). Nenhum job do CI os chama ainda.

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

## Busca pelo `gh`

`check_pr_reviewers.py` usa o login que o `gh` já tem e só faz consultas GraphQL, sem mutação.

| Opção | Padrão | Efeito |
|---|---|---|
| `--repo DONO/NOME` | repositório da pasta atual | Repositório do PR. |
| `--config ARQUIVO` | `defaults/reviewers.toml` | Configuração dos revisores. |
| `--gh PROGRAMA` | `gh` | Nome ou caminho absoluto. Um nome é procurado só nas pastas absolutas do `PATH`, nunca na pasta atual. |
| `--timeout SEGUNDOS` | `60` | Prazo de cada chamada. |
| `--page-size N` | `100` | Itens por chamada, até 100. |

Checks, revisões, comentários e conversas são lidos até a última página, e uma chamada final confere de novo o PR e todos os totais. A saída é o código 2, sem veredito, quando o `gh` falha ou passa do prazo, a resposta traz erro ou vem sem um campo (inclusive o login de um autor existente), a paginação não termina, a quantidade lida difere do total informado, ou o commit do topo, a decisão de revisão ou um total muda durante a leitura. Nesse último caso, rode de novo.

## Entrada e resultado

A entrada de `pr_reviewers.py` é o JSON de `gh pr view <n> --json createdAt,statusCheckRollup,reviews,comments,reviewDecision` acrescido de `lastCommitAt` (data do último commit) e `reviewThreads` (os nós de `pullRequest.reviewThreads` da API GraphQL, de todas as páginas, com `path` e o primeiro comentário: `author.login`, `body`, `createdAt`). Campo ausente é erro, nunca liberação.

A saída é um JSON com `verdict`, o estado de cada revisor, `held_by`, `minor` e `request`.

| `verdict` | Significado | Código de saída |
|---|---|---|
| `pass` | Os revisores não seguram o PR. | 0 |
| `held` | Apontamento grave, check de revisor com falha ou mudança pedida. | 1 |
| `running` | Há revisão em andamento ou na fila. | 1 |
| `waiting` | Dentro do prazo, sem sinal. | 1 |
| `missing` | `review_required = true` e ninguém concluiu. | 1 |
| (sem JSON) | Configuração ou entrada inválida. | 2 |
