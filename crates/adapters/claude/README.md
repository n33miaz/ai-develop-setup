# ads-adapter-claude

Adapta a ferramenta de linha de comando Claude ao contrato do núcleo: transforma um pedido `session.open` (ferramenta, apelido da pasta e tamanho) nos parâmetros de abertura do processo dos terminais (`session.open` do contrato `pty-host/1`) e a carga dos ganchos no evento neutro do gravador de sessões.

## Uso

```rust
let config = ClaudeConfig::from_toml_str(&texto_do_arquivo_do_usuario, HostRules::host())?;
let params = open_params(&config, &pedido.params, process_env(config.env()), &DiskProbe)?;
```

O adaptador seleciona a tabela `[tools.claude]`. A leitura das camadas, a
validação e a preparação da sessão seguem a
[política de abertura do núcleo](../../core/README.md#abertura-de-ferramentas).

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
| `tool` | `PostToolUse` | `tool_name` | comando ou caminho do arquivo |
| `failure` | `PostToolUseFailure` | `tool_name` | comando ou caminho e a linha `Exit code N` |
| `failure` | `PostToolUse` com `tool_response` em texto que começa por `Exit code N`, N diferente de zero | `tool_name` | comando ou caminho e a linha `Exit code N` |
| `failure` | `StopFailure` | `error` (tipo do erro) | só os bytes deixados de fora |
| `stop` | `Stop` | vazio | `last_assistant_message` |
| `end` | `SessionEnd` | `reason` | vazio |

- `native_events` dá `PostToolUse` para `tool` e para `failure`: quem registra os
  ganchos dos dois tipos registra cada nome uma vez só.
- Campo desconhecido é ignorado; evento fora da tabela dá `None`. JSON inválido ou
  carga sem `session_id` dá um erro que não mostra a carga.
- Metade de um par substituto (`\ud83d` sozinho, de um texto cortado no meio de um
  emoji) vira `U+FFFD`, e o evento é mantido.
- A pasta é o `cwd` da carga. Sem ele, fica vazia, e a política descarta o evento.
- O texto do assistente só aparece no corpo de `stop`.
- De uma ferramenta ficam `command` (`Bash`, `PowerShell`) ou `file_path` (`Read`,
  `Write`, `Edit`); das demais, só o nome. O corpo começa com
  `[N bytes left out]` quando algo ficou de fora: a soma dos textos e, para outros
  valores, do JSON deles.
- Em `StopFailure`, `last_assistant_message` traz o erro da API, não texto do
  assistente, e não é guardado.

Fonte dos nomes: [referência de ganchos](https://code.claude.com/docs/en/hooks),
lida em 25/12/2026.

## Testes

`cargo test -p ads-adapter-claude -j 2` executa a suíte compartilhada de abertura
([`suite.rs` do núcleo](../../core/src/tool_launch/tests/suite.rs)) com o
identificador desta ferramenta. Ela cobre o ambiente do pai envenenado,
nomes sensíveis em `allow` e `set`, erros sem o conteúdo da entrada e a validação
de caminhos, apelidos, modo e ferramenta. `tests/capture.rs` usa só cargas
sintéticas: uma por evento, campos a mais, entradas inválidas, 2 MiB e erro sem o
conteúdo da carga.
