# Caixa de entrada do dono

Lista de ações que só o dono pode fazer (aprovar um pedido de administrador, entrar numa conta, ligar um equipamento). Um único programa, `tools/inbox.py`, grava o armazenamento JSON e o arquivo markdown renderizado dele; scripts e agentes usam os comandos e nunca escrevem nos arquivos. Não guarde segredos no texto dos itens: os dois arquivos são texto puro.

## Comandos

`python tools/inbox.py` com `add TEXT [--priority P] [--due AAAA-MM-DD] [--check-path PATH [--check-pattern REGEX]]`, `done ID`, `drop ID`, `list [--all] [--json]`, `render`, `check` ou `handoff`.

`--config`, `--store`, `--markdown` e `--lock` vêm antes do comando. `add`, `done`, `drop`, `render` e `check` importam primeiro as edições do arquivo e depois o renderizam; `list` considera as edições sem gravar o armazenamento nem o markdown. `check` fecha os itens cuja condição passou: o caminho existe ou, com `--check-pattern`, o arquivo contém a expressão regular. As condições são avaliadas fora da trava. Código de saída: 0 ok, 1 recusa ou falha, 2 erro de uso.

## Bloco para passagem de sessão

`handoff` imprime um resumo curto para incluir numa passagem de sessão: uma linha de contagens (abertos, vencidos, a vencer e por prioridade) e, abaixo dela, os itens da prioridade mais alta (a primeira de `items.priorities`), depois os vencidos e os que vencem em até `handoff.due_soon_days` dias, contando hoje.

```text
Owner inbox: 4 open, 1 overdue, 1 due soon; urgent 1, normal 3
- #3 urgent: Approve the prompt
- #1 normal, overdue 2030-01-28: Renew the certificate
- #4 normal, due 2030-02-01: Plug in the backup disk
```

- Nunca passa de `handoff.max_lines` linhas; se algum item ficar de fora, a primeira linha diz `listing N of M`.
- O texto dos itens é dado: caracteres de controle e de formatação invisível saem, e cada linha é cortada em `handoff.max_line_chars` caracteres.
- Só lê: considera as edições do arquivo sem gravar o armazenamento nem o markdown, e a trava cobre apenas a leitura dos dois.
- Se a caixa ou a configuração faltar, estiver ilegível, corrompida ou travada além de `sync.lock_timeout_seconds`, a saída padrão fica vazia, o motivo sai em uma linha na saída de erro e o código é 0. Erro de uso continua sendo 2.

## O que o dono pode fazer no arquivo

Uma linha de item: `- [ ] !urgent Approve the prompt due:2030-01-31 <!-- inbox:3 -->`.

| Edição | Efeito na próxima sincronização |
|---|---|
| Marcar `[x]` | Item concluído. |
| Apagar a linha | Item descartado (continua no armazenamento). |
| Mudar texto, `!prioridade` ou `due:` | Item atualizado. |
| Escrever uma linha nova | Vira um item; com `[x]`, já concluído. |
| Desfazer no editor uma marcação ou exclusão própria | Item reaberto. |

O arquivo só tem itens abertos. Cada linha não vazia, fora o cabeçalho, é um item: títulos, separadores e sublinhas escritos à mão também viram itens, e linhas em branco e recuos não são preservados. Antes de apontar a ferramenta para um arquivo que já existe, faça uma cópia dele.

## Proteções

- Mais linhas sumidas de uma vez que `sync.max_removed_lines`: nada é descartado e as linhas voltam.
- Arquivo ausente, vazio ou sem o cabeçalho com revisão: nada é descartado.
- A revisão no cabeçalho identifica uma cópia antiga salva por um editor: itens mais novos que ela não são descartados.
- Armazenamento inválido ou arquivo fora de UTF-8: erro, sem gravar nada.
- Gravações por arquivo temporário e troca atômica, sob trava do sistema operacional, liberada se o processo morrer. Se o arquivo muda durante a renderização, ela é refeita. Resta uma janela mínima entre a última conferência e a troca, porque o editor não participa da trava. Dono, teto e plano B em [Salvamento do editor perdido na lista do dono](risks.md#salvamento-do-editor-perdido-na-lista-do-dono).
- `--check-path` recusa caminhos que casam com `check.denied_path_pattern` (arquivos com cara de credencial), com ou sem padrão, e nunca os confere; o conteúdo lido é limitado a `check.max_file_bytes`, que precisa ser um inteiro positivo.

## Parâmetros

Padrões em [`defaults/inbox.toml`](../defaults/inbox.toml); use `--config` para outro arquivo. Chave de `handoff` ausente nele usa o padrão.

| Chave | Padrão | Para quê |
|---|---|---|
| `paths.store`, `paths.markdown`, `paths.lock` | em `~/.ai-develop-setup/inbox/` | Onde ficam o armazenamento, a lista e a trava. |
| `markdown.title` | `Owner tasks` | Título do arquivo. |
| `items.priorities` | `urgent`, `high`, `normal`, `low`, `waiting` | Prioridades aceitas, na ordem de exibição. |
| `items.default_priority` | `normal` | Prioridade sem `!`. |
| `sync.max_removed_lines` | 3 | Teto de exclusões importadas por vez. |
| `sync.lock_timeout_seconds` | 10 | Espera pela trava. |
| `sync.write_attempts` | 5 | Tentativas de troca e de renderização. |
| `handoff.max_lines` | 8 | Máximo de linhas do bloco de passagem, com a de contagens; pelo menos 1. |
| `handoff.max_line_chars` | 160 | Máximo de caracteres por linha do bloco; pelo menos 20. |
| `handoff.due_soon_days` | 3 | Dias à frente em que um item conta como a vencer; 0 é só hoje. |
| `check.max_file_bytes` | 1048576 | Bytes lidos numa condição de conteúdo. |
| `check.denied_path_pattern` | ver o TOML | Caminhos que a condição nunca lê. |
