# Instalador v0.1.0

Este documento descreve o fluxo de instalação num PC novo definido pela [ADR 0029](adr/0029-installer-v0-1-0.md) e diz, fatia por fatia, o que já existe e o que falta. O que está em "Fluxo previsto" é o plano, não comportamento disponível. Hoje não há pacote instalável, programa de instalação nem desinstalador.

## Escopo

Windows 10/11 x64, instalação por usuário, sem administrador. Ficam para depois: macOS e Linux, assinatura de código do instalador, relé e PWA remotos, atualização automática iniciada pelo instalador, instalação para todos os usuários e outras ferramentas de IA além das já adaptadas. Sem certificado de código, o Windows pode avisar sobre o instalador; o manifesto assinado protege o conteúdo, não esse aviso.

## Fluxo previsto

1. **Baixar e conferir.** O instalador baixa o pacote gerado pelo CI e confere o manifesto assinado e o SHA-256 de cada arquivo ([ADR 0015](adr/0015-ci-built-artifact-with-verified-self-update.md)). Sem conferência, não instala. Artefatos, chave pública confiável, consentimento, relato de erro e a ordem das conferências estão em [Partida num PC limpo](adr/0029-installer-v0-1-0.md).
2. **Instalar.** Descompacta em `%LOCALAPPDATA%`, na pasta da versão, grava o ponteiro de versão atual de forma atômica, cria o atalho no menu Iniciar e inicia o lançador. Se a instalação for interrompida, a versão anterior e o ponteiro atômico permitem voltar.
3. **Primeiro uso.** Cria a pasta privada do produto e as pastas de perfil de conta ([ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md)) e confere se o cofre do sistema está pronto ([ADR 0026](adr/0026-operating-system-vault.md)); as entradas do cofre são criadas pelo daemon na primeira abertura do armazenamento. Detecta as ferramentas de IA instaladas só pelo comando de status delas; nunca abre credencial e nunca faz login nem logout.
   - **Prontidão do PowerShell.** Antes de qualquer agente rodar, confere qual `pwsh.exe` o `PATH` resolve. Se for só o alias da Store (caminho em `WindowsApps`) e não houver `C:\Program Files\PowerShell\7\pwsh.exe`, a conferência reporta o problema e aponta a correção em [Codex no Windows](tools.md#codex-no-windows-powershell-da-store-falha-no-sandbox): o sandbox do Codex não consegue iniciar esse alias. Só lê o `PATH` e o sistema de arquivos; não instala nada nem altera o `PATH`. Roda por `ads-launcher --powershell-check`, que imprime um JSON com `status` (`ready`, `store_alias_only` ou `not_found`) e sai com código 1 só em `store_alias_only`. O `--installer-apply` a chama como passo `powershell_check` (veja [Aplicação e retomada](#aplicação-e-retomada)).
   - **Diagnóstico da instalação.** `ads-launcher --doctor` só lê e imprime um JSON com o estado da instalação por usuário: `install` (raiz, versão atual, estado do ponteiro de versão atual em `pointer`, versão anterior e pasta de versões), `folders` (pasta de instalação, de trabalho e de perfis, cada uma `present`, `missing` ou `unusable`), `shortcuts` (atalhos planejados, se o diário os registrou e se o arquivo existe), `powershell` (o mesmo resultado de `--powershell-check`) e `vault`. O lançador não tem sonda de cofre (o cofre é do daemon e o lançador nunca abre segredos), então `vault.status` é sempre `not_probed`. `pointer` é `valid` quando aponta uma versão instalada, `missing` sem ponteiro, `dangling` quando nomeia uma versão que não está instalada (o nome sai em `pointer_target`) e `invalid` quando o conteúdo não é um nome de versão. `previous_version` é a versão que o `--rollback-apply` restauraria: a anterior registrada no diário, só se a versão atual também consta no diário e a pasta e o recibo da anterior passam pela mesma conferência do rollback; quando uma dessas condições falha, `previous_version` fica nulo e o motivo sai em `previous_version_error`. Sem diário, `current_version` continua lida do ponteiro e `previous_version` fica nulo sem erro; um diário que não pode ser lido (corrompido, que não é arquivo ou de outra conta) sai em `install.error` sem o conteúdo das linhas, `previous_version` fica nulo e nenhum atalho conta como registrado. `healthy` é verdadeiro quando `install.error` está ausente (um diário que não pode ser lido, por exemplo, o torna falso), há versão atual, todas as pastas existem, todo atalho registrado existe e o PowerShell está pronto. Sai com 0 mesmo com instalação vazia ou parcial; não cria, repara nem remove nada.
4. **Desinstalar.** Remove só as pastas do produto e o atalho criado por ele, por caminho literal conferido. Não toca nas pastas das ferramentas de IA nem nos arquivos do usuário.
5. **Organização de arquivos.** O dono escolhe uma pasta; o produto faz o backup, gera um plano (dry-run) com cada movimento, pede autorização item a item pelo portão de ações destrutivas e confere de novo depois de executar (R6). Nada fora da pasta escolhida; nada apagado, só movido.

Os parâmetros de origem do pacote, pasta de instalação, atalhos e organização de arquivos estão em [`defaults/installer.toml`](../defaults/installer.toml).

Cada passo que já existe na develop está descrito em [Passos disponíveis](#passos-disponíveis), com o arquivo de parâmetros, o que muda e o que nunca é tocado.

## Sequência de comandos

Ordem de uso do `ads-launcher` na develop, conferida com a mensagem de uso do próprio lançador (`USAGE` em `crates/launcher/src/main.rs`). Os comandos de gravação exigem `--consent`; cada um tem uma forma de simulação que não grava nada. Todos leem `LOCALAPPDATA` e precisam dela absoluta.

| Etapa | Comando | Grava? | Saída |
|---|---|---|---|
| Resumo da instalação | `--installer-plan [--package <dir> [--manifest <file>] [--public-key <file>] [--config <file>]]` ou `--installer-apply --dry-run [--package <dir> ...]` | Não | O primeiro imprime o plano em JSON ([Relatório de simulação](#relatório-de-simulação)); o segundo lista, por passo, o que rodaria ou já está feito ([Aplicação e retomada](#aplicação-e-retomada)). |
| Instalar | `--installer-apply --consent [--package <dir> [--manifest <file>] [--public-key <file>]]` | Sim | Linhas por passo e o diário `installer-apply.jsonl` ([Aplicação e retomada](#aplicação-e-retomada)). Com `--package`, confere o pacote antes de qualquer passo. |
| Atualizar | `--update --dry-run --package <dir> [--manifest <file>] [--public-key <file>]`, depois `--update --consent --package <dir> ...` | Só com `--consent` | `update: would_run (<atual> -> <nova>)` na simulação e `update: done (<atual> -> <nova>)` ao aplicar ([Atualização de versão](#atualização-de-versão)). A consulta de saúde depois da troca depende da [ADR 0015](adr/0015-ci-built-artifact-with-verified-self-update.md). |
| Rollback | `--rollback-apply --dry-run`, depois `--rollback-apply --consent` | Só com `--consent` | `rollback: would_run (<atual> -> <anterior>)` na simulação e `rollback: done (<atual> -> <anterior>)` ao aplicar ([Rollback](#rollback)). |
| Resumo da desinstalação | `--uninstall-plan` | Não | Relatório em JSON do que seria removido ([README](../crates/launcher/README.md#layout-de-instalação-por-usuário-e-desinstalação)). |
| Desinstalar | `--uninstall-apply --consent` | Sim | Relatório em JSON; código de saída 1 enquanto o passo `shortcut:*` deixar a pasta de instalação `blocked` ([Estado de cada fatia](#estado-de-cada-fatia)). |

Fora da sequência: `--check-ready <segundos>` mede a prontidão do daemon, `--powershell-check` confere o PowerShell e `--version` imprime a versão.

## Passos disponíveis

Só entra aqui o que existe no código. Fora das pastas privadas do primeiro uso, só gravam os comandos com `--consent`. `--installer-apply --consent` cria a pasta de instalação em `%LOCALAPPDATA%`, as `apply_folders` e as pastas de perfil de conta dentro dela e o diário `installer-apply.jsonl`, e, com `--package`, a pasta da versão e o ponteiro `current`, e, no Windows, os atalhos `.lnk` habilitados. `--update --consent` grava a pasta da nova versão em `versions/`, troca o ponteiro `current` e anexa a ativação ao diário. `--rollback-apply --consent` troca o ponteiro `current` e anexa a troca ao diário. `--uninstall-apply --consent` remove o que o diário registrou ([Desinstalação segura](#estado-de-cada-fatia)).

### Conferência do pacote

- Arquivo: módulo `verify` do lançador; chaves `package_max_file_bytes` e `package_max_total_bytes` na configuração do lançador, `package_source`/`package_channel`, `manifest_public_key_file` e `manifest_signature_suffix` em `defaults/installer.toml` e as chaves de lançamento em `defaults/release-keys.toml`.
- Chave confiável: `--public-key <file>` substitui as demais numa execução; sem ela, valem as chaves embutidas no lançador (`source = "embedded"`, padrão) ou o arquivo `manifest_public_key_file` (`source = "file"`), nunca as duas fontes juntas. Chave revogada (`revoked`) é recusada em qualquer fonte. Detalhes em [Assinatura do manifesto](../crates/launcher/README.md#assinatura-do-manifesto).
- O que muda: nada. Só lê a chave pública, o manifesto e sua assinatura, confere a [assinatura](../crates/launcher/README.md#assinatura-do-manifesto) e compara a pasta extraída com o manifesto.
- Nunca toca: arquivos fora da pasta conferida; recusa link, ponto de reanálise e caminho que saia dela. Regras e tetos em [Conferência do pacote](../crates/launcher/README.md#conferência-do-pacote).
- Limite atual: chamada pelo relatório de simulação (`--installer-plan --package`), pelo `--installer-apply --consent --package` e pelo `--update --package` (com `--consent` ou `--dry-run`), antes de tocar na pasta de instalação; não é chamada na inicialização. O [rascunho de versão](#rascunho-de-versão) assina o manifesto da release, e o build de CI só o assina se o segredo `MANIFEST_SIGNING_KEY` estiver definido. Sem `--public-key`, só passa um pacote assinado pelo par privado de uma chave de `trusted` ([chave publicada](release-verification.md#chave-pública-de-assinatura)).

### Layout de instalação

- Arquivo: `install_dir_relative` em `defaults/installer.toml` (padrão `ai-develop-setup`, relativo a `%LOCALAPPDATA%`; teste de formato em `installer_defaults_tests.rs`).
- O que muda: o parâmetro é validado e `--installer-apply --consent` cria a pasta de instalação configurada quando ela não existe. Com `--package`, o módulo `install` monta a pasta da versão e troca o ponteiro atômico ([Instalação do pacote](../crates/launcher/README.md#instalação-do-pacote)). A [desinstalação segura](../crates/launcher/README.md#layout-de-instalação-por-usuário-e-desinstalação) do layout é chamada por `--uninstall` e por `--uninstall-apply --consent` ([detalhes](../crates/launcher/README.md#aplicação-da-desinstalação)).

### Atalhos

- Arquivo: `create_start_menu_shortcut`, `create_desktop_shortcut` e `shortcut_name` em `defaults/installer.toml`; módulo `shortcuts` do lançador.
- O que muda: em simulação (`--installer-plan`), nada em disco; calcula como dado puro os atalhos `.lnk` do menu Iniciar e da área de trabalho (só o do menu Iniciar vem ligado) e a lista de remoção. No Windows, com `--installer-apply --consent` (quando `APPDATA` e `USERPROFILE` são absolutos), cria os atalhos `.lnk` habilitados apontando para `current\ads-launcher.exe` dentro da pasta de instalação e registra o recibo de cada um no diário.
- Nunca toca: arquivo já existente que o instalador não criou (inclusive cópia substituta com bytes idênticos) nem subpasta que seja link ou ponto de reanálise. A lista de remoção traz só o que o instalador registrou, e `--uninstall-apply --consent` remove o atalho por caminho literal conferido contra o recibo do diário (identidade, tamanho e SHA-256); arquivo trocado ou sem recibo fica no lugar e o item sai `blocked`. Registro que não seja um nome simples `.lnk` direto na pasta é rejeitado, e pasta relativa, unidade de rede, nome inválido ou alvo fora da pasta de instalação dão erro.

### Primeiro uso

- Arquivo: módulo `first_run` do lançador; `consent_before_creating_folders`, `first_run_tools`, `tool_status_timeout_ms` e `tool_status_max_output_bytes` em `defaults/installer.toml`; módulo `tool_status` do lançador.
- O que muda: em simulação, nada. Ao aplicar, cria só as pastas privadas que faltam. No `--installer-apply --consent`, cada nome de `first_run_tools` vira um passo `tool_status:<ferramenta>` do plano, executado depois das pastas: roda o comando de status da ferramenta (`claude auth status`, `codex login status`) num ambiente limpo (`ads-child-env`), com o tempo limite de `tool_status_timeout_ms` e a saída limitada a `tool_status_max_output_bytes`, e anexa ao diário o estado (`logged_in`, `not_logged_in` ou `no_status`) em `detail`. Sem status, o `detail` traz o motivo fixo: `no_status:not_found` (programa ausente), `no_status:timeout`, `no_status:exit_error` (código de saída inesperado), `no_status:unexpected_output` (saída ilegível ou maior que o limite) ou `no_status:unsupported` (ferramenta sem comando conhecido). Só os campos permitidos (logado, método, provedor, tipo de plano e pasta de configuração) são lidos; qualquer outro campo é descartado, e nem a saída bruta nem os campos lidos vão para o diário, só o estado. Na retomada, o passo registrado não se repete; a desinstalação o ignora, sem nada a remover.
- Prontidão do cofre: `vault_check` pergunta ao sistema que persistência a sessão do usuário atual aceita (`Ready`, `Unavailable` ou `PermissionDenied`). Não grava, não lê, não lista e não recebe entrada alguma; fora do Windows o resultado é `Unavailable`.
- Nunca toca: pasta que já existe nem o que há dentro dela; nunca abre credencial nem faz login ou logout. Detalhes em [Plano de primeiro uso](../crates/launcher/README.md#plano-de-primeiro-uso).

### Aplicação e retomada

- Arquivo: módulos `installer_apply`, `journal`, `shortcuts` e `powershell_check` do lançador; `install_dir_relative`, `apply_folders`, `profile_root`, `profile_accounts`, `apply_journal_file`, `create_start_menu_shortcut`, `create_desktop_shortcut`, `shortcut_name` e `file_organization_enabled` em `defaults/installer.toml`.
- O que muda: com `--installer-apply --consent`, cria a pasta de instalação, as `apply_folders` que faltam, a raiz dos perfis (`profile_root`) e uma pasta privada por espaço de conta de `profile_accounts` (passos `profile:<nome>`, só criadas: nunca abre nem lista o que há dentro de uma pasta de perfil nem de configuração de ferramenta), confere o PowerShell (abaixo), executa a consulta de status ([Primeiro uso](#primeiro-uso)) e, no Windows, cria os atalhos `.lnk` habilitados, anexando ao diário o resultado de cada passo executado ou pulado. Detalhes em [Aplicação do plano do instalador](../crates/launcher/README.md#aplicação-do-plano-do-instalador).
- Medição de prontidão: `ads_launcher::readiness_timing::probe` começa a contar ao ser chamada (no início do lançamento), consulta o estado do processo a cada `poll_ms` e para na primeira prontidão confirmada, na saída do processo ou ao fim do prazo. O relatório traz o resultado (`ready`, `timed_out` ou `exited`), o tempo decorrido e o número de consultas. Os parâmetros ficam em `defaults/readiness.toml`: `timeout_ms` (padrão 120000, prazo total) e `poll_ms` (padrão 100, intervalo entre consultas); os dois precisam ser positivos e chave desconhecida é recusada. Os testes usam relógio falso e estado sintético; o ensaio de PC limpo ainda não chama a medição.
- Prontidão do PowerShell: depois das pastas e antes da consulta de status das ferramentas, o passo `powershell_check` roda a [conferência](#fluxo-previsto) e grava no diário `done` com o `status` como detalhe (`ready`, `store_alias_only` ou `not_found`). Nunca falha a instalação: em `store_alias_only`, o relatório traz logo abaixo do passo uma linha `warning: powershell_check: ...` com a correção, e o código de saída continua 0. O `--dry-run` lista o passo sem rodar a conferência. Na retomada, o passo concluído sai como `already_done` sem conferir de novo; para conferir depois de corrigir, rode `ads-launcher --powershell-check`.
- Retomada: rodar de novo confere cada passo concluído; se a pasta continua lá e privada da conta, ou se o atalho continua lá como arquivo comum com a mesma identidade, tamanho e SHA-256 do recibo daquele destino, sai como `already_done` (com linha nova no diário só se o último resultado era uma falha ou outro destino), e senão o passo roda de novo (recriando item removido ou falhando se o item no disco mudou). Diário ilegível ou de outro plano é recusado antes de qualquer passo ([Retomada](../crates/launcher/README.md#retomada)).
- Pacote: com `--package <dir> [--manifest <file>]`, o pacote é conferido antes de qualquer passo; bloqueado, nada é gravado e o código de saída é diferente de zero. Íntegro, o passo `install_package` copia os arquivos do manifesto sem seguir link nem junção, confere a cópia e só então troca o ponteiro. Falha ou interrupção mantém a versão anterior; a montagem `versions/.<versão>.partial` de uma cópia recusada fica para inspeção e precisa sair antes de tentar a mesma versão de novo ([Instalação do pacote](../crates/launcher/README.md#instalação-do-pacote)).
- Nunca toca: o conteúdo de pasta que já existe nem arquivo no caminho do atalho que o instalador não tenha criado. Também nunca toca uma versão já publicada. Passo que pede backup (organização de arquivos) é pulado.

### Atualização de versão

- Arquivo: módulo `update_command` do lançador, que reaproveita a aplicação de pacotes e a troca de ponteiro do rollback.
- O que muda: `ads-launcher --update --consent --package <dir> [--manifest <file>] [--public-key <file>]` confere a assinatura Ed25519 do manifesto e o SHA-256 de cada arquivo antes de tocar na instalação. Exige uma versão atual que confira com seu recibo final e um `build` diferente dela. Instala a nova versão ao lado da anterior, troca o ponteiro `current` de forma atômica e registra a ativação no diário. Sem `--consent` recusa sem ler nada; com `--dry-run` faz as mesmas conferências, só lê o diário e imprime `update: would_run (<atual> -> <nova>)`.
- Recuperação: se a aplicação falhar antes da troca, o ponteiro continua na versão atual. Se a falha ocorrer depois da troca, o comando tenta restaurar a versão anterior e relata o resultado. As pastas das versões ficam disponíveis para inspeção. Veja [Atualização de versão](../crates/launcher/README.md#atualização-de-versão).

### Comando único de instalação

- Arquivo: módulo `install_command` do lançador; não tem chave própria.
- O que muda: `ads-launcher --install --package <dir> [--manifest <file>]` pede consentimento uma vez (pergunta `[y/N]` na entrada padrão; só `y` ou `yes` segue, e entrada fechada recusa), roda nesta ordem a aplicação do pacote conferido (`--installer-apply --consent --package`, que já inclui as pastas, a consulta de status das ferramentas e os atalhos), o plano de primeiro uso em simulação sobre as pastas do instalador e imprime um resumo. Só compõe passos existentes; não grava nada além do que eles gravam.
- Falha e retomada: para na primeira falha, imprime o motivo e sai com código diferente de zero, sem resumo. Rodar de novo, com o consentimento outra vez, retoma pelo [diário](../crates/launcher/README.md#diário-de-instalação). `--config` não vale neste comando.
- Nunca toca: o que os passos que ele chama não tocam.

### Comando único de desinstalação

- Arquivo: módulo `uninstall_command` do lançador; não tem chave própria.
- O que muda: `ads-launcher --uninstall` pede confirmação uma vez (`[y/N]` na entrada padrão; só `y` ou `yes` segue, e entrada fechada ou outra resposta sai com código diferente de zero sem remover nada), executa a [aplicação da desinstalação](../crates/launcher/README.md#aplicação-da-desinstalação) guiada pelo diário e imprime um resumo legível do que foi removido, preservado e bloqueado. Qualquer item `blocked` mantém o código de saída diferente de zero.
- Nunca toca: pastas de dados preservadas (`apply_folders`) nem arquivos ou pastas fora do diário.

### Rollback

- Arquivo: módulos `rollback`, `install` e `journal` do lançador.
- O que muda: `ads-launcher --rollback-apply --consent` troca só o ponteiro atômico `current` para a versão anterior registrada no diário, grava a troca no diário e imprime `rollback: done (<atual> -> <anterior>)`. `--rollback-apply --dry-run` lista a troca sem consentimento e sem gravar nada. Detalhes em [Rollback](../crates/launcher/README.md#rollback).
- Recusa, sem alterar nada: sem `--consent` nem `--dry-run`; sem instalação ou sem versão atual; sem versão anterior no diário (incluindo diário de uma instalação anterior a este registro); versão anterior sem pasta, sem recibo final ou com arquivo diferente do recibo.
- Retomada: se a execução parou depois de trocar o ponteiro e antes da linha do diário, rodar de novo só grava a linha (`already_done`), sem trocar outra vez.
- Nunca toca: nenhuma pasta de versão é criada, alterada nem removida.

### Relatório de simulação

- Arquivo: módulo `plan` do lançador; `dry_run`, `consent_before_creating_folders` e o `installer.toml` opcional da pasta de controle; com `--package`, também o módulo `verify` e as chaves `package_max_file_bytes` e `package_max_total_bytes`.
- O que muda: nada; imprime JSON e não cria nem altera arquivo.
- Nunca toca: o estado do usuário.

`ads-launcher --installer-plan` imprime em JSON o plano de simulação: lista ordenada de passos, cada um com `id`, `action`, `target`, `needs_backup` e `needs_consent`. Sem `--package`, o comando consulta a pasta de controle do lançador e o estado da pasta de instalação e das `apply_folders` (quando `LOCALAPPDATA` é válida), e o plano traz, nesta ordem, a criação das pastas que faltam da instalação (`install_dir_relative`, `apply_folders`, `profile_root` e as pastas de `profile_accounts`, ids `layout.folder.N`), os atalhos de `defaults/installer.toml` (`shortcut.N`; o `target` de cada passo é o caminho do arquivo `.lnk`, e o executável de destino, `current/ads-launcher.exe`, não aparece no relatório), a criação das pastas privadas que faltam no primeiro uso e a consulta de status das ferramentas configuradas; se a pasta de controle existir mas não for uma pasta privada utilizável (por exemplo, um arquivo no lugar), o plano traz um passo `blocked_folder` em vez dela. Layout e atalhos usam só os padrões embutidos (a sobreposição `installer.toml` troca apenas `dry_run`, `consent_before_creating_folders` e `first_run_tools`) e dependem de `LOCALAPPDATA`; os atalhos também de `APPDATA` e `USERPROFILE`. Variável ausente, vazia ou relativa deixa os passos dela de fora. O comando só confere o estado das pastas; não cria nada. As instruções entram quando seu módulo existir. Com o primeiro uso, cada nome de `first_run_tools` vira um passo `check_tool_status`, que só nomeia a ferramenta a consultar pelo status ([README](../crates/launcher/README.md#plano-de-primeiro-uso)). Nenhum passo atual substitui dado existente, então `needs_backup` é sempre falso. Chaves em `defaults/installer.toml`: `dry_run` (padrão `true`; com `false` o comando recusa, pois aplicar este plano ainda não existe; o `--installer-apply --consent` é um comando à parte, com plano próprio, que não lê `dry_run`, `consent_before_creating_folders` nem a sobreposição) e `consent_before_creating_folders` (padrão `false`; marca `needs_consent` nos passos de criação de pasta). Um arquivo opcional `installer.toml` na pasta de controle do lançador sobrepõe essas chaves em tempo de execução; chave ausente mantém o padrão, e sem o arquivo valem os padrões embutidos.

`ads-launcher --installer-plan --package <dir> [--manifest <file>] [--public-key <file>] [--config <file>]` confere antes uma pasta de pacote já extraída e põe o resultado no primeiro passo do relatório, com id `verify_package` e `target` igual ao caminho absoluto da pasta. O manifesto (`urn:ads:record:update-manifest:1`) fica fora da pasta; sem `--manifest`, é o arquivo vizinho `<dir>.update.json` (para `C:\pacotes\app`, `C:\pacotes\app.update.json`; com o zip extraído numa pasta `ads-<versão>`, é o `ads-<versão>.update.json` gravado por `tools/package/build_package.py build` com `--commit` e `--created-at`). Pacote íntegro gera `action` `verify_package`. Pasta inexistente, manifesto ausente, inválido ou maior que `package_max_file_bytes`, chave pública ou [assinatura](../crates/launcher/README.md#assinatura-do-manifesto) ausente, inválida ou que não confere, chave revogada ou nenhuma chave embutida, ou qualquer divergência da [conferência do pacote](../crates/launcher/README.md#conferência-do-pacote) gera `action` `blocked_package` com o motivo em `reason`, campo que só aparece nesse caso. Os demais passos continuam no relatório e o código de saída continua 0: quem automatizar a decisão deve ler `action`. A assinatura é conferida antes da pasta, sobre os bytes exatos do manifesto, então `verify_package` diz que a pasta bate com um manifesto assinado pela chave confiável. Nada é gravado, movido nem apagado. Por padrão, valem os tetos do lançador. Para sobrepor `package_max_file_bytes` e `package_max_total_bytes`, passe `--config <file>` depois de `--package <dir>`. O arquivo é uma sobreposição TOML de `defaults/launcher.toml`, com a mesma validação da configuração do lançador. Só os limites do verificador são aplicados ao plano. Um arquivo ilegível ou inválido encerra o comando com erro, sem emitir o relatório. O formato é diferente do manifesto de teste `ads-<versão>.manifest.json`, gerado pelo mesmo script, que este comando reprova como inválido se for passado em `--manifest`. `--package` sem valor, ou `--manifest` sem `--package`, mostra o uso e termina com erro.

## Estado de cada fatia

| Fatia | Estado |
|---|---|
| Pacote e manifesto assinado no CI | O workflow `package.yml` testa o empacotador com uma fixture e gera o artefato `package-windows` com o lançador, o daemon, o host de terminal e a casca desktop (Tauri, com a interface compilada embutida) em release. O artefato contém o ZIP, o manifesto com SHA-256 por arquivo e o manifesto de atualização com o commit e sua data em UTC. Antes de disponibilizá-lo, `verify` confere o ZIP, `verify-dir` confere a pasta extraída e `inventory` exige os quatro executáveis na raiz. O workflow roda manualmente e em PRs que alteram o empacotador, seus testes ou o próprio workflow. Se o segredo de repositório `MANIFEST_SIGNING_KEY` (chave privada Ed25519 em base64, uma linha) estiver definido, o job Windows assina cada manifesto de atualização com `build_package.py sign --manifest <arquivo> --private-key <arquivo>` e grava `<manifesto>.sig` ao lado dele, no mesmo artefato; sem o segredo (inclusive em PRs de forks), o passo é pulado com um aviso e o artefato sai sem assinatura. A chave vai para um arquivo temporário privado, removido ao fim, e nunca é argumento de comando nem aparece no log. O subcomando `sign` do empacotador está descrito em [assinatura local](#assinatura-local-do-manifesto). `tools/test_package_workflow.py` cobre o passo. O [rascunho de versão](#rascunho-de-versão) reaproveita esse build sem repassar segredos (o passo acima é pulado nele), assina o manifesto no job próprio com `UPDATE_SIGNING_KEY` e cria a release como rascunho; a publicação fica com o mantenedor. |
| Programa de instalação por usuário | Não existe, mas `--install --package` já executa o fluxo num só comando ([detalhes](#comando-único-de-instalação)). O lançador já oferece [instalação](#aplicação-e-retomada), [atualização verificada](#atualização-de-versão) e [rollback manual](#rollback). A consulta de saúde pós-troca ainda depende do contrato com o daemon da ADR 0015. No Windows, `--installer-apply --consent` cria os atalhos `.lnk` habilitados. Os parâmetros do instalador estão em `defaults/installer.toml`. |
| Desinstalação segura | `--uninstall` pede confirmação uma vez (`[y/N]`) e imprime o resumo legível ([detalhes](#comando-único-de-desinstalação)), chamando a mesma remoção de `--uninstall-apply --consent`, que apaga versões, ponteiro, diário e pasta de instalação só quando tudo foi registrado e preserva pastas de dados ([aplicação](../crates/launcher/README.md#aplicação-da-desinstalação)); a remoção de versões só funciona no Windows. Não há programa desinstalador separado. O módulo `shortcuts` deriva de `defaults/installer.toml` os atalhos do menu Iniciar e da área de trabalho, cria no Windows os habilitados em `--installer-apply --consent` registrando o recibo no diário e monta uma lista pura de remoção só com o que o instalador registrou; `--uninstall-apply` remove os atalhos registrados (só no Windows) por caminho literal conferido contra o recibo do diário, e só depois decide sobre a pasta de instalação. |
| Primeiro uso (pastas, cofre, detecção por status) | O plano de pastas privadas e de status das ferramentas existe no lançador ([README](../crates/launcher/README.md#plano-de-primeiro-uso)), com simulação e criação das pastas que faltam. O comando `ads-launcher --installer-apply --consent` cria a pasta de instalação, as pastas privadas de `apply_folders`, a raiz e as pastas dos perfis de conta e, no Windows, os atalhos `.lnk` configurados, sem backup, na ordem, parando na primeira falha e com diário de progresso e retomada ([README](../crates/launcher/README.md#aplicação-do-plano-do-instalador)). O mesmo comando executa o passo de status de cada ferramenta ([Primeiro uso](#primeiro-uso)). O módulo `vault_check` confere se o cofre do sistema responde, sem gravar nem ler segredo, e o resultado entra no plano de primeiro uso. Falta ligá-lo ao programa de instalação, ligar uma fonte real de status e criar o cofre; as pastas de perfil de conta já são criadas. |
| Organização de arquivos com plano, backup e autorização | Existem o portão de ações destrutivas e o executor de arquivos (`ads-adapter-fs`). Não há o fluxo de plano, backup e autorização por item sobre uma pasta escolhida. |
| Teste em PC limpo | O [roteiro do Sandbox](clean-pc-test.md) e o job Windows `clean-pc` usam a consulta de prontidão do lançador (`--check-ready`). O job também compila o lançador e roda `--installer-apply --consent` e `--uninstall-apply --consent` num perfil falso, conferindo o diário, as pastas de dados preservadas (com arquivos sintéticos intactos), o código de saída 1 por causa do atalho ainda não removível e que nada mudou fora do produto (`tools/clean_pc_e2e.py`) e ensaia instalar e atualizar com pacotes sintéticos pelo `--installer-apply --consent --package`, sem rede ([detalhes](clean-pc-test.md#ensaio-de-instalação-e-atualização-no-runner)). Os comandos de instalação e desinstalação do pacote continuam vazios: o ensaio completo, com remoção total, depende do pacote, do instalador e da remoção dos atalhos. |

## Assinatura local do manifesto

`tools/package/build_package.py` assina o manifesto de atualização (`ads-<versão>.update.json`) com Ed25519, em Python puro, sem dependência nova. A assinatura é gravada em `<manifesto><sufixo>` (`ads-<versão>.update.json.sig`): 64 bytes em base64 padrão, numa linha, sobre os bytes exatos do arquivo, o formato que o lançador confere ([assinatura do manifesto](../crates/launcher/README.md#assinatura-do-manifesto)).

| Parâmetro | Padrão | Uso |
|---|---|---|
| `build --private-key <arquivo>` | ausente: nada é assinado | Assina o manifesto de atualização na mesma execução; exige `--commit` e `--created-at`. |
| `sign --manifest <arquivo> --private-key <arquivo> [--suffix .sig]` | sufixo `.sig`, igual a `manifest_signature_suffix` de `defaults/installer.toml` | Assina um manifesto já gerado. |
| `verify-sig --manifest <arquivo> --public-key <arquivo> [--suffix .sig]` | sufixo `.sig` | Confere a assinatura pela mesma regra estrita do lançador (`S` fora da faixa e pontos de ordem pequena são recusados). Sai com código 1 se não conferir. |
| `public-key --private-key <arquivo>` | | Imprime a chave pública correspondente (a chave a passar ao lançador em `--public-key`). |

A chave privada é a semente de 32 bytes em base64 padrão, numa linha, lida só do caminho dado no parâmetro. Guarde o arquivo fora do repositório; a ferramenta nunca imprime a chave nem a cita em mensagem de erro. Exemplo:

```
python3 tools/package/build_package.py public-key --private-key /seguro/update.key > update-signing.pub
python3 tools/package/build_package.py sign --manifest out/ads-0.1.0.update.json --private-key /seguro/update.key
python3 tools/package/build_package.py verify-sig --manifest out/ads-0.1.0.update.json --public-key update-signing.pub
```

Limite: Python puro leva alguns décimos de segundo por assinatura e não é de tempo constante; use-o só em máquina de build confiável.

## Rascunho de versão

O workflow `release-draft.yml` roda só por disparo manual na `develop`, com a tag da versão (`v0.1.0`, `v0.1.0-rc.1`). Ele nunca publica: cria a release como rascunho, e quem publica é o mantenedor, na interface do GitHub.

1. **Plano.** `python3 tools/release.py draft --tag <tag>` confere a tag e calcula a versão (a tag sem o prefixo) e os nomes dos ativos. Recusa tag do canal de pré-lançamento (`v0.1.0-dev.AAAAMMDD.N`), que já tem release publicada, tag com metadados (`+`), tag que o Git não cria (termina em `.lock`) e nome de ativo reservado no Windows (`CON`, `NUL`, `COM1`). O sufixo da assinatura vem do `defaults/installer.toml` do commit escolhido, o mesmo que o lançador compilado nele usa. Se a tag já existe, ela tem de ser leve e apontar para um commit da `develop`, e o pacote sai desse commit; senão, sai do commit do disparo, e a tag nasce nele quando o rascunho for publicado.
2. **Chave.** O job `preflight` confere, sem ler o valor, que o segredo `UPDATE_SIGNING_KEY` existe no ambiente `update-signing`; sem ele, para antes do build.
3. **Pacote.** O job `build` chama o `package.yml` com o commit e a versão do plano (os testes do empacotador também rodam nesse commit) e gera o artefato `package-windows`, com as mesmas conferências do build de CI.
4. **Assinatura.** O job `sign`, sem checkout e sem código do repositório, copia o zip e o manifesto de atualização para os nomes do plano, assina com `openssl` os bytes exatos do manifesto (Ed25519, 64 bytes em base64 numa linha, o formato da [assinatura do manifesto](../crates/launcher/README.md#assinatura-do-manifesto)), confere antes que o manifesto de atualização é do commit do plano e descreve o zip e cada arquivo dele, confere a assinatura gravada com a chave pública derivada e põe no resumo da execução a chave pública em base64, o SHA-256 dela e o de cada ativo. Chave ausente, que não é Ed25519 em PEM ou pacote incompleto encerram sem assinar. Os três ativos ficam no artefato `release-assets`.
5. **Rascunho.** O job `draft`, o único com escrita no repositório e também sem código do repositório, recusa a tag que já tem release (publicada ou rascunho) e a tag que aponta para outro commit, cria o rascunho com `--draft` e confere na listagem que a release é rascunho e tem exatamente os três ativos, com os tamanhos enviados, e relê a tag no fim: se ela mudou de commit, ou se a tag não existe e o rascunho não aponta para o commit do pacote, o job falha.

| Chave de `defaults/release.toml` | Padrão | Uso |
|---|---|---|
| `draft_mode` | `create` | `create` cria o rascunho; `dry-run` monta e assina igual, mas só deixa os ativos no artefato da execução. Não há valor que publique. |
| `draft_asset_stem` | `ads-{version}` | Nome dos ativos sem extensão, sem terminar em ponto (o Windows o descartaria do nome da pasta de extração): `<nome>.zip`, `<nome>.update.json` e `<nome>.update.json` mais o `manifest_signature_suffix` de `defaults/installer.toml`. |

`wait_attempts` e `wait_interval_seconds`, do mesmo arquivo, limitam a espera até o rascunho aparecer na listagem.

Preparação, feita uma vez pelo mantenedor: gerar a chave Ed25519 fora do repositório (`openssl genpkey -algorithm ed25519`), criar o ambiente `update-signing` liberado só para a `develop` e guardar nele o PEM como segredo `UPDATE_SIGNING_KEY`. Os jobs `preflight` e `sign` usam esse ambiente; se ele exigir aprovação, cada execução pede duas. Antes de publicar, compare a chave pública do resumo com a publicada no repositório. Para refazer um rascunho, apague o anterior na interface do GitHub e dispare de novo.

## Teste em PC limpo

A ADR prevê dois caminhos para provar que o fluxo funciona sem depender da máquina do mantenedor:

- O job Windows `clean-pc` testa o script de conferência `tools/clean_pc_check.py`, e não o verificador de pacote do lançador. Ele também aplica e desfaz o plano do instalador sem pacote (`tools/clean_pc_e2e.py`); com o atalho registrado, a desinstalação preserva as pastas de dados e recusa a pasta de instalação, e o job confere exatamente esse resultado. As etapas de instalação, prontidão e remoção dependem dos comandos de instalação e desinstalação da versão. O ensaio de atualização com pacotes sintéticos roda no job; a atualização iniciada pelo produto ainda está pendente.
- O roteiro de Windows Sandbox descreve a chamada de prontidão, os códigos de saída e a conferência da remoção no ambiente descartável.

### Plano de validação: atualização que falha e volta à versão saudável

Este plano vale para o runner limpo; os cenários 1 e 2 já rodam com fixtures em `crates/launcher/tests/installer_apply.rs`, e o 3 depende do pacote real.

Pré-requisitos:

- Windows limpo (Sandbox ou runner descartável), sem instalação anterior, com `LOCALAPPDATA` absoluta.
- Dois pacotes extraídos com `build` diferentes e manifestos de atualização assinados pela mesma chave confiável (nos testes, fixtures de poucos bytes assinadas com uma chave de teste passada em `--public-key`).
- Arquivos sintéticos nas pastas de dados `private` e `profiles` da instalação, criados depois da primeira instalação e conferidos também depois da volta automática do cenário 3. Nunca dado real de pessoa.
- Para a prontidão (cenário 3), o pacote completo com o daemon e a casca, e `--check-ready <segundos>` com prazo positivo.

Asserções observáveis, conferidas depois de cada cenário:

| Aspecto | Asserção |
|---|---|
| Versão | `current` contém o `build` anterior; `versions/<anterior>/bin/daemon` tem os mesmos bytes de antes; `--rollback-apply --dry-run` e a mensagem de erro citam o mesmo `build`. |
| Prontidão | Com a versão anterior ativa, o executável instalado que `current` seleciona, por caminho absoluto (`%LOCALAPPDATA%\ai-develop-setup\versions\<anterior>\ads-launcher.exe`, nunca um `ads-launcher` do `PATH` nem do pacote), roda com `--check-ready <segundos>` e sai com 0 dentro do prazo (cenário 3). Antes, confira que `current` contém o `build` anterior e que esse arquivo existe. |
| Estado do usuário | Os arquivos de `private` e `profiles` continuam com os mesmos bytes; nenhuma pasta de versão é criada, alterada nem removida pela volta. |
| Diário | O diário só ganha linhas no fim, e as linhas do histórico inicial ficam intactas. O histórico efetivo de `install_package` (ativações concluídas, sem repetir a anterior, e a falha do mesmo detalhe cancela a conclusão) é o conferido em cada cenário: 1: `[anterior]`; 2: `[anterior, nova]` depois da atualização e `[anterior, nova, anterior]` depois da volta; 3: `[anterior, intermediária]`, como antes da tentativa. |

Cenários:

1. **Falha antes da troca** (fixture). Uma pasta `versions/<nova>` solta impede a instalação da nova versão. `--update --consent` sai com erro e a mensagem termina com `current version kept at <anterior>`. Teste: `a_failed_update_keeps_the_previous_healthy_version_and_user_state`.
2. **Volta manual depois de uma atualização concluída** (fixture). `--update --consent` ativa a nova versão; `--rollback-apply --dry-run` imprime `rollback: would_run (<nova> -> <anterior>)` sem alterar nada; `--rollback-apply --consent` volta o ponteiro, com as duas versões intactas. Teste: `a_rollback_after_an_update_restores_the_previous_version_and_keeps_user_state`.
3. **Falha depois da troca** (fixture em processo, prontidão no runner). Com a gravação do diário falhando depois da troca, o comando restaura o ponteiro e termina com `rolled back to <anterior>`; o teste de unidade `rolls_back_the_pointer_when_recording_the_activation_fails` cobre isso, pois a falha só se injeta em processo. No runner limpo, a conferência de prontidão da versão anterior, pelo executável absoluto que `current` seleciona, ainda não está automatizada; ela depende do pacote real e do contrato de saúde pós-troca com o daemon (ADR 0015).

## O que falta

- Publicar a primeira versão a partir do rascunho assinado.
- Programa de instalação por usuário e desinstalação segura.
- Ligar o plano de primeiro uso ao instalador, com o cofre e uma fonte real de status para cada ferramenta.
- Fluxo de organização de arquivos com plano, backup e autorização por item.
- Ensaio completo com o programa de instalação e a atualização iniciada pelo produto no runner limpo.

Medição prevista: taxa de sucesso do job de instalação limpa e tempo até o primeiro daemon saudável. Condição de reversão: se o instalador por usuário não conseguir iniciar o lançador sem administrador, a ADR é revista para um instalador de máquina com elevação explícita.
