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
política deixar, responde com `'<programa>' <comando> || <comando>`: o compactador configurado
roda o comando, e o original só roda se o compactador sair com erro.
Nenhum compactador acompanha o produto, e nada aqui liga a opção.

| Opção (todas obrigatórias) | Valor |
|---|---|
| `--role` | Papel da sessão (`executor`, `reviewer`, `router`, `advisor`, `orchestrator`). |
| `--policy` | Arquivo completo no formato de [`output-compaction.toml`](../../../defaults/output-compaction.toml). |
| `--instructions` | Arquivo completo no formato de [`instructions.toml`](../../../defaults/instructions.toml), de onde vêm as `restricted_paths`. |
| `--compactor` | Programa que recebe o comando como argumentos (`'<programa>' git status`). |
| `--compactor-sha256` | SHA-256 do compactador que passou pela varredura. |
| `--work-folder` | Pasta de trabalho da sessão; repita para cada uma. |

- **Só o binário varrido.** Antes de reescrever, o hook confere o SHA-256 do compactador. Se o
  arquivo mudou (uma atualização, por exemplo), o comando roda como foi escrito; para voltar a
  compactar, desfaça a opção e ligue de novo com o registro da nova varredura. Uma troca entre
  essa conferência e a execução pelo shell não é detectada.
- **Na dúvida, nada muda.** Opção, arquivo ou carga inválidos, outro evento ou outra
  ferramenta, carga ou arquivo acima de 1 MiB, compactador que não existe ou que o sistema
  não executa (no Windows, só `.exe`, `.com` ou script com `#!`): stdout vazio,
  e o comando roda como foi escrito. O código é sempre 0, porque a ferramenta bloqueia o
  comando com o 2. O motivo sai no stderr, sem o comando nem caminhos. Os caminhos dos
  arquivos e do compactador têm de ser absolutos.
- **Diffs nunca são reescritos**, nem com `include_diffs = true` na política.
- **Pastas restritas.** Além da comparação textual do núcleo, resolve no disco os links
  da pasta atual, das pastas de trabalho, das restritas e de todo caminho que o comando
  nomeia ([`named_paths`](../../core/src/output_compaction.rs)): argumentos, cada pasta de uma
  sequência de `-C`, valores depois de `=`, de `:` ou juntos de uma opção curta (`-Oarquivo`).
  O caminho que não existe é seguido até a última pasta que existe. Confere todos os
  repositórios em volta de cada um, não só o mais próximo (inclusive *bare*), porque o `git`
  os lê inteiros e pula os que acha inválidos. Confere também as pastas onde o `git` guarda o
  histórico (`.git` em arquivo, `commondir` de worktree e `alternates`), os repositórios em
  volta delas e as outras worktrees do mesmo repositório. Em todo comando do `git`, segue os
  links e junções dentro dessas pastas e os que estão abaixo do repositório; por isso o
  `git log` também percorre a árvore de trabalho e, acima do limite de entradas, não é
  compactado. Só no `git status` confere também os repositórios que encontra ali. Nada é
  aberto antes dessa comparação.
- **O que deixa o comando como está**, com alguma pasta restrita configurada: `ls` com
  opção fora da lista das que nunca olham o destino de um link (letras `aAlhrtS1dR`; `--all`,
  `--almost-all`, `--color=never`, `--directory`, `--human-readable`, `--recursive` e
  `--reverse`, só pelo nome inteiro); `git status -uall` ou `--ignored`;
  configuração do repositório, ou de qualquer worktree dele, com uma chave fora de
  `HARMLESS_SETTINGS` ([lista](src/compaction_hook.rs)), seção sem fim ou valor que continua na
  linha seguinte; pasta do `git` com outro nome que não `.git` sem `core.bare = true` no
  `config`, ou com outro valor na configuração de uma worktree (a principal não fica registrada);
  mais de 100 mil caminhos e entradas conferidos; arquivo do `git` que não é um arquivo comum
  ou passa de 1 MiB; pasta que não se resolve; e caminho de rede, inclusive num valor de opção
  ou no destino de um link, que não chega a ser contatado. Por usar `core.worktree`, um
  submódulo já baixado deixa como está o `git status` do repositório em volta dele.
