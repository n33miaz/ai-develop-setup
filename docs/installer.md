# Instalador v0.1.0

Este documento descreve o fluxo de instalação num PC novo definido pela [ADR 0029](adr/0029-installer-v0-1-0.md) e diz, fatia por fatia, o que já existe e o que falta. A ADR ainda é uma proposta que aguarda aceite do mantenedor: o que está em "Fluxo previsto" é o plano, não comportamento disponível. Hoje não há pacote instalável, programa de instalação nem desinstalador.

## Escopo

Windows 10/11 x64, instalação por usuário, sem administrador. Ficam para depois: macOS e Linux, assinatura de código do instalador, relé e PWA remotos, atualização automática iniciada pelo instalador, instalação para todos os usuários e outras ferramentas de IA além das já adaptadas. Sem certificado de código, o Windows pode avisar sobre o instalador; o manifesto assinado protege o conteúdo, não esse aviso.

## Fluxo previsto

1. **Baixar e conferir.** O instalador baixa o pacote gerado pelo CI e confere o manifesto assinado e o SHA-256 de cada arquivo ([ADR 0015](adr/0015-ci-built-artifact-with-verified-self-update.md)). Sem conferência, não instala.
2. **Instalar.** Descompacta em `%LOCALAPPDATA%`, na pasta da versão, grava o ponteiro de versão atual de forma atômica, cria o atalho no menu Iniciar e inicia o lançador. Se a instalação for interrompida, a versão anterior e o ponteiro atômico permitem voltar.
3. **Primeiro uso.** Cria a pasta privada do produto, o cofre do sistema ([ADR 0026](adr/0026-operating-system-vault.md)) e as pastas de perfil de conta ([ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md)). Detecta as ferramentas de IA instaladas só pelo comando de status delas; nunca abre credencial e nunca faz login nem logout.
4. **Desinstalar.** Remove só as pastas do produto e o atalho criado por ele, por caminho literal conferido. Não toca nas pastas das ferramentas de IA nem nos arquivos do usuário.
5. **Organização de arquivos.** O dono escolhe uma pasta; o produto faz o backup, gera um plano (dry-run) com cada movimento, pede autorização item a item pelo portão de ações destrutivas e confere de novo depois de executar (R6). Nada fora da pasta escolhida; nada apagado, só movido.

Os parâmetros de origem do pacote, pasta de instalação, atalhos e organização de arquivos estão em [`defaults/installer.toml`](../defaults/installer.toml).

