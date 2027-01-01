# ads-adapter-codex

Adapta a ferramenta de linha de comando Codex ao contrato do núcleo: transforma um pedido `session.open` (ferramenta, apelido da pasta e tamanho) nos parâmetros de abertura do processo dos terminais (`session.open` do contrato `pty-host/1`) e a carga dos ganchos no evento neutro do gravador de sessões.

## Uso

```rust
let config = CodexConfig::from_toml_str(&texto_do_arquivo_do_usuario, HostRules::host())?;
let params = open_params(&config, &pedido.params, process_env(config.env()), &DiskProbe)?;
```

O adaptador seleciona a tabela `[tools.codex]`. A leitura das camadas, a
validação e a preparação da sessão seguem a
[política de abertura do núcleo](../../core/README.md#abertura-de-ferramentas).

`open_with_role` aplica `--sandbox read-only` a sessões `audit` e recusa opções
configuradas que possam substituir esse limite. Os papéis `worker`,
`coordinator` e `one_off` falham fechado com `LaunchError::RoleHookMissing`,
pois o adaptador não tem como impor as regras deles. `can_publish = true` é
recusado, pois a abertura não pode elevar permissões com segurança. Sem `role`,
os argumentos configurados não mudam. `open_params` segue as mesmas regras.

## Captura de eventos

`parse(bytes, hora)` transforma a carga de um gancho da ferramenta no
[evento neutro do núcleo](../../../docs/memory-layers.md#evento-marca-de-segredos-e-corte).
É função pura: não lê o relógio, o disco nem o ambiente. A hora vem de quem
chama, porque a carga não traz nenhuma. A troca de segredos e o corte são do
núcleo (`MemoryEvent::clean`) e vêm depois.

```rust
if let Some(mut evento) = parse(&carga, hora)? {
    evento.clean(&politica.capture);
}
```

| `capture.events` | Evento nativo | Título | Corpo |
|---|---|---|---|
| `start` | `SessionStart` | `source` | vazio |
| `prompt` | `UserPromptSubmit` | vazio | `prompt` |
| `tool` | `PostToolUse` | `tool_name` | comando ou arquivos do patch |
| `failure` | nenhum: a ferramenta não tem evento de falha | | |
| `stop` | `Stop` | vazio | `last_assistant_message` |
| `end` | `SessionEnd` | `reason` | vazio |

- Campo desconhecido é ignorado; evento fora da tabela dá `None`. JSON inválido ou
  carga sem `session_id` dá um erro que não mostra a carga.
- Metade de um par substituto (`\ud83d` sozinho, de um texto cortado no meio de um
  emoji) vira `U+FFFD`, e o evento é mantido.
- A pasta é o `cwd` da carga. Sem ele, fica vazia, e a política descarta o evento.
- O texto do assistente só aparece no corpo de `stop`.
- De `Bash` fica `command`. Em `apply_patch`, `command` é o patch inteiro, com o
  conteúdo dos arquivos: ficam só as linhas `Add File`, `Update File`, `Delete File`
  e `Move to`, com ou sem espaços antes, menos dentro de uma seção de atualização,
  em que a linha com espaço é conteúdo. Das demais ferramentas, só o nome. O corpo começa com
  `[N bytes left out]` quando algo ficou de fora: a soma dos textos e, para outros
  valores, do JSON deles.

Fonte dos nomes, lida em 25/12/2026 no repositório oficial da ferramenta, commit
`f8cc658`: [esquemas de entrada dos ganchos](https://github.com/openai/codex/tree/f8cc658d4616a071489aa0d2d67a04b57cb20412/codex-rs/hooks/schema/generated),
[nomes das ferramentas](https://github.com/openai/codex/blob/f8cc658d4616a071489aa0d2d67a04b57cb20412/codex-rs/core/src/tools/hook_names.rs) e
[formato do patch](https://github.com/openai/codex/blob/f8cc658d4616a071489aa0d2d67a04b57cb20412/codex-rs/apply-patch/src/parser.rs). A
[página de ganchos](https://developers.openai.com/codex/hooks) não foi consultada.

## Testes

`cargo test -p ads-adapter-codex -j 2` executa a suíte compartilhada de abertura
([`suite.rs` do núcleo](../../core/src/tool_launch/tests/suite.rs)) com o
identificador desta ferramenta. Ela cobre o ambiente do pai envenenado,
nomes sensíveis em `allow` e `set`, erros sem o conteúdo da entrada e a validação
de caminhos, apelidos, modo e ferramenta. `tests/capture.rs` usa só cargas
sintéticas: uma por evento, campos a mais, entradas inválidas, 2 MiB e erro sem o
conteúdo da carga.