- **Caminho incompleto no Windows.** Um caminho com unidade e sem raiz (`C:pasta`) ou com raiz
  e sem unidade (`\pasta`, `/pasta`, `/c/pasta`) depende da pasta atual de quem o lê, e deixa o
  comando como está, venha do comando, de um arquivo do `git` ou de um link. Vale também para
  `-Opasta/arquivo`: qualquer das letras pode ser a opção, e `/arquivo` sozinho não tem unidade.
- **Variáveis do `git`.** Com alguma pasta restrita configurada, um comando do `git` fica como
  está se o ambiente do hook tiver qualquer variável `GIT_*` fora de `HARMLESS_VARIABLES`
  ([lista](src/compaction_hook.rs)), ou `XDG_CONFIG_HOME` com valor diferente de
  `$HOME/.config`.
- **Permissão.** A resposta não traz `permissionDecision`, para não pular a confirmação
  do usuário. A ferramenta avalia as regras de permissão sobre o comando reescrito, e uma regra
  de negar ou de perguntar vale quando qualquer subcomando casa com ela
  ([hooks](https://code.claude.com/docs/en/hooks#pretooluse-decision-control),
  [comandos compostos](https://code.claude.com/docs/en/permissions#compound-commands)). Por isso
  o comando original fica inteiro depois do `||`: a regra escrita para ele continua valendo,
  venha de onde vier (usuário, projeto, local, gerenciada, linha de comando ou sessão), sem que
  o hook leia configuração nenhuma. Uma regra de permitir não cobre o compactador, que pede
  confirmação ou uma regra própria.
- **Quando o comando falha.** Um `git log` que falha por si mesmo roda duas vezes, e o erro
  aparece duas vezes. O compactador também pode falhar depois de rodar o comando; por isso o
  núcleo só aceita comandos que podem ser repetidos, e `git log --output=arquivo` fica como está.
- **Limites.** A conferência descreve a árvore no momento da resposta: um processo que muda a
  árvore enquanto o comando roda fica fora dela. Da configuração do `git`, só a do repositório é
  lida; a global não é. As regras de permissão sobre o comando reescrito seguem a documentação
  da ferramenta e ainda não foram exercitadas numa sessão real. No modo automático, a ferramenta
  pode negar o comando reescrito.

## Tamanho das saídas

`ads-output-size` junta os números que a
[medição](../../core/README.md#compactação-de-saída-de-comandos) do núcleo compara.
`record` é o programa dos hooks `PostToolUse` e `PostToolUseFailure`: soma os bytes de
`tool_response` e `error` e anexa ao arquivo uma linha com o id da sessão e o número,
nunca o comando, um caminho ou a saída. Nada aqui o registra; quem o faz, a pedido, é o
[`record-sizes`](../fs/README.md#medição-do-tamanho-das-saídas). Para medir, use um arquivo
nas sessões sem compactação e outro nas sessões com ela.

| Comando | Opção | Valor | Padrão |
|---|---|---|---|
| `record` | `--log` | Arquivo com caminho absoluto e extensão `.sizes`. | obrigatória |
| `record` | `--tool` | Nome de ferramenta contada (`Bash`); repetível. | todas |
| `report` | `--role` | Papel das sessões dos dois arquivos, como no contrato de uso. | obrigatória |
| `report` | `--before`, `--after` | Os arquivos sem e com compactação. | obrigatória |

- `record` não escreve no stdout e sai sempre com código 0; o motivo de não registrar vai
  para o stderr. Não grava por cima de link nem de pasta, e para em 16 MiB por arquivo.
- `report` imprime em JSON as sessões e a mediana de bytes por sessão de cada lado e a
  diferença. `comparison` é `null` se um lado não tem sessão; linha que não se entende é
  contada em `skipped_lines`.
- O tamanho é o dos campos da carga, não o de tokens, e sessão sem chamada contada não
  entra. O programa não foi exercitado numa sessão real.

## Hook de papel

`ads-role-hook` é o programa do hook `PreToolUse` da
[conferência de papel](../../core/README.md#conferência-de-papel), para as ferramentas
`Bash`, `PowerShell`, `Monitor`, `Edit`, `Write` e `NotebookEdit` (matcher
`Bash|PowerShell|Monitor|Edit|Write|NotebookEdit`). O comando do `Monitor` é julgado como o
do `Bash`; a fonte `ws` não roda comando e passa. Só a [abertura com papel](#abertura-com-papel)
o registra; sem papel configurado, nenhuma sessão é conferida.

| Opção | Valor | Padrão |
|---|---|---|
| `--role` | `coordinator`, `worker`, `audit` ou `one_off`. | obrigatória |
| `--can-publish` | `true` ou `false`. | `can_publish` da política |
| `--policy` | Arquivo completo no formato de [`role-check.toml`](../../../defaults/role-check.toml), com caminho absoluto. | o arquivo do produto |
| `--events` | Pasta do registro de eventos, com caminho absoluto. | sem registro |
| `--instructions` | Arquivo completo no formato de [`instructions.toml`](../../../defaults/instructions.toml), com caminho absoluto, de onde vêm as `restricted_paths`. Obrigatória para registrar. | sem registro |

- Regra em `deny` responde com `permissionDecision: "deny"` e a orientação; em `warn`,
  só com `additionalContext`, sem pular a confirmação do usuário. A resposta nomeia a
  regra, nunca o comando ou o caminho.
- **Erro deixa passar.** Opção, política ou carga inválida ou acima de 16 MiB: stdout
  vazio, motivo no stderr e código 0.
- **Registro.** Com `--events` e `--instructions`, cada negação ou aviso acrescenta a
  `role-events.jsonl`, na pasta dada, uma linha com o
  [evento do núcleo](../../core/src/role_check/event.rs) em JSON (`at`, `role`, `rule`,
  `mode`, `fragment`), que `summarize` conta. O trecho são as primeiras palavras do comando
  ou a extensão do arquivo; o comando completo e os caminhos com separador não são gravados, e o trecho para no
  `cd`, no `-C` e nas opções de pasta (antes delas, quando a pasta vem colada). Um nome solto em outra posição (`cat notas`) pode
  ficar no trecho. A pasta é
  criada privada do usuário, e uma pasta ou um arquivo que outra conta alcança, ou de rede,
  é recusado. `--events` ou `--instructions` repetido ou sem valor desliga só o registro.
  Falha no registro sai no stderr e não muda a resposta nem o código.
- **Pastas restritas** não são registradas, sem aviso: pasta atual ou arquivo editado
  dentro de uma delas (links resolvidos), e comando que nomeia o caminho ou o nome da
  pasta, também com os escapes `\` e crase. Com pastas restritas configuradas, também não se registra:
  carga sem `cwd` ou com um `cwd` relativo, incompleto ou inexistente, comando que muda de pasta (`cd`, `pushd`, `Set-Location`, `-C`,
  `--git-dir` e semelhantes) e o que não se consegue resolver (caminho de rede).
- **Limites do registro.** Um comando que chega a uma pasta restrita por variável, curinga,
  aspas no meio do nome ou um `cd` anterior da sessão não é reconhecido. O arquivo cresce
  sem rotação.
- **Resumo.** `ads-role-hook --summary --events <pasta> [--days <n>] [--policy <arquivo>]`
  imprime em JSON as contagens por papel, regra e modo na janela indicada e a quantidade de
  registros inválidos ignorados, sem expor seu conteúdo. A pasta precisa
  ser absoluta, local e privada do usuário; a leitura tem limite de tamanho e espera
  um registro em andamento. Uma pasta que não existe dá um resumo vazio e não é criada. Sem `--days`,
  usa `events.summary_days` da política, que vale 7 dias por padrão em
  [`defaults/role-check.toml`](../../../defaults/role-check.toml). `--policy` escolhe outro
  arquivo de política absoluto. `--days` aceita valores de 1 a 3650.
- A resposta segue a
  [referência de ganchos](https://code.claude.com/docs/en/hooks), lida em 27/12/2026. A
  recusa chegou ao agente numa sessão real da versão 2.1.358; o aviso (`warn`) ainda não
  foi exercitado.
- **Tempo por chamada.** Medido em 01/01/2027, do início ao fim do processo, com o binário
  de release e uma chamada negada (`gh pr merge`, só lida, nunca executada), sem registro de
  eventos: mediana de 50,0 a 53,1 ms, percentil 95 de 403 a 580 ms e máximo de 1145 a
  2348 ms, em três medições seguidas de 200 execuções. Notebook x86-64 de 16 threads e 20 GB
  de memória, com SSD e Windows 11, em uso por outros processos (CPU em 70% logo depois); a
  medição não separa o efeito dessa carga. Cada execução precisa devolver a negação: a
  chamada permitida não é medida, porque sai em silêncio, como uma conferência que falhou.
  Uma negação com registro não foi medida. Para repetir:
  `cargo build --release -p ads-adapter-claude --bin ads-role-hook -j 2` e
  `python tools/role_hook_timing.py --hook <binário> --runs 200`.

### Abertura com papel

`role` e `can_publish`, em [`[tools.claude]`](../../../defaults/harnesses.toml), dão a toda
sessão um papel e a permissão de publicar (padrão `false`); quem a pede não os escolhe.
`open_with_role` registra o hook em `--settings`, sem gravar configuração da ferramenta.

- **Na dúvida, a sessão não abre.** `RoleHookMissing`: o programa do hook não foi encontrado,
  ou a abertura foi por `open_params`, que não o recebe. `RoleHookBypassed`: `args` traz
  `--settings`, `--bare` ou `--safe-mode`, ou `program` é `.cmd` ou `.bat`.
- **Hook que não inicia ou não responde bloqueia a chamada** (`onFailure: "block"`, da versão
  2.1.295 em diante; antes, sem garantia). O erro que ele mesmo reconhece deixa passar.
- `disableAllHooks: false` vai junto e vale sobre o `true` do usuário ou do projeto; a
  configuração gerenciada pela organização ainda pode desligar o hook.
- **Limites.** Um papel só para todas as sessões da ferramenta, com as regras do produto. O
  daemon procura `ads-role-hook` na própria pasta, onde o pacote do Windows também o põe. Uma
  versão instalada de um pacote anterior a isso não o tem: ali, com papel, nenhuma sessão abre.

## Linha de status

`status_line::enable` e `disable` acrescentam e desfazem a chave `statusLine` num texto de
`settings.json` recebido; nenhum arquivo é aberto e o daemon ainda não as chama. O comando é
`ads-status-line --role <papel>`, com os limites de
[`handoff-budget.toml`](../../../defaults/handoff-budget.toml). O papel é o de
[`status-line.toml`](../../../defaults/status-line.toml), o mesmo das outras ferramentas; a chave
`role` troca só o desta. As demais escolhas ficam em
[`claude-status-line.toml`](../../../defaults/claude-status-line.toml). Só os limites em tokens
aparecem na linha: o de tamanho da transcrição não. Formato e fonte em
[tools.md](../../../docs/tools.md).

## Testes

`cargo test -p ads-adapter-claude -j 2` executa a suíte compartilhada de abertura
([`suite.rs` do núcleo](../../core/src/tool_launch/tests/suite.rs)) com o
identificador desta ferramenta. Ela cobre o ambiente do pai envenenado,
nomes sensíveis em `allow` e `set`, erros sem o conteúdo da entrada e a validação
de caminhos, apelidos, modo e ferramenta. `tests/capture.rs` usa só cargas
sintéticas: uma por evento, campos a mais, entradas inválidas, 2 MiB e erro sem o
conteúdo da carga. Os `tests/compaction_hook*.rs` executam o programa do hook em pastas
próprias, sem ler configuração de nenhuma ferramenta. `tests/role_hook.rs` executa o
programa do hook de papel e o registro de eventos com cargas sintéticas,
`tests/role_launch.rs` confere o registro dele na abertura e as recusas, e
`tests/output_size.rs` executa o programa de tamanhos.
