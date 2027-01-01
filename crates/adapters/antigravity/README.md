# ads-adapter-antigravity

Adapta a ferramenta de linha de comando Antigravity ao contrato do núcleo: transforma um pedido `session.open` (ferramenta, apelido da pasta e tamanho) nos parâmetros de abertura do processo dos terminais (`session.open` do contrato `pty-host/1`).

## Uso

```rust
let config = AntigravityConfig::from_toml_str(&texto_do_arquivo_do_usuario, HostRules::host())?;
let params = open_params(&config, &pedido.params, process_env(config.env()), &DiskProbe)?;
```

O adaptador seleciona a tabela `[tools.antigravity]`. A leitura das camadas, a
validação e a preparação da sessão seguem a
[política de abertura do núcleo](../../core/README.md#abertura-de-ferramentas).

O modo sem interface fica desligado ([ADR 0010](../../../docs/adr/0010-api-key-for-automation-agy-headless-on-demand.md)):
se `args` trouxer `-p`, `--print` ou `--prompt`, com ou sem valor junto, `open_params` recusa a
abertura com `LaunchError::Disabled`. Qualquer argumento de um só hífen que comece com `-p` também
é recusado. `--prompt-interactive` e `-i` continuam aceitos.

`open_with_role` mantém essa validação. Todo papel (`role`) falha fechado com
`LaunchError::RoleHookMissing`: não há flag de inicialização documentada que imponha somente
leitura, e o adaptador não tem como impor as regras dos outros papéis. `can_publish = true` é
recusado. `open_params` segue as mesmas regras.

## Linha de status

`status_line::enable` e `status_line::disable` acrescentam e desfazem a chave `statusLine` do `~/.gemini/antigravity-cli/settings.json` ([formato e fonte](../../../docs/tools.md#antigravity)). Recebem e devolvem texto: nada aqui abre, grava nem copia arquivo, e nada os chama ainda. A gravação, com cópia e confirmação, depende da [ADR 0041](../../../docs/adr/0041-status-line-settings-writes.md), que segue proposta.

Só a chave `statusLine` muda. Uma chave com outro valor é recusada (`ForeignValue`), e desfazer só a retira enquanto o valor for o que foi gravado. O comando é o [`ads-status-line`](../collectors/README.md#linha-de-status), que mostra o mesmo limite de troca da política de orçamento de passagem (papel `interactive` por padrão, 250k tokens; sem limite em MB nesta ferramenta).

Padrões em [defaults/antigravity-status-line.toml](../../../defaults/antigravity-status-line.toml):

| Chave | Padrão | Efeito |
|---|---|---|
| `enabled` | `true` | `false` não acrescenta nada; desfazer continua valendo. |
| `command` | `ads-status-line` | Comando gravado; precisa rodar em `sh -c` e `cmd /c`. O instalador não põe o programa no `PATH`. |
| `role` | o de [status-line.toml](../../../defaults/status-line.toml), `interactive` | Papel do [orçamento de passagem](../../../defaults/handoff-budget.toml) cujos limites a linha mostra; vai no comando como `--role`. |
| `stack_with_default` | `true` | Mantém a linha nativa acima; a ferramenta, sozinha, usa `false`. |

## Testes

`cargo test -p ads-adapter-antigravity -j 2` executa a suíte compartilhada de abertura
([`suite.rs` do núcleo](../../core/src/tool_launch/tests/suite.rs)) com o
identificador desta ferramenta. Ela cobre o ambiente do pai envenenado,
nomes sensíveis em `allow` e `set`, erros sem o conteúdo da entrada e a validação
de caminhos, apelidos, modo e ferramenta. `tests/interactive.rs` cobre a recusa do modo sem interface.

## Limites

Esta ferramenta não tem variável de pasta de perfil: a troca de conta é manual ([ADR 0022](../../../docs/adr/0022-account-profile-folders-and-automatic-switching.md)). Nenhum comando de status está documentado, então a detecção do primeiro uso não a inclui.