Cada passo que já existe na develop está descrito em [Passos disponíveis](#passos-disponíveis), com o arquivo de parâmetros, o que muda e o que nunca é tocado.

## Passos disponíveis

Só entra aqui o que existe no código. Fora das pastas privadas do primeiro uso, só `--installer-apply --consent` grava: cria a pasta de instalação em `%LOCALAPPDATA%`, as `apply_folders` dentro dela, o diário `installer-apply.jsonl` e, no Windows, os atalhos `.lnk` habilitados.

### Conferência do pacote

- Arquivo: módulo `verify` do lançador; chaves `package_max_file_bytes` e `package_max_total_bytes` na configuração do lançador e `package_source`/`package_channel` em `defaults/installer.toml`.
- O que muda: nada. Só lê a pasta extraída e a compara com o manifesto.
- Nunca toca: arquivos fora da pasta conferida; recusa link, ponto de reanálise e caminho que saia dela. Regras e tetos em [Conferência do pacote](../crates/launcher/README.md#conferência-do-pacote).
- Limite atual: só o relatório de simulação a chama (`--installer-plan --package`); não é chamada pelo `--installer-apply`, na troca de versão nem na inicialização, e a assinatura do manifesto não é conferida.

### Layout de instalação

- Arquivo: `install_dir_relative` em `defaults/installer.toml` (padrão `ai-develop-setup`, relativo a `%LOCALAPPDATA%`; teste de formato em `installer_defaults_tests.rs`).
- O que muda: o parâmetro é validado e `--installer-apply --consent` cria a pasta de instalação configurada quando ela não existe. O módulo `install` tem a pasta por versão, o ponteiro atômico e a [desinstalação segura](../crates/launcher/README.md#layout-de-instalação-por-usuário-e-desinstalação), mas nenhum comando o chama (só os testes).

### Atalhos

- Arquivo: `create_start_menu_shortcut`, `create_desktop_shortcut` e `shortcut_name` em `defaults/installer.toml`; módulo `shortcuts` do lançador.
- O que muda: em simulação (`--installer-plan`), nada em disco; calcula como dado puro os atalhos `.lnk` do menu Iniciar e da área de trabalho (só o do menu Iniciar vem ligado) e a lista de remoção. No Windows, com `--installer-apply --consent` (quando `APPDATA` e `USERPROFILE` são absolutos), cria os atalhos `.lnk` habilitados apontando para `current\ads-launcher.exe` dentro da pasta de instalação e registra o recibo de cada um no diário.
- Nunca toca: arquivo já existente que o instalador não criou (inclusive cópia substituta com bytes idênticos) nem subpasta que seja link ou ponto de reanálise. A lista de remoção traz só o que o instalador registrou, mas a remoção de atalhos ainda não está ligada a comando de desinstalação. Registro que não seja um nome simples `.lnk` direto na pasta é rejeitado, e pasta relativa, unidade de rede, nome inválido ou alvo fora da pasta de instalação dão erro.

### Primeiro uso

- Arquivo: módulo `first_run` do lançador; `consent_before_creating_folders` e `first_run_tools` em `defaults/installer.toml`.
- O que muda: em simulação, nada. Ao aplicar, cria só as pastas privadas que faltam.
- Nunca toca: pasta que já existe nem o que há dentro dela; nunca abre credencial nem faz login ou logout. Detalhes em [Plano de primeiro uso](../crates/launcher/README.md#plano-de-primeiro-uso).

### Aplicação e retomada

- Arquivo: módulos `installer_apply`, `journal` e `shortcuts` do lançador; `install_dir_relative`, `apply_folders`, `apply_journal_file`, `create_start_menu_shortcut`, `create_desktop_shortcut`, `shortcut_name` e `file_organization_enabled` em `defaults/installer.toml`.
- O que muda: com `--installer-apply --consent`, cria a pasta de instalação, as `apply_folders` que faltam e, no Windows, os atalhos `.lnk` habilitados, anexando ao diário o resultado de cada passo executado ou pulado. Detalhes em [Aplicação do plano do instalador](../crates/launcher/README.md#aplicação-do-plano-do-instalador).
- Retomada: rodar de novo confere cada passo concluído; se a pasta continua lá e privada da conta, ou se o atalho continua lá como arquivo comum com a mesma identidade, tamanho e SHA-256 do recibo, sai como `already_done` sem linha nova no diário, e senão o passo roda de novo (recriando item removido ou falhando se o item no disco mudou). Diário ilegível ou de outro plano é recusado antes de qualquer passo ([Retomada](../crates/launcher/README.md#retomada)).
- Nunca toca: o conteúdo de pasta que já existe nem arquivo no caminho do atalho que o instalador não tenha criado. Passo que pede backup (organização de arquivos) é pulado.

### Relatório de simulação

- Arquivo: módulo `plan` do lançador; `dry_run`, `consent_before_creating_folders` e o `installer.toml` opcional da pasta de controle; com `--package`, também o módulo `verify` e as chaves `package_max_file_bytes` e `package_max_total_bytes`.
- O que muda: nada; imprime JSON e não cria nem altera arquivo.
- Nunca toca: o estado do usuário.

`ads-launcher --installer-plan` imprime em JSON o plano de simulação: lista ordenada de passos, cada um com `id`, `action`, `target`, `needs_backup` e `needs_consent`. Sem `--package`, o comando consulta a pasta de controle do lançador e o estado da pasta de instalação e das `apply_folders` (quando `LOCALAPPDATA` é válida), e o plano traz, nesta ordem, a criação das pastas que faltam da instalação (`install_dir_relative` e `apply_folders`, ids `layout.folder.N`), os atalhos de `defaults/installer.toml` (`shortcut.N`; o `target` de cada passo é o caminho do arquivo `.lnk`, e o executável de destino, `current/ads-launcher.exe`, não aparece no relatório), a criação das pastas privadas que faltam no primeiro uso e a consulta de status das ferramentas configuradas; se a pasta de controle existir mas não for uma pasta privada utilizável (por exemplo, um arquivo no lugar), o plano traz um passo `blocked_folder` em vez dela. Layout e atalhos usam só os padrões embutidos (a sobreposição `installer.toml` troca apenas `dry_run`, `consent_before_creating_folders` e `first_run_tools`) e dependem de `LOCALAPPDATA`; os atalhos também de `APPDATA` e `USERPROFILE`. Variável ausente, vazia ou relativa deixa os passos dela de fora. O comando só confere o estado das pastas; não cria nada. As instruções entram quando seu módulo existir. Com o primeiro uso, cada nome de `first_run_tools` vira um passo `check_tool_status`, que só nomeia a ferramenta a consultar pelo status ([README](../crates/launcher/README.md#plano-de-primeiro-uso)). Nenhum passo atual substitui dado existente, então `needs_backup` é sempre falso. Chaves em `defaults/installer.toml`: `dry_run` (padrão `true`; com `false` o comando recusa, pois aplicar este plano ainda não existe; o `--installer-apply --consent` é um comando à parte, com plano próprio, que não lê `dry_run`, `consent_before_creating_folders` nem a sobreposição) e `consent_before_creating_folders` (padrão `false`; marca `needs_consent` nos passos de criação de pasta). Um arquivo opcional `installer.toml` na pasta de controle do lançador sobrepõe essas chaves em tempo de execução; chave ausente mantém o padrão, e sem o arquivo valem os padrões embutidos.

`ads-launcher --installer-plan --package <dir> [--manifest <file>]` confere antes uma pasta de pacote já extraída e põe o resultado no primeiro passo do relatório, com id `verify_package` e `target` igual ao caminho absoluto da pasta. O manifesto (`urn:ads:record:update-manifest:1`) fica fora da pasta; sem `--manifest`, é o arquivo vizinho `<dir>.update.json` (para `C:\pacotes\app`, `C:\pacotes\app.update.json`; com o zip extraído numa pasta `ads-<versão>`, é o `ads-<versão>.update.json` gravado por `tools/package/build_package.py build` com `--commit` e `--created-at`). Pacote íntegro gera `action` `verify_package`. Pasta inexistente, manifesto ausente, inválido ou maior que `package_max_file_bytes`, ou qualquer divergência da [conferência do pacote](../crates/launcher/README.md#conferência-do-pacote) gera `action` `blocked_package` com o motivo em `reason`, campo que só aparece nesse caso. Os demais passos continuam no relatório e o código de saída continua 0: quem automatizar a decisão deve ler `action`. A assinatura do manifesto não é conferida, então `verify_package` diz que a pasta bate com o manifesto informado, não que o pacote é confiável. Nada é gravado, movido nem apagado. Valem os tetos padrão do lançador (o comando não aceita `--config`). O formato é diferente do manifesto de teste `ads-<versão>.manifest.json`, gerado pelo mesmo script, que este comando reprova como inválido se for passado em `--manifest`. `--package` sem valor, ou `--manifest` sem `--package`, mostra o uso e termina com erro.

## Estado de cada fatia

| Fatia | Estado |
|---|---|
| Pacote e manifesto assinado no CI | O workflow `package.yml` gera um pacote de teste a partir de uma pasta de fixture, com manifesto com SHA-256 por arquivo, e confere o zip e a pasta extraída contra ele com os comandos `verify` e `verify-dir` de `tools/package/build_package.py` (recusam arquivo alterado, truncado, faltando, sobrando, link simbólico e caminho fora da pasta). O comando `inventory` do mesmo script confere que o manifesto lista o lançador, o daemon, o host e a casca na raiz, mas o workflow ainda não o executa. O esquema do manifesto está em `contracts/`. A assinatura do manifesto, o pacote com os binários reais e a publicação ainda faltam. |
| Programa de instalação por usuário | Não existe. O lançador (`ads-launcher`) supervisiona daemon, host e casca e já tem o verificador de pacote contra o manifesto (SHA-256, arquivos faltando ou sobrando, caminhos inseguros), chamado só por `--installer-plan --package`, e não pelo `--installer-apply`, na troca de versão nem na inicialização. O módulo `install` já tem a pasta por versão e o ponteiro atômico, mas nenhum comando o chama; a troca de versão na atualização e o rollback dependem da entrega de atualização da ADR 0015. Os parâmetros do instalador existem em `defaults/installer.toml`, com testes no lançador. O `--installer-apply` registra os passos no [diário de instalação](../crates/launcher/README.md#diário-de-instalação) e [retoma](#aplicação-e-retomada) por ele. |
| Desinstalação segura | Não há desinstalador nem comando. O módulo `install` já tem o dry-run e a [remoção](../crates/launcher/README.md#layout-de-instalação-por-usuário-e-desinstalação) do layout por versão, chamados só pelos testes. O módulo `shortcuts` deriva de `defaults/installer.toml` os atalhos do menu Iniciar e da área de trabalho, cria no Windows os habilitados em `--installer-apply --consent` registrando o recibo no diário e monta uma lista pura de remoção só com o que o instalador registrou; ainda não há comando que remova os atalhos. |
| Primeiro uso (pastas, cofre, detecção por status) | O plano de pastas privadas e de status das ferramentas existe no lançador ([README](../crates/launcher/README.md#plano-de-primeiro-uso)), com simulação e criação das pastas que faltam. O comando `ads-launcher --installer-apply --consent` cria a pasta de instalação, as pastas privadas de `apply_folders` e, no Windows, os atalhos `.lnk` configurados, sem backup, na ordem, parando na primeira falha e com diário de progresso e retomada ([README](../crates/launcher/README.md#aplicação-do-plano-do-instalador)). Falta ligá-lo ao programa de instalação, executar a consulta de status de cada ferramenta e criar o cofre. |
| Organização de arquivos com plano, backup e autorização | Existem o portão de ações destrutivas e o executor de arquivos (`ads-adapter-fs`). Não há o fluxo de plano, backup e autorização por item sobre uma pasta escolhida. |
| Teste em PC limpo | O [roteiro do Sandbox](clean-pc-test.md) e o job Windows `clean-pc` usam a consulta de prontidão do lançador (`--check-ready`). Os comandos de instalação e desinstalação do job estão vazios, então hoje só o script de conferência é testado. O ensaio completo depende do pacote, do instalador e do desinstalador. |

## Teste em PC limpo

A ADR prevê dois caminhos para provar que o fluxo funciona sem depender da máquina do mantenedor:

- O job Windows `clean-pc` testa o script de conferência `tools/clean_pc_check.py`, e não o verificador de pacote do lançador. As etapas de instalação, prontidão e remoção dependem dos comandos de instalação e desinstalação da versão. A etapa de atualização ainda está pendente.
- O roteiro de Windows Sandbox descreve a chamada de prontidão, os códigos de saída e a conferência da remoção no ambiente descartável.

## O que falta

- Pacote e manifesto assinado gerados pelo CI.
- Programa de instalação por usuário e desinstalação segura.
- Ligar o plano de primeiro uso ao instalador, com o cofre, os perfis de conta e as fontes de status de cada ferramenta.
- Fluxo de organização de arquivos com plano, backup e autorização por item.
- Ensaio completo com atualização no runner limpo e aceite da ADR 0029 pelo mantenedor.

Medição prevista: taxa de sucesso do job de instalação limpa e tempo até o primeiro daemon saudável. Condição de reversão: se o instalador por usuário não conseguir iniciar o lançador sem administrador, a ADR é revista para um instalador de máquina com elevação explícita.
