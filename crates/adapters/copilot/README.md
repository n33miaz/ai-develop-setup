# ads-adapter-copilot

Adapta a ferramenta de linha de comando Copilot ao contrato do núcleo. Monta os parâmetros de abertura de uma sessão interativa e edita a linha de status; o daemon ainda não o usa.

## Abertura de sessão

`open_params` lê `[tools.copilot]` ([defaults/harnesses.toml](../../../defaults/harnesses.toml), desligada por padrão) e recusa argumentos de modo não interativo (`-p`, `--prompt`, `--acp`, `--server`, `--headless`). O token de publicação não chega à ferramenta pelo ambiente: a política de ambiente nega `GH_*`, `GITHUB_*` e `COPILOT_*`.

`open_with_role` acrescenta as restrições documentadas pela ferramenta ([fontes e lacunas](../../../docs/tools.md#copilot-cli)). Só abre com papel `worker` ou `audit`; `coordinator` e `one_off` são recusados (`LaunchError::RoleHookMissing`). Com papel, recusa `program` que seja `.cmd` ou `.bat` e `args` com `--deny-tool`, `--additional-mcp-config`, `--plugin-dir`, `--enable-mcp-server`, `--enable-all-github-mcp-tools`, `--add-github-mcp-tool`, `--add-github-mcp-toolset` ou `--config-dir`. `open_params` aplica as mesmas regras de papel. `can_publish = true` é recusado em qualquer papel. Não é um bloqueio completo: o login salvo pela própria ferramenta continua valendo.

## Linha de status

`status_line::enable` e `status_line::disable` acrescentam e desfazem a chave `footer.showContextWindow` do `settings.json` ([formato e fonte](../../../docs/tools.md#copilot-cli)). É um item nativo, sem comando próprio: a entrada do comando `statusLine` dessa ferramenta não é documentada. Recebem e devolvem texto: nada aqui abre, grava nem copia arquivo, e nada os chama ainda. A gravação, com cópia e confirmação, depende da [ADR 0041](../../../docs/adr/0041-status-line-settings-writes.md), que segue proposta.

- Só essa chave muda. Um valor diferente de `true` nela é recusado, e desfazer só a retira enquanto vale `true`.
- `enable` devolve `None` quando não há o que gravar, inclusive quando o usuário já tinha o item ligado: só chame `disable` depois de um `Some`.
- Desfazer deixa o objeto `footer`, mesmo vazio.
- A ferramenta aceita comentários no arquivo (JSONC); o editor, só JSON estrito, e recusa o arquivo comentado sem gravar.

Padrão em [defaults/copilot-status-line.toml](../../../defaults/copilot-status-line.toml): `enabled = true`.

## Testes

`cargo test -p ads-adapter-copilot -j 2`.
