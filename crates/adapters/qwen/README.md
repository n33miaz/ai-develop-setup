# ads-adapter-qwen

Adapta a ferramenta de linha de comando Qwen Code: parâmetros de abertura de sessão e linha de status. O daemon ainda não usa o pacote.

## Sessões

`open_params` monta os parâmetros a partir de `[tools.qwen]` em [defaults/harnesses.toml](../../../defaults/harnesses.toml) e recusa `-p` (também dentro de um grupo curto, como `-dp`), `--prompt`, `--acp` e texto solto sem `-i`/`--prompt-interactive`, subcomando incluído (`Disabled`): só o modo interativo. `open_with_role` aplica o papel, e `open_params` passa por ela: `audit` abre em modo `plan` só com ferramentas de leitura, sem servidor MCP e sem saída em arquivo, e aceita só os argumentos da lista `AUDIT_OPTIONS`. Os outros papéis são recusados (`RoleHookMissing`), porque nada aqui impõe as regras deles, e `can_publish=true` também. O que fica de fora está na [tabela de limites por papel](../../../docs/tools.md#limites-por-papel-e-lacunas).

## Linha de status

`status_line::enable` e `status_line::disable` acrescentam e desfazem a chave `ui.statusLine` do `~/.qwen/settings.json` ([formato e fonte](../../../docs/tools.md#qwen-code)). Recebem e devolvem texto: nada aqui abre, grava nem copia arquivo, e nada os chama ainda. A gravação, com cópia e confirmação, depende da [ADR 0041](../../../docs/adr/0041-status-line-settings-writes.md), que segue proposta.

Só essa chave muda. Uma chave com outro valor é recusada (`ForeignValue`), e desfazer só a retira enquanto o valor for o que foi gravado. Se o objeto `ui` não existia, ele é criado e continua no documento, vazio, depois de desfazer. Um `settings.json` que não seja JSON estrito (com comentários, por exemplo) é recusado (`Unreadable`). O comando é o [`ads-status-line`](../collectors/README.md#linha-de-status), que mostra o mesmo limite de troca da política de orçamento de passagem (papel `interactive` por padrão, 250k tokens; sem limite em MB nesta ferramenta).

Padrões em [defaults/qwen-status-line.toml](../../../defaults/qwen-status-line.toml):

| Chave | Padrão | Efeito |
|---|---|---|
| `enabled` | `true` | `false` não acrescenta nada; desfazer continua valendo. |
| `command` | `ads-status-line` | Comando gravado; precisa rodar em `/bin/sh` e `cmd.exe`. O instalador não põe o programa no `PATH`. |
| `role` | o de [status-line.toml](../../../defaults/status-line.toml), `interactive` | Papel do [orçamento de passagem](../../../defaults/handoff-budget.toml) cujos limites a linha mostra; vai no comando como `--role`. |

## Testes

`cargo test -p ads-adapter-qwen -j 2`
