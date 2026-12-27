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

## Hook de compactação de saída

`ads-compaction-hook` é o programa do hook `PreToolUse` da
[compactação de saída](../fs/README.md#compactação-de-saída). Lê a chamada no stdin,
consulta [`decide`](../../core/README.md#compactação-de-saída-de-comandos) e, se a
política deixar, responde com o mesmo comando precedido do compactador configurado.
Nenhum compactador acompanha o produto, e nada aqui liga a opção.

| Opção (todas obrigatórias) | Valor |
|---|---|
| `--role` | Papel da sessão (`executor`, `reviewer`, `router`, `advisor`, `orchestrator`). |
| `--policy` | Arquivo completo no formato de [`output-compaction.toml`](../../../defaults/output-compaction.toml). |
| `--instructions` | Arquivo completo no formato de [`instructions.toml`](../../../defaults/instructions.toml), de onde vêm as `restricted_paths`. |
| `--compactor` | Programa que recebe o comando como argumentos (`'<programa>' git status`). |
| `--work-folder` | Pasta de trabalho da sessão; repita para cada uma. |

- **Na dúvida, nada muda.** Opção, arquivo ou carga inválidos, outro evento ou outra
  ferramenta, carga ou arquivo acima de 1 MiB, compactador que não existe ou que o sistema
  não executa (no Windows, só `.exe`, `.com` ou script com `#!`): stdout vazio,
  e o comando roda como foi escrito. O código é sempre 0, porque a ferramenta bloqueia o
  comando com o 2. O motivo sai no stderr, sem o comando nem caminhos. Os caminhos dos
  arquivos e do compactador têm de ser absolutos.
- **Diffs nunca são reescritos**, nem com `include_diffs = true` na política.
- **Pastas restritas.** Além da comparação textual do núcleo, resolve no disco os links
  da pasta atual, das pastas de trabalho, das restritas e dos argumentos que existem, e
  confere todos os repositórios em volta de cada uma, não só o mais próximo (inclusive
  *bare*), porque o `git` os lê inteiros e pula os que acha inválidos. Confere também as
  pastas onde o `git` guarda o histórico (`.git` em arquivo, `commondir` de worktree e
  `alternates`), os repositórios em volta delas e as outras worktrees do mesmo repositório.
  Nos comandos do `git`, segue os links e junções dentro dessas pastas; no `git status`,
  também os que estão abaixo do repositório, e confere os repositórios que encontra ali. A
  worktree que não existe no disco é comparada pelo texto. Com alguma pasta
  restrita configurada, deixam o comando como está: `ls -RL`, `git status -uall` ou
  `--ignored`; `core.worktree`, `include`, seção sem fim ou valor que continua na linha
  seguinte na configuração do repositório ou de qualquer worktree dele; pasta do `git` com
  outro nome que não `.git` sem `core.bare = true` no `config`, ou com outro valor na
  configuração de uma worktree (a worktree principal não fica registrada); mais de 100 mil
  entradas lidas na procura de links; arquivo do `git` que não é um arquivo comum; pasta que
  não se resolve; e caminho de rede, inclusive o destino de um link, que não chega a ser
  contatado. Por usar `core.worktree`, um submódulo já baixado deixa como está o `git status`
  do repositório em volta dele.
- **Variáveis do `git`.** Com alguma pasta restrita configurada, um comando do `git` fica como
  está se o ambiente do hook tiver `GIT_DIR`, `GIT_WORK_TREE`, `GIT_COMMON_DIR`,
  `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`,
  `GIT_CONFIG_PARAMETERS` ou `GIT_CONFIG_COUNT`, que fazem o `git` ler outro repositório ou
  outra configuração.
- **Permissão.** A resposta não traz `permissionDecision`, para não pular a confirmação
  do usuário. A ferramenta avalia as regras de permissão sobre o comando reescrito: uma
  regra escrita para `git log`, inclusive de negação, não vale para ele. Quem ligar a
  opção precisa repetir as regras com o compactador.
- **Limites.** Um `-C` relativo a outro `-C`, o valor de uma opção (`--opção=caminho`) e a
  grafia `/c/pasta` no Windows só passam pela comparação textual. Da configuração do
  `git`, só a do repositório é lida, e só para `core.bare`, `core.worktree` e `include`; a global não é. A resposta sem
  `permissionDecision` ainda não foi exercitada numa sessão real: a referência não descreve
  esse caso.

## Testes

`cargo test -p ads-adapter-claude -j 2` executa a suíte compartilhada de abertura
([`suite.rs` do núcleo](../../core/src/tool_launch/tests/suite.rs)) com o
identificador desta ferramenta. Ela cobre o ambiente do pai envenenado,
nomes sensíveis em `allow` e `set`, erros sem o conteúdo da entrada e a validação
de caminhos, apelidos, modo e ferramenta. `tests/capture.rs` usa só cargas
sintéticas: uma por evento, campos a mais, entradas inválidas, 2 MiB e erro sem o
conteúdo da carga. `tests/compaction_hook.rs` executa o programa do hook em pastas
próprias, sem ler configuração de nenhuma ferramenta.
