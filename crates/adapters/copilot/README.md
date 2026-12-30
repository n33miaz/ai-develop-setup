# ads-adapter-copilot

Adapta a ferramenta de linha de comando Copilot ao contrato do núcleo. Por enquanto só edita a linha de status; não abre sessões.

## Linha de status

`status_line::enable` e `status_line::disable` acrescentam e desfazem a chave `footer.showContextWindow` do `settings.json` ([formato e fonte](../../../docs/tools.md#copilot-cli)). É um item nativo, sem comando próprio: a entrada do comando `statusLine` dessa ferramenta não é documentada. Recebem e devolvem texto: nada aqui abre, grava nem copia arquivo, e nada os chama ainda. A gravação, com cópia e confirmação, depende da [ADR 0041](../../../docs/adr/0041-status-line-settings-writes.md), que segue proposta.

- Só essa chave muda. Um valor diferente de `true` nela é recusado, e desfazer só a retira enquanto vale `true`.
- `enable` devolve `None` quando não há o que gravar, inclusive quando o usuário já tinha o item ligado: só chame `disable` depois de um `Some`.
- Desfazer deixa o objeto `footer`, mesmo vazio.
- A ferramenta aceita comentários no arquivo (JSONC); o editor, só JSON estrito, e recusa o arquivo comentado sem gravar.

Padrão em [defaults/copilot-status-line.toml](../../../defaults/copilot-status-line.toml): `enabled = true`.

## Testes

`cargo test -p ads-adapter-copilot -j 2`.
