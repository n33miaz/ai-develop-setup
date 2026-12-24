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

## Testes

`cargo test -p ads-adapter-antigravity -j 2` executa a suíte compartilhada de abertura
([`suite.rs` do núcleo](../../core/src/tool_launch/tests/suite.rs)) com o
identificador desta ferramenta. Ela cobre o ambiente do pai envenenado,
nomes sensíveis em `allow` e `set`, erros sem o conteúdo da entrada e a validação
de caminhos, apelidos, modo e ferramenta. `tests/interactive.rs` cobre a recusa do modo sem interface.

## Limites

Esta ferramenta não tem variável de pasta de perfil: a troca de conta é manual ([ADR 0022](../../../docs/adr/0022-account-profile-folders-and-automatic-switching.md)). Nenhum comando de status está documentado, então a detecção do primeiro uso não a inclui.
