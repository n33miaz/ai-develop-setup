# Caixa de entrada do dono

Lista de ações que só o dono pode fazer (aprovar um pedido de administrador, entrar numa conta, ligar um equipamento). Um único programa, `tools/inbox.py`, grava o armazenamento JSON e o arquivo markdown renderizado dele; scripts e agentes usam os comandos e nunca escrevem nos arquivos. Não guarde segredos no texto dos itens: os dois arquivos são texto puro.

## Comandos

`python tools/inbox.py` com `add TEXT [--priority P] [--due AAAA-MM-DD] [--check-path PATH [--check-pattern REGEX]]`, `done ID`, `drop ID`, `list [--all] [--json]`, `render` ou `check`.

`--config`, `--store`, `--markdown` e `--lock` vêm antes do comando. `add`, `done`, `drop`, `render` e `check` importam primeiro as edições do arquivo e depois o renderizam; `list` considera as edições sem gravar o armazenamento nem o markdown. `check` fecha os itens cuja condição passou: o caminho existe ou, com `--check-pattern`, o arquivo contém a expressão regular. As condições são avaliadas fora da trava. Código de saída: 0 ok, 1 recusa ou falha, 2 erro de uso.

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

Padrões em [`defaults/inbox.toml`](../defaults/inbox.toml); use `--config` para outro arquivo.

| Chave | Padrão | Para quê |
|---|---|---|
| `paths.store`, `paths.markdown`, `paths.lock` | em `~/.ai-develop-setup/inbox/` | Onde ficam o armazenamento, a lista e a trava. |
| `markdown.title` | `Owner tasks` | Título do arquivo. |
| `items.priorities` | `urgent`, `high`, `normal`, `low`, `waiting` | Prioridades aceitas, na ordem de exibição. |
| `items.default_priority` | `normal` | Prioridade sem `!`. |
| `sync.max_removed_lines` | 3 | Teto de exclusões importadas por vez. |
| `sync.lock_timeout_seconds` | 10 | Espera pela trava. |
| `sync.write_attempts` | 5 | Tentativas de troca e de renderização. |
| `check.max_file_bytes` | 1048576 | Bytes lidos numa condição de conteúdo. |
| `check.denied_path_pattern` | ver o TOML | Caminhos que a condição nunca lê. |
