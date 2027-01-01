# Arquivos de instruções por ferramenta

O que cada ferramenta de IA de terminal lê como instruções do projeto, qual é o arquivo global de instruções dela, e se aceita um arquivo local que some ou substitua o [AGENTS.md](../AGENTS.md). Registro feito a partir da documentação oficial de cada ferramenta, com a data da consulta. Nada aqui vem de teste próprio nem de fonte de terceiros; o que a documentação oficial não diz está marcado **não verificado**.

Atualize a linha quando a ferramenta mudar de comportamento ou quando a documentação for consultada de novo.

## Resumo

| Ferramenta | Versão | Arquivo global | Lê `AGENTS.md` | Lê `CLAUDE.md` | Arquivo local (fora do git) | Soma ou substitui | Importa outro arquivo | Fonte e data da consulta |
|---|---|---|---|---|---|---|---|---|
| Claude Code | v2.1.277 ou posterior para ler `AGENTS.md` direto; demais itens sem versão citada | `~/.claude/CLAUDE.md` | sim, só quando não há `CLAUDE.md` nem `CLAUDE.local.md` (padrão), ou pelo import | sim | `CLAUDE.local.md`; `.claude/settings.local.json` | soma: lido depois do `CLAUDE.md` da mesma pasta | sim, `@caminho` | [Memória do Claude Code](https://code.claude.com/docs/en/memory), 16/11/2026 |
| Codex | não verificado (a página não cita versão) | `AGENTS.override.md` ou `AGENTS.md` em `~/.codex` (ou `CODEX_HOME`) | sim | não (só se listado em `project_doc_fallback_filenames`) | `AGENTS.override.md` | substitui: no máximo um arquivo por pasta, e o override vem antes do `AGENTS.md` | não documentado | [AGENTS.md no Codex](https://learn.chatgpt.com/docs/agent-configuration/agents-md), 16/11/2026 |
| Antigravity | não verificado (a página não cita versão) | `AGENTS.md` e `GEMINI.md` em `~/.gemini`; no aplicativo e na CLI, também em `~/.gemini/config` | sim | não citado | não documentado | soma: todas as regras encontradas são combinadas | não documentado | [Regras do Antigravity](https://antigravity.google/docs/rules), 16/11/2026 |
| Qwen Code | conferido na documentação da 0.29.4; versão mínima não verificada | `~/.qwen/QWEN.md` | sim | não citado | `.qwen/QWEN.local.md` | soma: tudo é concatenado; o local vem depois do `QWEN.md` do projeto | sim, `@caminho` | [Memória](https://github.com/QwenLM/qwen-code/blob/v0.29.4/docs/users/features/memory.md), [configurações](https://github.com/QwenLM/qwen-code/blob/v0.29.4/docs/users/configuration/settings.md) e [regras](https://github.com/QwenLM/qwen-code/blob/v0.29.4/docs/users/features/rules.md) do Qwen Code, 04/12/2026 |
| Copilot CLI | não verificado (a página não cita versão) | `~/.copilot/copilot-instructions.md` e `~/.copilot/instructions/**/*.instructions.md` (ou `COPILOT_HOME`) | sim | sim, também `.claude/CLAUDE.md` | não documentado | soma: combina todos, tira cópias idênticas, sem precedência definida | sim, `@caminho` relativo, dentro do repositório | [Instruções do Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-custom-instructions), 04/12/2026 |

Nenhuma das cinco lê `AGENTS.local.md`: o Claude Code diz isso explicitamente; as outras não o citam entre os nomes que procuram.

## Claude Code

- **Projeto:** `./CLAUDE.md` ou `./.claude/CLAUDE.md`, nesta pasta e em todas as de cima, carregados na partida; os de subpastas carregam quando o agente mexe num arquivo delas. Também há regras em `.claude/rules/`.
- **Pessoal:** `~/.claude/CLAUDE.md` e `~/.claude/rules/`; da organização, um `CLAUDE.md` gerenciado em pasta do sistema.
- **Local:** `CLAUDE.local.md` na raiz do projeto, "carregado junto com o `CLAUDE.md` e tratado do mesmo jeito". Em cada pasta ele vem depois do `CLAUDE.md`. Os arquivos são concatenados, nunca sobrepostos. Configuração local em `.claude/settings.local.json`.
- **`AGENTS.md`:** por padrão é lido só quando não existe `CLAUDE.md`, `.claude/CLAUDE.md` nem `CLAUDE.local.md` nesta pasta ou acima. Neste repositório o `CLAUDE.md` existe e importa o `AGENTS.md` (`@AGENTS.md`), então o `AGENTS.md` é lido pelo import. Uma configuração (`claude-md-and-agents-md`) lê os dois juntos.
- **Não lidos:** `AGENTS.local.md`, `AGENTS.override.md` e o que está em `.agents/`.
- **Import:** `@caminho`, relativo ao arquivo que importa, até quatro níveis. Import que sai da pasta de trabalho pede aprovação uma vez por projeto.
- **Linha de status:** chave `statusLine` do `settings.json` (objeto `type: "command"` e `command`; há campos opcionais, como `padding`, que o produto não grava); o comando roda num shell e recebe JSON no stdin. Fonte: [Status line](https://code.claude.com/docs/en/statusline), consultada em 29/12/2026.
- **Consequência aqui.** `CLAUDE.local.md` soma às regras deste repositório; não precisa repetir o `AGENTS.md`. Criar um `CLAUDE.local.md` não desliga o `AGENTS.md` neste repositório, porque ele chega pelo import do `CLAUDE.md`.

## Codex

- **Global:** na pasta do Codex (`~/.codex` ou `CODEX_HOME`), usa `AGENTS.override.md` se existir, senão `AGENTS.md`; só o primeiro não vazio.
- **Projeto:** percorre da raiz do projeto até a pasta atual e "inclui no máximo um arquivo por pasta", procurando nesta ordem: `AGENTS.override.md`, `AGENTS.md`, e os nomes de `project_doc_fallback_filenames`. Outros nomes são ignorados.
- **Junção:** concatena da raiz para baixo; o que está mais perto da pasta atual vem depois e prevalece.
- **Limite:** `project_doc_max_bytes`, padrão de 32 KiB somados; passando disso, os arquivos seguintes não entram.
- **Consequência aqui.** Um `AGENTS.override.md` na raiz **substitui** este `AGENTS.md` para o Codex: as regras deste arquivo deixam de ser lidas. Como não há import documentado, um override precisa copiar as regras, e a cópia envelhece. Prefira um `AGENTS.md` numa subpasta ou o arquivo global. O `.gitignore` inclui o `AGENTS.override.md`.
- **Não verificado:** a versão mínima do Codex para esse comportamento; qualquer forma de import.

### Codex no Windows: PowerShell da Store falha no sandbox

- **Sintoma.** Comandos do sandbox falham com `CreateProcessAsUserW failed: 5 (access denied)` ao tentar iniciar `...\WindowsApps\pwsh.exe`. Medido numa estação do mantenedor em 05/12/2026: 200 de 210 execuções headless do Codex desde 28/11/2026 registraram o erro, 839 falhas no total (cerca de 4 por execução). Cada falha custa um turno do modelo até o agente cair para outro shell.
- **Causa.** O PowerShell 7 instalado pela Microsoft Store aparece em `WindowsApps` como alias de execução de aplicativo, não como executável comum. O sandbox do Codex inicia os comandos com um token restrito, e um token restrito não consegue iniciar um alias de execução de aplicativo; o `CreateProcessAsUserW` recusa com acesso negado.
- **Correção suportada 1 (recomendada).** Instalar o PowerShell 7 pelo pacote MSI ou pelo winget, para a máquina inteira (`winget install --id Microsoft.PowerShell --scope machine`, ou o MSI com instalação para todos os usuários). O executável fica em `C:\Program Files\PowerShell\7\pwsh.exe`; confirme que essa pasta vem antes de `WindowsApps` no `PATH` e, se a versão da Store continuar instalada, desligue o alias `pwsh.exe` em Configurações > Aplicativos > Configurações avançadas > Aliases de execução de aplicativo.
- **Correção suportada 2.** Configurar o shell que o Codex usa para um executável que não seja alias, como o `C:\Program Files\PowerShell\7\pwsh.exe` ou o `powershell.exe` do Windows. A chave de configuração depende da versão do Codex e não foi verificada aqui; consulte a documentação da versão instalada antes de usá-la.
- **Como verificar.** Rode `codex exec --sandbox workspace-write "Run pwsh -v and print the output"`. Com a correção, a saída traz a versão do PowerShell e nenhum `CreateProcessAsUserW failed`; sem ela, o erro aparece e o agente tenta outro shell.
- **Prontidão.** `ads-launcher --powershell-check` e o passo `powershell_check` do `--installer-apply` reportam, antes de qualquer agente rodar, um PowerShell que só exista pela Store; a instalação avisa sem falhar ([Instalador](installer.md#aplicação-e-retomada)).

## Antigravity

- **Projeto:** `AGENTS.md` ou `GEMINI.md`, `.agents/AGENTS.md` ou `.agents/GEMINI.md` e `.agents/rules/*.md` (o nome antigo `.agent/rules/` ainda vale), na pasta de trabalho e nas de cima até a raiz do repositório. Em `.agents/rules/` só os `.md` do primeiro nível. Regras de subpastas abaixo da pasta de trabalho não são carregadas.
- **Global:** `~/.gemini/AGENTS.md`, `~/.gemini/GEMINI.md`; no aplicativo e na CLI também `~/.gemini/config/AGENTS.md` e `~/.gemini/config/GEMINI.md`; regras modulares em `~/.gemini/config/rules/*.md`, com cabeçalho YAML.
- **Junção:** "as regras são cumulativas, não de substituição": tudo o que é encontrado entra no prompt. A página não define precedência entre arquivos.
- **CLI (`agy`):** lê a partir da pasta onde foi iniciada até a raiz do repositório; não aceita menção manual de regra.
- **Linha de status:** chave `statusLine` (objeto `type`, `command`, `stack_with_default`) em `~/.gemini/antigravity-cli/settings.json`; o comando roda com `sh -c` (`cmd /c` no Windows) e recebe no stdin `context_window.current_usage` (objeto), `used_percentage` e `context_window_size`. Fonte: [Status line customization](https://antigravity.google/docs/cli/statusline), consultada em 2026-12-28; a página não cita versão.
- **Não verificado:** versão; leitura de `CLAUDE.md`; existência de arquivo local fora do git; forma de import; o que vale quando duas regras se contradizem.

## Qwen Code

- **Global:** `~/.qwen/<nome do arquivo de contexto>`, por padrão `~/.qwen/QWEN.md`, "para todos os seus projetos". Regras modulares em `~/.qwen/rules/` (ou `$QWEN_HOME/rules/`).
- **Projeto:** procura o arquivo de contexto na pasta atual e em cada pasta de cima, até a raiz do projeto ("identificada por uma pasta `.git`") ou a pasta pessoal. Se o repositório já tem um `AGENTS.md`, "o Qwen também o lê". O nome do arquivo muda com `context.fileName` (texto ou lista). Regras de projeto em `<projeto>/.qwen/rules/` só valem quando a pasta de trabalho é confiável.
- **Local:** `.qwen/QWEN.local.md`, "só você, só neste projeto". Carrega depois do `QWEN.md` do projeto, então "pode complementar ou sobrepor" as regras do time. A ferramenta não o põe no `.gitignore`; este repositório já o exclui.
- **Junção:** o conteúdo de todos os arquivos encontrados é concatenado, cada um com a indicação da origem, do global para o mais específico; o mais específico "normalmente sobrepõe ou complementa" o mais geral. O diálogo `/memory` mostra a ordem final. Arquivos que se contradizem deixam a ferramenta "inconsistente", sem regra de desempate.
- **Import:** `@caminho` em qualquer ponto do arquivo, relativo ao arquivo que importa.
- **Consequência aqui.** As regras deste repositório chegam pelo `AGENTS.md`. Um `.qwen/QWEN.local.md` soma a elas e não precisa repeti-las, mas pode contradizê-las, e nada define qual vence.
- **Linha de status:** chave `ui.statusLine` (objeto `type: "command"`, `command`) em `~/.qwen/settings.json`; o comando roda com `/bin/sh` (`cmd.exe` no Windows) e recebe JSON no stdin. Fonte: [Status line](https://qwenlm.github.io/qwen-code-docs/en/users/features/status-line/), atualizada em 17/12/2026 e consultada em 28/12/2026; a página não cita versão mínima nem diz se o arquivo aceita comentários.
- **Restrições no lançamento:** verificadas no código da versão 0.35.1, consultado em 31/12/2026. [`top-level-options.ts`](https://github.com/QwenLM/qwen-code/blob/v0.35.1/packages/cli/src/config/top-level-options.ts) declara `--exclude-tools` (lista) e `--approval-mode` (`plan` entre os valores); [`config.ts`](https://github.com/QwenLM/qwen-code/blob/v0.35.1/packages/serve/src/support/config/config.ts) soma cada nome excluído às regras de negação; [`rule-parser.ts`](https://github.com/QwenLM/qwen-code/blob/v0.35.1/packages/core/src/permissions/rule-parser.ts) faz a regra `edit` valer para `edit`, `write_file` e `notebook_edit`, e a `run_shell_command` para `run_shell_command` e `monitor`; `exec` consta na mesma tabela de nomes, e `Delete` é o nome da ferramenta de apagar arquivo em [`tool-names.ts`](https://github.com/QwenLM/qwen-code/blob/v0.35.1/packages/harness/core/src/tools/tool-names.ts); o [catálogo de `packages/core`](https://github.com/QwenLM/qwen-code/blob/v0.35.1/packages/core/src/tools/tool-names.ts) traz `autofix_pr`, `enter_worktree`, `exit_worktree`, `save_memory`, `manage_memory`, `cron_create`, `cron_delete`, `loop_wakeup`, `image_gen`, `video_gen`, `artifact` e `create_sub_session`. `--input-file` deixa outro processo enviar comandos à sessão, `--json-file` grava os eventos da sessão num arquivo desde a abertura, por cima do conteúdo existente, e `--telemetry-outfile` acrescenta a um arquivo. Sem as duas primeiras opções, a CLI usa `dualOutput.inputFile` e `dualOutput.jsonFile` das configurações; um valor vazio na linha de comando vence a configuração, e a CLI não inicia o observador de entrada nem abre arquivo de saída. `--worktree` cria worktree e branch ao abrir e `autofix-pr` é subcomando. O efeito dessas negações não foi exercitado numa instalação da CLI. A [página de modos](https://qwenlm.github.io/qwen-code-docs/en/users/features/approval-mode/), atualizada em 17/12/2026, descreve o `plan` como só análise e mostra como sair dele dentro da sessão (`/plan exit`, `/approval-mode`).
- **Não verificado:** se o `QWEN.md` global acompanha `QWEN_HOME` (as páginas de memória e de configurações citam só `~/.qwen`); se trocar `context.fileName` deixa de ler o `AGENTS.md`; se o `AGENTS.md` também é procurado nas pastas de cima e se existe `~/.qwen/AGENTS.md`; a ordem entre `AGENTS.md` e `QWEN.md`; onde a busca para numa worktree do Git, em que `.git` é um arquivo e não uma pasta; limite de tamanho do arquivo; profundidade do import e import de fora da pasta de trabalho; leitura de `CLAUDE.md`.

## Copilot CLI

- **Global:** `$HOME/.copilot/copilot-instructions.md` e `$HOME/.copilot/instructions/**/*.instructions.md`. Com `COPILOT_HOME`, essa pasta substitui `$HOME/.copilot` nos dois casos.
- **Projeto:** `.github/copilot-instructions.md`, `AGENTS.md`, `CLAUDE.md` (também `.claude/CLAUDE.md`) e `GEMINI.md`, procurados na raiz do repositório, na pasta atual, nas pastas entre as duas e nas pastas do caminho de um arquivo em que o agente trabalha. `.github/instructions/**/*.instructions.md` vale só para os arquivos que casam com o `applyTo`. `COPILOT_CUSTOM_INSTRUCTIONS_DIRS` acrescenta pastas, separadas por vírgula, com `AGENTS.md` e `*.instructions.md`.
- **Local:** nenhum arquivo de projeto fora do git é documentado.
- **Junção:** combina as instruções de todos os arquivos aplicáveis e tira cópias idênticas do arquivo pessoal, das instruções do repositório e das de agente, mas "não define uma ordem geral de precedência"; a página pede para evitar conflitos. O comando `/instructions` lista os arquivos achados na sessão e liga ou desliga cada um. Mudança num arquivo só vale numa sessão nova ou retomada.
- **Import:** `@` seguido de caminho relativo em `.github/copilot-instructions.md`, `AGENTS.md` e `CLAUDE.md`, inclusive dentro de arquivos referenciados. O arquivo precisa estar no repositório, ou na pasta de instruções pessoais; caminho absoluto e `~/` não carregam. Em `GEMINI.md` e `*.instructions.md` a referência não é expandida.
- **Consequência aqui.** O Copilot CLI lê o `AGENTS.md` e também o `CLAUDE.md`, que importa o `AGENTS.md`: as regras podem entrar duas vezes no contexto. Como não há arquivo local de projeto, preferência pessoal vai no arquivo global, que soma. `/instructions` permite desligar o `AGENTS.md` numa sessão; quem faz isso sai das regras deste repositório.
- **Linha de status:** chave `footer.showContextWindow` (booleano; item nativo do uso de contexto) em `~/.copilot/settings.json` (ou `COPILOT_HOME`), que aceita comentários (JSONC). Fonte: [Configuration directory](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference), consultada em 2026-12-28; a página não cita versão nem mostra exemplo do objeto `footer`.
- **Papel no lançamento:** `--deny-tool=<padrões>` (lista separada por vírgulas; `shell(git push)`, `shell(gh:*)`, `shell`, `write`), em que a negação vence a permissão, mesmo com `--allow-all`, e `--disable-builtin-mcps`, que desliga os servidores MCP embutidos, inclusive o do GitHub. Fontes: [Command reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference) e [Allowing tools](https://docs.github.com/en/copilot/how-tos/copilot-cli/use-copilot-cli/allowing-tools), consultadas em 2026-12-31; as páginas não citam a versão mínima dessas opções. `worker` recebe `shell(git push), shell(gh:*)`; `audit` recebe `shell, write`; os dois recebem `--disable-builtin-mcps` e `--disable-mcp-server=computer-use`, que a primeira opção não desliga. A sessão não abre com `coordinator` nem `one_off`: nada aqui impõe as regras desses papéis.
- **Lacuna do papel.** A ferramenta aceita o token salvo no login dela (chaveiro ou arquivo da pasta de configuração) e, por último, o do `gh auth token` ([Authentication](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/authenticate-copilot-cli)): retirar as variáveis não retira a permissão de publicar. Não verificado se `shell(git push)` pega `git -C <pasta> push`, outros programas que publicam, scripts ou apelidos. Continuam fora: servidores MCP do usuário e de plugins já instalados.
- **Não verificado:** versão mínima para esse comportamento (1.0.120 era a última versão publicada do pacote `@github/copilot`, o da [página de instalação](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli), na data da consulta); se a remoção de cópias idênticas acontece depois de expandir os imports; leitura de `CLAUDE.local.md` e `AGENTS.local.md`, que a página não cita.

## Regra para quem cria um arquivo local

- Claude Code: use `CLAUDE.local.md`; ele soma.
- Codex: não use `AGENTS.override.md` na raiz deste repositório. Se precisar, ponha as preferências pessoais no arquivo global da pasta do Codex.
- Antigravity: nenhum arquivo local de projeto fora do git está documentado. Regra pessoal vai na pasta `~/.gemini` e soma ao `AGENTS.md`, sem substituí-lo.
- Qwen Code: use `.qwen/QWEN.local.md`; ele soma e já está no `.gitignore`. Não repita as regras do `AGENTS.md` nem as contradiga.
- Copilot CLI: nenhum arquivo local de projeto está documentado. Regra pessoal vai em `~/.copilot/copilot-instructions.md` (ou em `COPILOT_HOME`) e soma ao `AGENTS.md`; não crie arquivo de instruções no repositório para isso.
- Ferramenta que não está nesta página: não presuma que o arquivo local soma. Comece o arquivo importando o `AGENTS.md` de forma explícita, como manda o [AGENTS.md](../AGENTS.md).

## Guarda de captura da memória

`tools/memory_capture_guard.py` fica na frente do hook do gravador de memória de sessão e descarta, em silêncio, os eventos que pertencem a uma pasta de trabalho protegida. Um marcador por repositório só parava os eventos de ferramenta; prompts e limites de sessão da pasta ainda chegavam ao armazenamento compartilhado. Medido numa estação do mantenedor: 25 de 66 projetos gravados e 79% das observações guardadas vinham de uma só pasta de trabalho. Com a guarda, 12 de 12 casos passaram, com cerca de 85 ms a mais por evento.

**Uso.** O hook passa a chamar a guarda, e o comando real vai depois de `--`:

```
python tools/memory_capture_guard.py -- <comando-do-gravador> [argumentos]
```

A guarda lê o evento (JSON no stdin) e faz uma de duas coisas: descarta (código 0, sem saída, nada repassado) ou repassa os bytes sem alteração ao comando real, devolvendo a saída e o código de saída dele.

**Parâmetros (variáveis de ambiente).**

| Variável | Padrão | O que faz |
|---|---|---|
| `ADS_CAPTURE_GUARD_FOLDERS` | vazio (guarda inativa) | Pastas protegidas, separadas por `;` |
| `ADS_CAPTURE_GUARD_HOOK` | vazio | Comando real do gravador, usado quando não vem como argumento; também é o que o modo de conferência procura |
| `ADS_CAPTURE_GUARD_DIR_VARS` | `CLAUDE_PROJECT_DIR` | Variáveis com a pasta do projeto, separadas por `;` |

**Quando descarta.** A pasta atual ou a variável da pasta do projeto está dentro de uma pasta protegida, ou o texto do evento cita uma pasta protegida em uma destas formas: caminho com unidade e barra comum ou invertida, barras invertidas escapadas (`C:\pasta`), caminho de montagem POSIX (`/c/`, `/mnt/c/`, `/mnt/host/c/`, `/cygdrive/c/`; os três últimos também dentro de outra raiz, como `\\wsl$\Ubuntu\mnt\c\`), compartilhamento administrativo da unidade (`\\servidor\c$\`) ou o nome com traços que algumas ferramentas derivam do caminho (`C--pasta-nome`). A comparação ignora maiúsculas, componentes `.` e pontos e espaços no fim de uma pasta (`C:\pasta.\nome` é `C:\pasta\nome`). Uma pasta cujo nome só começa com o nome protegido (`Acme2`, `Acme-old`) não casa; a exceção é a forma com traços, em que `-` depois do nome conta como subpasta, porque ela não distingue uma subpasta de um nome mais longo.

**Como escrever a lista.** Cada entrada de `ADS_CAPTURE_GUARD_FOLDERS` é lida como a política lê as suas: com unidade, em uma das formas de montagem acima (`/mnt/c/pasta` é `C:\pasta`) ou com o prefixo `\\?\` antes da unidade (`\\?\C:\pasta`), também com `.` no meio e com pontos ou espaços no fim de uma pasta. Escreva a unidade: uma entrada sem ela (`/pasta`) cobre `C:\pasta`, mas a guarda, ao contrário da política, não a reconhece nas formas de montagem (`/c/pasta`, `/mnt/c/pasta`), nem na pasta atual. Se uma entrada for outro caminho de dispositivo (`\\.\`, `\??\`, `\\?\UNC\`) ou sair da sua raiz (`C:\..`), a guarda descarta todos os eventos até a lista ser corrigida.

**Falha fechada.** Qualquer erro dentro da guarda descarta o evento. Comando real ausente ou que não abre termina com código 0 sem saída, para não quebrar a ferramenta que chamou. O código de saída do comando real, quando ele roda, é repassado.

**Modo de conferência.** `ADS_CAPTURE_GUARD_HOOK=<gravador> python tools/memory_capture_guard.py --check <settings.json> [...]` lista as entradas de hook que ainda chamam o gravador direto, sem a guarda. Código 0 = nenhuma, 1 = achou, 2 = arquivo ilegível ou parâmetro ausente.

Testes: `python -m unittest discover -s tools -p 'test_memory_capture_guard.py'`.

## Detecção das ferramentas no primeiro uso (só status)

Plano para o passo `tool_status:<ferramenta>` do instalador ([ADR 0029](adr/0029-installer-v0-1-0.md), [Instalador](installer.md#primeiro-uso)). Nada aqui é código novo: o adaptador de status já existe no módulo `tool_status` do lançador (`crates/launcher/src/tool_status.rs`) e o instalador só o chama pelo `first_run`.

**O que o instalador pode chamar.** Apenas `ProbeSource`, que implementa `StatusSource`. O comando é fixo no código, nunca vem de configuração nem de pedido, e só existe para duas ferramentas:

| Ferramenta | Comando | Formato | Código de saída |
|---|---|---|---|
| `claude` | `claude auth status` | objeto JSON | 0 logado, 1 não logado |
| `codex` | `codex login status` | texto livre | 0 logado, 1 não logado |

Qualquer outro nome de `first_run_tools` vira `no_status:unsupported` e nada é executado. Antigravity, Qwen Code e Copilot CLI não têm comando de status adotado; entram só depois de uma entrada em `spec` e de um teste. Nenhum comando de login ou logout é executado (C1, [ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md)).

**Campos não secretos que ele consome.** Lista permitida da ADR 0022, e nada além dela:

| Campo do contrato | Chave no JSON do `claude` | Regra de aceite |
|---|---|---|
| `logged_in` | `loggedIn`, combinado com o código de saída | booleano; o código de saída 0 com `loggedIn: false` vale como não logado |
| `auth_method` | `authMethod` (no `codex`, só as frases fixas "chatgpt" e "api key") | até 32 caracteres de `a-z`, `0-9`, `.`, `_`, `-` |
| `provider` | `apiProvider` ou `provider` | mesma regra |
| `plan_type` | `subscriptionType` ou `planType` | mesma regra |
| `config_directory` | `configDirectory` | caminho absoluto válido; outro valor é descartado |

E-mail, organização, identificador de conta, token e qualquer outra chave são ignorados na leitura. O valor fora da regra é descartado, não cortado. A saída bruta nunca vai para o diário nem para o log: o diário recebe só `logged_in`, `not_logged_in` ou `no_status:<motivo>`.

**Como o comando roda.** Ambiente limpo (`ads-child-env`, lista permitida), sem entrada, sem janela, erro padrão descartado. Parâmetros de `defaults/installer.toml`, todos trocáveis: `first_run_tools` (padrão `claude`, `codex`; lista vazia não consulta nenhuma), `tool_status_timeout_ms` (padrão 5000, aceito 1 a 60000) e `tool_status_max_output_bytes` (padrão 65536, aceito 1 a 1048576). A validação desses valores está em `InstallerConfig::parse` (`crates/launcher/src/installer_config.rs`). Passado o tempo limite, o processo é encerrado.

**Resultados e como testar.** Os testes usam um `CommandRunner` falso, então nenhuma ferramenta real é iniciada (arquivo `crates/launcher/src/tool_status_tests.rs`).

| Cenário | Motivo registrado | Teste |
|---|---|---|
| Programa ausente | `no_status:not_found` | `a_missing_binary_is_no_status_with_the_reason`; `the_system_runner_reports_a_missing_program` (sem fake, processo real inexistente) |
| Tempo limite | `no_status:timeout` | `a_timeout_is_no_status_with_the_reason` |
| Saída malformada (JSON ilegível com código 0, saída maior que o limite) ou código fora de 0 e 1 | `no_status:unexpected_output` ou `no_status:exit_error` | `bad_exit_codes_and_unexpected_output_give_no_status` |
| Campo fora da lista ou valor inválido | campo descartado; estado mantido | `fields_outside_the_allowed_list_are_dropped`; `an_invalid_config_directory_is_dropped` |
| Ferramenta sem comando conhecido | `no_status:unsupported`, nada executado | `an_unknown_tool_is_unsupported_and_runs_nothing` |
| Ambiente do filho | só nomes permitidos | `the_child_environment_keeps_only_allowed_names` |
| Diário sem saída bruta | só o estado | `the_apply_command_journals_the_probe_result_and_no_raw_output` |
| Limites da configuração | erro de validação | `installer_defaults_tests.rs`, casos de `tool_status_timeout_ms` e `tool_status_max_output_bytes` |

Comando: `cargo test -p ads-launcher tool_status` e `cargo test -p ads-launcher installer_defaults`.

**Lacunas do plano (a fazer, cada uma com teste antes de entrar).** O adaptador observa a conta `primary`; o apelido da conta por perfil ainda não é passado. A conferência de `authMethod` contra `api_key`, `oauth_token` e `api_key_helper` (ADR 0022) é do consumidor do status, não da sondagem. Os formatos de saída dos dois comandos foram vistos na documentação de cada ferramenta e podem mudar: saída que o parser não entende cai em `unexpected_output`, nunca em "logado" sem campos. Ligar uma fonte de status ao primeiro uso real continua na lista de pendências do [Instalador](installer.md).

## Limites por papel e lacunas

O núcleo mantém o papel e `can_publish` da sessão e avalia comandos de shell e edições. A tabela registra o que os adapters conectam hoje; recursos equivalentes dentro de cada CLI só são afirmados quando verificados.

| Ferramenta | Mecanismo atual no repositório | Fallback de publicação | Lacuna antes da chamada |
|---|---|---|---|
| Claude Code | Hook `PreToolUse` via `ads-role-hook`, registrado para `Bash`, `PowerShell`, `Monitor`, `Edit`, `Write` e `NotebookEdit`; aplica a política do núcleo. | A sessão passa `can_publish` ao hook; a política padrão é `false` para publicação por `worker`, e `audit` nunca publica. | Outros tipos de chamada e chamadas que o hook não consegue interpretar não são bloqueados por essa verificação. |
| Codex | Para `audit`, inicia com `--sandbox read-only`; recusa abrir com qualquer outro papel ou com `can_publish=true`. | Elevação de publicação não suportada: a abertura da sessão é recusada. | Não inspeciona cada chamada antes da execução; o sandbox de leitura é a restrição de lançamento disponível. |
| Antigravity | Sem mecanismo que imponha um papel: o adapter recusa abrir com qualquer papel ou com `can_publish=true`. | Elevação de publicação não suportada: a abertura da sessão é recusada. Retenção de token de publicação pela CLI: **não verificado**. | Chamadas não são interceptadas pelo repositório antes da execução; suporte da CLI a hook pré-chamada: **não verificado**. |
| Qwen Code | Para `audit`, inicia com `--exclude-tools edit run_shell_command Delete exec autofix_pr enter_worktree exit_worktree save_memory manage_memory cron_create cron_delete loop_wakeup image_gen video_gen artifact create_sub_session --input-file= --json-file= --approval-mode plan`; recusa programa `.cmd`/`.bat`, subcomandos, `--input-file`, `--json-file`, `--json-fd`, `--telemetry-outfile`, `--worktree` e argumentos que trocam o modo; recusa qualquer sessão com `can_publish=true` ([fonte](#qwen-code)). | Elevação de publicação não suportada: a abertura é recusada. A política de ambiente não passa `GH_*`, `GITHUB_*`, `QWEN_*` nem `DASHSCOPE_*` à sessão. | O hook `PreToolUse` da CLI se configura em arquivo de configurações, sem opção de lançamento, e não é usado. `coordinator`, `worker` e `one_off` não têm restrição de comando. Login guardado por `gh` ou pelo auxiliar de credenciais do Git continua alcançável. Em `audit`, ferramentas MCP, subagentes, `agent` e `workflow` não entram na lista negada, que é por nome (uma ferramenta nova da CLI fica fora dela até ser acrescentada), nem as ferramentas de mídia `omni_*`, que gravam arquivos derivados e só chegam ao modelo quando a configuração as abre; `telemetry.outfile` das configurações continua valendo, e a pessoa pode sair do modo `plan`. |
| Copilot CLI | No lançamento, `--deny-tool` e `--disable-builtin-mcps` para `worker` e `audit`; recusa abrir com qualquer outro papel ([detalhes](#copilot-cli)); o daemon ainda não usa o adapter. | Elevação de publicação não suportada: a abertura da sessão é recusada. A política de ambiente retira os tokens; o login salvo continua valendo. | Não inspeciona cada chamada antes da execução; vale só a lista de negação lida pela própria ferramenta. |

O hook do Claude Code também deixa passar chamadas que não reconhece; se não iniciar ou não responder, o lançamento configura falha como bloqueio. Codex, Antigravity, Qwen Code e Copilot CLI recusam a elevação de publicação em vez de tentar implementá-la; nenhum token de publicação específico aparece nos adapters atuais.
