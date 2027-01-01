# ads-launcher

Supervisor dos processos locais de uma instalação.

O [roteiro de instalação limpa](../../docs/clean-pc-test.md#iniciar-e-consultar-a-saúde-do-daemon) descreve a partida de teste com `--check-ready`, o prazo e os códigos de saída.

Execute `ads-launcher [--config <arquivo>]` com os binários do daemon e do host
ao lado do lançador. Os programas e `control_dir` relativos partem da pasta
do executável, exceto [numa instalação](#partida-de-uma-instalação). Com `--config`, só os caminhos `daemon_config` e
`ptyhost_config` relativos partem da pasta do TOML.
O arquivo sobrepõe as chaves de [`defaults/launcher.toml`](../../defaults/launcher.toml).
Use uma pasta de controle exclusiva da instalação. Se ela não existe, o lançador
a cria acessível só pela conta atual: no Windows, com uma lista de acesso protegida
de uma entrada só, a do usuário, herdada pelos arquivos de dentro; no Unix, com modo
0700. Os arquivos de trava e de estado nascem com a mesma restrição, posta na criação
(lista protegida do usuário no Windows, modo 0600 no Unix), sem depender da herança.
Uma pasta ou trava já existente é recusada, com erro e sem iniciar nada, se o dono
não for a conta atual ou se outra conta tiver qualquer acesso a ela. No Windows, só o
sistema local e o grupo Administradores, que já podem assumir qualquer arquivo da
máquina, são tolerados além do usuário. Para corrigir, apague a pasta ou a trava para
o lançador recriá-la, ou restrinja-a à sua conta.
Numa sessão que dá aos arquivos novos outro dono que não a conta atual (no Windows, a
sessão elevada, cujo dono padrão é o grupo Administradores), o lançador sai com erro antes
de criar a pasta e de iniciar qualquer processo: abra-o de novo numa sessão comum.
A pasta é aberta uma vez e conferida nesse identificador aberto; trava, estado e
sinais são abertos, movidos e apagados relativos a ele, nunca pelo caminho de novo,
e sem seguir link nem ponto de reanálise. Assim, trocar a pasta ou um ancestral por
outra depois da conferência não redireciona nada. No Windows, enquanto o lançador
roda, a pasta e as pastas acima dela também não podem ser renomeadas.
Uma trava de sistema operacional limita a execução a um lançador por pasta de
controle e fica ativa enquanto ele roda.
Os arquivos de trava são reutilizados após a saída. O daemon supervisionado
mantém sua própria trava (`daemon.lock`) na mesma pasta. Ao iniciar, o lançador
cria essa trava privada quando falta e recusa a partida se a existente for de
outra conta ou der acesso a ela, já que outra conta poderia segurá-la e impedir
todo daemon da instalação de iniciar. O daemon cria a trava só para o usuário (no
Unix, modo `0600`). No Unix, uma trava deixada por uma versão anterior do
daemon tem modo `0644` e é recusada: apague `daemon.lock` com o daemon parado e
inicie o lançador de novo. Ao sair pelo sinal
`stop`, o lançador encerra o daemon. Na saída do supervisor que passa pela
limpeza de processos, ele também tenta encerrá-lo. Se o lançador
for encerrado à força, o daemon pode continuar vivo, mas outro daemon da mesma
instalação receberá uma recusa até o primeiro sair. Para recuperar a supervisão,
encerre o daemon anterior e peça um reinício pelo sinal `restart`.

O lançador inicia o host destacado e o daemon. No Windows, coloque também
`ads-shell.exe` ao lado do lançador. O modo desktop liga a saída de inicialização
do daemon diretamente à entrada padrão da casca por um pipe anônimo. O Rust
da casca autentica a conexão e encaminha mensagens à janela por IPC. Se a casca
sair pela bandeja ou falhar, o daemon e o host continuam sob supervisão e o
lançador não a reabre sozinho. Use o sinal `restart` para abrir outra janela com
a nova credencial.

O lançador fecha a casca que abriu no sinal `stop`, em Ctrl+C ou Ctrl+Break no
console do Windows, quando desiste do daemon depois de `crash_window_limit`
falhas, ao substituí-la e ao sair do escopo do supervisor. No Windows, um pipe
anônimo por instância entrega o byte `Q` à casca, que encerra sua própria aplicação.
A variável `ADS_SHELL_CLOSE_PIPE` indica à casca que o identificador de erro padrão
é a ponta de leitura desse pipe. No Unix, o pedido usa `SIGTERM`. Se a entrega
falhar, o lançador registra o erro e segue para o término forçado. Durante o laço
do supervisor, o erro também aparece em `last_error`. Se a casca ainda estiver
viva após `shell_close_timeout_ms`, o lançador força o término pelo handle do
filho no Windows. Se o sistema encerrar o lançador sem executar a limpeza do
supervisor, a janela pode continuar aberta.

Para usar o navegador, configure `shell_autostart = false` e reinicie a instalação.
Nesse modo a URL autenticada volta a aparecer na saída padrão do daemon.

| Chave | Padrão | Uso |
|---|---|---|
| `shell_program` | `ads-shell.exe` no Windows | Caminho absoluto ou relativo ao lançador. |
| `shell_autostart` | `true` no Windows | Abre a janela ao iniciar o daemon. Em outros sistemas, vale o modo navegador. |
| `shell_width`, `shell_height` | 960, 640 | Tamanho inicial em pixels lógicos, de 1 a 65535. |
| `shell_start_minimized` | `false` | Minimiza a janela na abertura. |
| `shell_close_timeout_ms` | 3000 | Prazo entre o pedido de fechamento da janela e o término forçado. `0` força o término na hora. |

Altere as chaves no TOML passado por `--config` e reinicie o lançador.
As opções `daemon_config`
e `ptyhost_config` passam `--config` ao processo correspondente. O arquivo do
host também é passado ao daemon via `--host-config`, para que ambos usem o
mesmo canal. `child_env_allow` define quais variáveis os filhos herdam do
lançador, com o padrão em `defaults/launcher.toml` e as proibições de
`defaults/harnesses.toml`. Variáveis `WEBVIEW2_*` ficam fora do ambiente da casca. Para uma variável herdada chegar a uma ferramenta
iniciada pelo daemon, inclua seu nome nas duas listas, `child_env_allow` e
`[env] allow`. As atribuições de `[env.set]` são definidas pelo daemon.

Crie o arquivo vazio `restart` na pasta de controle para reiniciar o daemon e
zerar seu contador de falhas na janela móvel. Crie `stop` para encerrar o daemon,
a janela da casca e o lançador. Um arquivo de sinal cujo dono não é a conta atual, ou que no
Windows dá acesso a outra conta, fica no lugar, é ignorado e aparece em `last_error`.
O sinal apagado é o mesmo arquivo conferido. Na partida, o lançador descarta um
`stop` cuja data mais recente de criação ou alteração é mais de 2 segundos anterior
ao início da execução (a folga cobre relógios de arquivo menos precisos); esse
descarte aparece em `stop_pending_at_startup`. Com o lançador já rodando, todo `stop`
que aparecer é honrado, qualquer que seja a data, inclusive depois de o relógio voltar
ou de um arquivo antigo ser movido para a pasta. A exceção é um `stop` que não pôde
ser conferido ou removido na partida: até ele sair da pasta, a regra da data continua
valendo; se for antigo, é descartado quando a remoção volta a funcionar, e o descarte
aparece em `last_error` e fica marcado em `stop_pending_at_startup`, que um erro
seguinte não apaga.
Um pedido criado enquanto o lançador está abrindo vale mesmo antes da primeira
publicação. Para identificar o estado atual, compare `launcher_pid` com o PID
do processo que você iniciou e confira se `stopped` é `false`.
Se um `stop` estiver bloqueado, a falha aparece em `last_error`. O lançador
tenta remover o arquivo novamente durante a execução e a interrupção de console
pode encerrar mesmo com o arquivo bloqueado. A parada prevalece sobre `restart`.
O lançador também procura pedidos pendentes ao encerrar por interrupção de console.
O host
permanece em execução com as sessões existentes. Enquanto supervisionado, ele
só é reiniciado após sair. Reassumir a supervisão de um host que ficou ativo
depois de `stop` ainda está pendente. Para retomar a supervisão em uma nova
execução do lançador, encerre o host anterior depois de fechar suas sessões.
Se o host anterior continuar ativo, ele mantém a exclusividade do canal e o
novo processo do host acaba desistindo após atingir o limite de tentativas.
Para voltar a tentar após a desistência do host, reinicie o lançador.

O JSON `state.json` é substituído atomicamente. Ele traz o PID do lançador e,
para cada filho, o PID acompanhado ou `null`, o número de novas tentativas,
os reinícios solicitados, as falhas na janela móvel, o indicador de desistência,
a última saída e o último erro ao iniciar. No modo desktop, `shell` traz o PID
da janela ou `null`, quantas tentativas de abri-la houve, a última saída e o último
erro ao abri-la; no modo navegador, `shell` é `null`. Saídas e falhas ao iniciar contam
para `crash_window_limit` dentro de `crash_window_ms`. Use essas chaves
no lugar de `rapid_exit_limit` e `rapid_exit_ms` em configurações antigas. A espera cresce até
`restart_max_ms`. O campo `stopped` marca a parada solicitada.
Erros no laço são informados no terminal e publicados em `last_error` ou
`state_write_error` quando o arquivo volta a aceitar gravação. A consulta
dos sinais e a publicação pendente são repetidas no ciclo seguinte. Os PIDs
são um instantâneo e podem ficar desatualizados se o lançador sair abruptamente.
O arquivo tem duração local e só a conta atual o lê.

## Partida de uma instalação

Se a pasta do executável é a raiz de uma instalação (nome `product_dir_name`, com o arquivo
`current` e a pasta `versions`), os programas relativos partem de `versions/<atual>` e
`control_dir` relativo parte da raiz. Um lançador iniciado de dentro de `versions/<versão>` usa os
programas dessa versão e também a pasta de controle da raiz. Assim nada é gravado na pasta da
versão, que continua igual ao recibo. Se `current` não nomeia uma versão instalada, o lançador sai
com erro sem criar nada; confira com `--doctor`. Qualquer outra pasta, como a de desenvolvimento ou
a de um pacote extraído, continua com programas e controle ao lado do executável.

## Plano de primeiro uso

O módulo `first_run` monta o plano do primeiro uso. Em simulação (`plan`), confere cada pasta
informada (caminho absoluto, pasta simples, só da conta atual) e lê o status de cada ferramenta
pelo contrato `urn:ads:event:account.status_observed:1`; não cria nada. O `apply` cria só as
pastas que faltam, privadas da conta, e refaz o plano. Pasta que já existe nunca é alterada e
nada dentro dela é aberto, listado nem conferido. Pasta relativa, que não é pasta simples ou
que não pôde ser criada fica como inutilizável e é relatada. Ferramenta sem status, ou
com `logged_in = false`, entra na lista de pendências; o plano nunca executa login nem logout e
nunca abre credencial (C1). Quem fornece o status implementa `StatusSource` usando só o comando de
status da ferramenta. As pastas e as fontes de status vêm de quem chama.

O módulo `vault_check` confere se o cofre do sistema responde para a conta atual, sem gravar, ler
nem receber nenhuma entrada. O trait `VaultProbe` devolve `Ready`, `Unavailable { reason }` ou
`PermissionDenied { reason }`; a razão nunca traz conteúdo de segredo. A sonda padrão
(`OsVaultProbe`) fica isolada no lançador, que não depende do adaptador de cofre: no Windows ela
pergunta só a persistência máxima que a sessão aceita por tipo de credencial, pela fronteira
`SessionPersistence`, que não devolve entradas. Se a sessão aceita, para o tipo de credencial
genérica, a persistência na máquina com que o adaptador de cofre grava, o cofre está pronto; a
sonda não confere se existe alguma credencial. Acesso negado vira `PermissionDenied` e qualquer
outra resposta, `Unavailable`.
Nas outras plataformas o resultado é `Unavailable`. `first_run::plan_with_vault` guarda o resultado
em `Plan.vault`; com o cofre sondado e não pronto, `Plan::is_complete` é falso. `plan` e `apply`
não sondam o cofre (`vault` fica vazio). `--installer-plan` sonda o cofre, mas o relatório de
passos ainda não o mostra.

`ads-launcher --installer-plan` acrescenta ao relatório um passo `check_tool_status` por nome de
`first_run_tools`, depois dos passos de pasta. O passo só nomeia a ferramenta cujo status será
consultado: o plano não executa nenhum comando, não pede consentimento nem backup. O perfil
inicial é a pasta `profiles` de `apply_folders`.

| Chave de `defaults/installer.toml` | Padrão | Uso |
|---|---|---|
| `first_run_tools` | `["claude", "codex"]` | Ferramentas cujo status entra no plano. Nomes simples (a-z, 0-9, `-`, `_`), sem repetição; lista vazia desliga os passos. A sobreposição `installer.toml` da pasta de controle também a aceita. |
| `tool_status_timeout_ms` | `5000` | Tempo máximo do comando de status de cada ferramenta no `--installer-apply`; passou disso o processo é encerrado. Aceito: 1 a 60000. |
| `activation_check_timeout_ms` | `15000` | Prazo para o `--update` confirmar que a versão recém-ativada é a atual e que os arquivos dela conferem com o recibo final, antes da [conferência do daemon](#conferência-do-daemon); passou disso, o lançador volta à versão anterior. A volta automática tem um prazo igual, contado à parte, para repetir enquanto outro processo segurar um arquivo. No `--update` vale só o padrão embutido; a sobreposição `installer.toml` não é lida. Aceito: 1 a 600000. |
| `activation_check_poll_interval_ms` | `500` | Intervalo entre duas conferências, ou duas tentativas de volta, durante o prazo acima, também só o padrão embutido no `--update`. Aceito: 1 até o prazo. |
| `tool_status_max_output_bytes` | `65536` | Máximo lido da saída do comando de status; saída maior vale como inesperada. Aceito: 1 a 1048576. |

### Sondagem de status das ferramentas

O módulo `tool_status` é a fonte real de status do `--installer-apply`: para cada ferramenta de
`first_run_tools` roda só o comando de status documentado (`claude auth status`, `codex login
status`), fixo no código e nunca vindo de configuração ou pedido. O processo recebe o ambiente
da política de `ads-child-env` (lista de permissão e padrões de negação de `defaults/harnesses.toml`),
sem entrada padrão, sem janela e com o tempo e o tamanho de saída limitados; passado o tempo, é
encerrado. A execução passa por um `CommandRunner` injetável, e os testes nunca iniciam uma
ferramenta real (`run_install` usa fontes vazias em teste; `run_install_with` recebe as fontes).

Só os campos permitidos são lidos: logado (código de saída e `loggedIn`), `authMethod`,
provedor, tipo de plano e `configDirectory`. Valores de identificador só valem se forem curtos e
simples (minúsculas, dígitos, `.`, `_`, `-`); o resto é descartado, assim como qualquer chave fora
da lista (por exemplo token ou e-mail). Para o Codex, o método vem de frases fixas do texto, que
não é guardado. Código de saída 0 é logado e 1 é não logado; outro código, saída ilegível ou
maior que o limite, programa ausente e tempo esgotado viram `no_status` com o motivo
(`not_found`, `timeout`, `exit_error`, `unexpected_output`, `unsupported`). O diário recebe só o
estado e o motivo, nunca a saída nem os campos lidos. A sonda nunca executa login ou logout nem
abre credencial (C1) e não define `CLAUDE_CONFIG_DIR`: a ferramenta usa a pasta padrão da conta.

## Aplicação do plano do instalador

`ads-launcher --installer-apply --consent` cria pastas privadas em
`%LOCALAPPDATA%\<install_dir_relative>`: primeiro a pasta de instalação, depois cada pasta de
`apply_folders`, na ordem do plano, e em seguida, no Windows (quando `APPDATA` e `USERPROFILE` são
caminhos absolutos), cria os atalhos `.lnk` habilitados em `defaults/installer.toml` (por padrão só
o do menu Iniciar, apontando para `ads-launcher.exe` na raiz da instalação, com id
`shortcut:<local>:<nome>.lnk`). Entre as pastas e a consulta de status das ferramentas roda o passo
`powershell_check` ([Prontidão do PowerShell](#prontidão-do-powershell)). Sem `--consent` o comando
recusa e não lê nem cria nada.
Só executa passos que não pedem backup; um passo que pede (organização de arquivos, se
habilitada) é pulado e relatado como `skipped_needs_backup`. Para no primeiro erro, sem rodar os
passos seguintes. É idempotente: pasta que já existe vira `already_done` e nada dentro dela é
alterado. Nos atalhos, abre a pasta base do perfil sem aceitar unidade de rede, cria só as subpastas
que faltam sem seguir ponto de reanálise, grava o `.lnk` completo num arquivo temporário
`~shortcut-*.tmp` da mesma pasta e só então o renomeia para o nome final, sem substituir: qualquer
arquivo existente que o instalador não tenha registrado faz o passo falhar sem ser tocado. Se a
gravação falha, o temporário é removido pelo próprio identificador aberto e o comando pode ser
repetido; uma interrupção do processo pode deixar o temporário, que nunca é reaproveitado nem
apagado depois. Se o
diário não pode ser gravado (por exemplo, a pasta de instalação não pôde ser criada ou o diário está
em uso por outro processo), o comando para e relata o erro do diário, e o resultado daquele passo
não fica registrado; a exceção, a descarga em disco que falha depois de a linha ser gravada, está no
[diário](#diário-de-instalação). O pacote entra com `--package` ([Instalação do pacote](#instalação-do-pacote)). Este plano é próprio do comando e não é o de `--installer-plan`: usa só os padrões
embutidos, sem a sobreposição da pasta de controle, e não lê `dry_run` nem
`consent_before_creating_folders`.

As pastas de perfil de conta ([ADR 0022](../../docs/adr/0022-account-profile-folders-and-automatic-switching.md))
são só criadas, privadas da conta, com a mesma conferência das demais pastas; uma que já existe fica
como está e nada dentro dela é aberto, listado nem conferido. `--installer-plan` as lista entre os
passos `layout.folder.N`. A desinstalação as preserva como pastas de dados (`profile:<nome>`).

### Retomada

Rodar o comando de novo, sempre com `--consent`, retoma pelo [diário](#diário-de-instalação). Um
passo concluído é só conferido: se a pasta continua lá e privada da conta, ou se o atalho `.lnk`
continua lá como arquivo comum com a mesma identidade no volume, tamanho e SHA-256 do recibo
registrado para aquele destino, sai como `already_done`, sem rodar e sem linha nova no diário. Uma
falha posterior (por exemplo, o atalho aberto por outro processo) não descarta o recibo: a execução
que volta a conferi-lo anexa `already_done`. O mesmo vale ao voltar a um destino anterior, depois de
`APPDATA` ou `USERPROFILE` mudarem: cada destino é conferido pelo próprio recibo. Recibos antigos,
sem destino, valem para o arquivo que descrevem. Se não continua, roda de
novo e o resultado é anexado: uma pasta ou atalho registrado que foi removido é recriado; uma pasta
que virou arquivo ou ficou acessível a outra conta, ou um atalho alterado, substituído (mesmo com
bytes idênticos), trocado por link ou sem recibo no diário, faz o passo falhar, sem alterar o que
está no disco. Passos pendentes rodam normalmente, inclusive pasta que terminou sem chegar a ser
registrada; já um atalho deixado no disco sem registro no diário é tratado como arquivo preexistente
e recusado sem substituição, mesmo que aponte para o lançador.

Antes de um atalho receber o nome final, uma linha `failed` com `detail` `creating shortcut <recibo>`
anuncia o arquivo exato. Se a execução para antes da linha `done`, a retomada compara o arquivo no
disco com esse recibo e, só se for o mesmo, anexa `already_done`; a desinstalação usa a mesma prova
para removê-lo. Se o arquivo não pode ser lido, o reparo avisa em vez de considerá-lo ausente. O
pedaço de uma linha cortada nunca serve de prova de autoria.

Antes de rodar qualquer passo, o comando recusa, sem criar nem alterar nada, um diário que não pode
ser lido (veja as condições abaixo) ou que é de outro plano, isto é, tem como concluído um passo
que o plano atual não tem (por exemplo, uma pasta que saiu de `apply_folders`). O diário não guarda
a identificação do plano: um passo novo no plano é só um passo pendente. Nos dois casos, mova o
arquivo para outro lugar para rodar todos os passos de novo.

### Instalação do pacote

`ads-launcher --installer-apply --consent --package <dir> [--manifest <file>] [--public-key <file>]` instala uma pasta
de pacote já extraída. Antes de ler o diário ou rodar qualquer passo, o comando faz a
[conferência do pacote](#conferência-do-pacote) com os tetos padrão do lançador e confere a raiz do
produto; o manifesto padrão é o vizinho `<dir>.update.json`. Pacote bloqueado termina com erro
(`package blocked, nothing was changed: <motivo>`) e código de saída diferente de zero, sem gravar
nada. A conferência começa pela [assinatura do manifesto](#assinatura-do-manifesto): sem chave
legível ou sem assinatura que confira, nada é instalado.

Com o pacote íntegro, o plano ganha o passo `install_package` depois das pastas e antes de
qualquer passo que pede backup. O passo copia cada arquivo listado para a montagem da versão
(`build` do manifesto) pelo [layout por versão](#layout-de-instalação-por-usuário-e-desinstalação)
e só então troca o ponteiro `current`. A cópia abre cada pasta do pacote sem seguir link nem
junção, lê só os caminhos do manifesto e para no teto de tamanho. Depois confere a própria cópia
contra o manifesto, então um arquivo trocado ou alterado entre a conferência e a cópia faz o passo
falhar sem trocar a versão.

Se o pacote traz `ads-launcher.exe`, o passo seguinte, `root_launcher`, copia esse arquivo da versão
instalada para a raiz, conferido contra o recibo antes e depois da cópia, e grava no diário o SHA-256
do arquivo que ficou lá. Um lançador de outra versão instalada é trocado; se não pode ser, por estar
em uso, fica, e o comando avisa. Qualquer outro arquivo com esse nome faz o passo falhar sem ser
tocado. Em seguida, um atalho registrado e intacto cujo destino não existe é removido e criado de
novo, apontando para a raiz. O `--update` faz o mesmo depois de concluir, mas não troca um lançador
que já está lá, não faz nada com `--dry-run` e só avisa se essa etapa falhar. Um atalho que a pessoa
apagou não volta no `--update`; um que sumiu numa troca interrompida volta, só no destino onde a
troca começou. Um diário antigo que não permite saber o destino não recria o atalho sumido no
`--update`; a instalação com `--apply` o cria.

O id do passo é o mesmo para qualquer versão. Na retomada, o passo concluído só é dado como
`already_done` se a versão do pacote é a atual e tem recibo final; outra versão roda de novo. Se a
execução parou depois da troca do ponteiro e antes da linha do diário, a nova execução vê a versão
já atual e registra `already_done` sem copiar de novo, mesmo que o diário já tenha a conclusão de
outra versão; se a nova execução traz um pacote de outra versão, a atual, quando íntegra, é
registrada antes da troca; um recibo ainda pendente dela é conferido e finalizado. Se ela não pode
ser lida, o passo falha sem trocar. O diário fica travado dessa leitura até o registro, e outra
instalação ou atualização nesse intervalo é recusada. Assim o rollback não pula nenhuma. Uma execução sem `--package` aceita o passo
no diário. Instalar a mesma versão quando ela já existe, mas não é a atual, falha sem trocar a versão.

Falha ou interrupção do passo `install_package` antes da troca do ponteiro mantém a versão anterior
como atual. Depois da troca (na finalização do recibo, no `root_launcher` ou num atalho), a versão
nova já é a atual e continua sendo: corrija a causa que a
mensagem cita e rode o mesmo comando de novo, que retoma dali. A montagem
`versions/.<versão>.partial` de uma cópia recusada ou interrompida fica no disco para inspeção, e a
próxima tentativa da mesma versão recusa enquanto ela existir: faça backup dela e mova-a para fora
da instalação antes de tentar de novo. A remoção automática dessa montagem ainda não existe.

| Chave de `defaults/installer.toml` | Padrão | Uso |
|---|---|---|
| `apply_folders` | `["private", "profiles"]` | Pastas privadas criadas, relativas à pasta de instalação, na ordem dada. |
| `profile_root` | `profiles` | Raiz dos perfis de conta, relativa à pasta de instalação. Vira o passo `folder:<raiz>` quando não está em `apply_folders`. |
| `profile_accounts` | `["claude-main", "codex-main"]` | Um espaço de conta por nome simples (a-z, 0-9, `-`, `_`, sem repetição, sem e-mail); cada um vira a pasta privada `<raiz>/<nome>`, passo `profile:<nome>`, depois da raiz. Lista vazia cria só a raiz. |
| `apply_journal_file` | `installer-apply.jsonl` | Nome simples do arquivo do diário dentro da pasta de instalação. |
| `create_start_menu_shortcut` | `true` | Cria o atalho `.lnk` no menu Iniciar do usuário no Windows. |
| `create_desktop_shortcut` | `false` | Cria o atalho `.lnk` na área de trabalho do usuário no Windows. |
| `shortcut_name` | `"ai-develop-setup"` | Nome simples do arquivo do atalho, sem `.lnk`. |

### Comando único

`ads-launcher --install --package <dir> [--manifest <file>]` junta o que está acima num só comando.
Pergunta uma vez se pode instalar (`[y/N]`; só `y` ou `yes` segue, e uma entrada fechada recusa sem
gravar nada) e depois roda, em ordem: `--installer-apply --consent --package` (conferência do
pacote, pastas, consulta de status, instalação do pacote e atalhos), o plano de primeiro uso em
simulação sobre as pastas do instalador e o resumo, com o estado de cada pasta, as ferramentas de
`first_run_tools` e o caminho do diário. Para na primeira falha, com o motivo e sem resumo, e uma nova
execução retoma pelo diário. Não grava nada além dos passos que compõe.

## Diário de instalação

O módulo `journal` grava o resultado de cada passo de instalação num arquivo só-anexo,
`apply_journal_file`, dentro da pasta de instalação, que precisa já existir e ser privada da conta
(`ads-private-dir`); o diário nunca cria a pasta. Cada tentativa vira uma linha JSON,
`{"schema_version":1,"step":"<id>","outcome":"<desfecho>","detail":<texto ou null>}`. O anexo só
volta com sucesso depois de descarregar em disco o arquivo; a entrada dele na pasta é descarregada
só no Unix (no Windows essa etapa não faz nada), a cada anexo, então uma falha anterior é refeita
no seguinte. Se a descarga falha
depois de a linha ser gravada, o anexo relata o erro, mas a linha fica e conta como resultado do
passo. Se outro processo está gravando o diário, o anexo recusa com `WouldBlock` e não altera o
arquivo. `outcome` é `done`, `already_done`, `skipped_needs_backup` ou `failed`; em atalho concluído (`done`),
`detail` guarda o recibo do arquivo
(`volume:id:id:tamanho:sha256:destino`, com o caminho resolvido; recibos antigos param no SHA-256), em `install_package` gravado por `--update` guarda a versão ativada, e em falha
traz o motivo, que pode conter o caminho absoluto e texto do sistema.
O diário fica na pasta do usuário e nunca guarda segredos.

`completed` devolve os passos cujo resultado mais recente é `done` ou `already_done`; um passo que
depois falhou ou foi pulado volta a ficar pendente. `remaining` devolve, na ordem do plano, só os
passos ainda não concluídos. Arquivo ausente ou vazio significa nenhum passo concluído. O
`--installer-apply` usa os dois na [retomada](#retomada).

`completion_details` devolve, da mais antiga para a mais recente, as versões que `install_package`
ativou, e é o histórico que o [rollback](#rollback) lê. Uma linha `failed` com o mesmo `detail` da
última ativação desse histórico cancela essa ativação; com outro `detail` ou sem `detail`, não muda
o histórico. O `--update` usa essa regra quando a ativação da nova versão ficou no arquivo, mas a
descarga falhou ou a conferência depois da troca não confirmou a versão, e o ponteiro voltou para a
anterior: anexa `failed` com a versão nova e
`already_done` com a anterior, sem reescrever linhas.

A leitura e o anexo falham, sem ignorar linha e sem alterar o arquivo, se ele for de outra conta
ou der acesso a ela, tiver linha completa corrompida, desfecho desconhecido ou versão de esquema
desconhecida ou ausente. Um diário gravado antes de as linhas terem `schema_version` é recusado
assim. Para recomeçar, mova o arquivo para outro lugar: todos os passos voltam a ficar pendentes.

Uma última linha incompleta, como a de uma gravação interrompida, não pede isso: instalação,
atualização e rollback a guardam numa linha `failed` do passo `cut_record` e retomam (se o corte
dividiu um caractere, os bytes ficam escapados, com o prefixo `escaped:`). O diagnóstico
e a desinstalação a recusam até essa retomada.

## Atualização de versão

`ads-launcher --update --consent --package <dir> [--manifest <file>] [--public-key <file>]` atualiza uma
instalação já existente para a versão (`build`) do pacote extraído. Antes de abrir ou alterar a
pasta de instalação, o comando faz a [conferência do pacote](#conferência-do-pacote) — assinatura
Ed25519 do manifesto incluída — com os tetos padrão do lançador; sem `--manifest`, usa o arquivo
vizinho `<dir>.update.json`, e sem `--public-key`, usa `manifest_public_key_file` relativo à pasta
do lançador. Pacote bloqueado termina com erro (`package blocked, nothing was changed: <motivo>`) e
código de saída diferente de zero, sem tocar na instalação.

Sem `--consent` nem `--dry-run`, o comando recusa antes de ler o ambiente ou o pacote
(`--update changes the current version and needs explicit consent`). Com `--dry-run`, roda as
mesmas conferências (pacote, versão atual e seu recibo final, `build` mais novo, diário íntegro e
privado), só lê o diário, sem travá-lo, não grava nada e imprime
`update: would_run (<anterior> -> <nova>)`; com os dois, vale a simulação. A simulação não confere se
a nova versão já tem pasta ou recibo em `versions/`; isso só é conferido ao aplicar.

Depois da conferência do pacote e antes de gravar qualquer coisa, o comando exige que exista uma
versão atual que confira com seu recibo final, que `build` seja mais novo que a versão atual
([regra de ordem e `--allow-downgrade`](../../docs/installer.md#atualização-de-versão)) e que o diário
`installer-apply.jsonl` (quando já existe) seja íntegro e privado da conta; qualquer recusa mantém a
instalação inalterada. A nova versão é copiada e conferida em `versions/<nova-versão>` ao lado da
atual, preservando a pasta da versão anterior e seu recibo final para permitir rollback, e o
ponteiro `current` é trocado de forma atômica. O comando registra a versão anterior no diário se
ela ainda não for a última versão registrada, anexa a nova ativação ao passo `install_package` e
imprime `update: done (<anterior> -> <nova>)`. Depois de um sucesso, use
[`--rollback-apply --consent`](#rollback) para voltar à versão anterior.

Depois da troca, o comando confere que `current` nomeia a nova versão e que os arquivos dela batem
com o recibo final, e repete a conferência até `activation_check_timeout_ms` enquanto outro processo
segurar um arquivo. Se não confirmar (`check_timeout`) ou se algo divergir (`check_rejected`), volta à
versão anterior, mesmo que a pasta ou o recibo da versão nova tenha sumido ou esteja danificado; só a
versão anterior precisa conferir com o recibo final dela. Essa conferência não inicia o
daemon; a [conferência do daemon](#conferência-do-daemon) vem em seguida.

Uma falha antes da troca mantém a versão anterior em uso. Ao detectar uma falha depois da troca,
o comando tenta restaurar o ponteiro automaticamente usando a versão anterior e relata o resultado.
Enquanto outro processo segurar um arquivo da versão anterior ou o ponteiro, ele repete a tentativa
por até `activation_check_timeout_ms`, contados do início da volta; outro erro encerra na hora.
A pasta da versão candidata ou sua montagem pode ficar no disco para inspeção. Se a versão já tem
recibo final (por exemplo, depois de um `check_timeout`), repetir o `--update` com o mesmo pacote a
ativa de novo sem copiar nada; um pacote com outro conteúdo ou uma pasta que não confere com o recibo
é recusado, e a versão atual continua em uso. Uma falha ao gravar no diário pode exigir a
inspeção do diário antes de outra atualização.

### Conferência do daemon

No Windows, com os arquivos conferidos, o `--update` inicia o host de terminal, o daemon e a casca de
`versions/<nova>`, a casca sem janela, e espera uma resposta autenticada do daemon
([ADR 0039](../../docs/adr/0039-daemon-readiness-check-after-update.md)). Todos os processos são
encerrados antes de o comando terminar.

| Situação | Resultado |
|---|---|
| O daemon responde dentro do prazo | `update: done (<anterior> -> <nova>)` |
| O prazo acaba sem resposta, com o host de terminal ainda sem responder ou com outro processo ainda segurando um arquivo ou programa da conferência | volta à versão anterior, motivo `check_timeout` |
| O daemon ou o host não para de cair, a casca recusa a resposta, falta um programa, o lançador não consegue preparar a conferência ou o usuário aperta Ctrl+C | volta à versão anterior, motivo `check_rejected` |
| A sessão é elevada (administrador) e criaria arquivos em nome do grupo Administradores | recusa antes de trocar a versão, também com `--dry-run`: `nothing was changed` |

Um arquivo ou programa segurado por outro processo (uma varredura de antivírus, por exemplo) e um host
que demora a responder só fazem a conferência tentar de novo até o prazo, sem contar para
`crash_window_limit`; o mesmo vale para o daemon e o host em `--check-ready`. Uma falha da casca só
conta como recusa se o daemon continuar rodando por mais 1 segundo; se ele terminar antes, vale o código
de saída dele. A causa sai no stderr, na
linha `ads-launcher: daemon readiness check: <causa>`.

| Chave de `defaults/readiness.toml` | Padrão | Uso |
|---|---|---|
| `timeout_ms` | `60000` | Prazo total para a resposta. Aceito: 1 a 600000. |
| `poll_ms` | `100` | Intervalo entre duas consultas. Aceito: 1 até o prazo. |

Valem só os padrões embutidos no lançador. O daemon roda com
[`--without-storage`](../daemon/README.md#modo-desktop), então o banco, o cofre e a fila do usuário
ficam fechados. A conferência usa uma pasta `daemon-check-*` própria na pasta de instalação, apagada
no fim, e um canal de host próprio: um host em uso não é tocado. Se o lançador for encerrado à
força durante a conferência, essa pasta e o host dela podem sobrar, e a pasta que sobra faz
`install_folder` sair `blocked` na desinstalação. Fora do Windows o daemon não é conferido.

## Plano de desinstalação

`ads-launcher --uninstall-plan` deriva uma lista JSON somente dos passos concluídos no diário
`installer-apply.jsonl`. O comando não cria, move nem apaga nada. Cada item tem `id`, `action`,
`target` e, quando necessário, `reason`; a ação é `remove_folder`, `remove_file`, `preserve_folder` ou
`not_removable`. O lançador da raiz registrado sai como `remove_file`, e a pasta de controle da raiz,
como `control_folder`: `remove_folder` se só tem os arquivos que o produto cria, senão `preserve_folder`.

Só `install_folder` e `folder:<nome>` reconhecidos em `apply_folders` entram como remoções ou
preservação. Pastas de dados configuradas em `apply_folders` são preservadas por padrão e nunca
aparecem como removíveis. Um diário ausente ou vazio não conclui nenhuma remoção. Diário corrompido,
de outra conta, de esquema desconhecido, incompleto ou com passo não reconhecido recusa o relatório
ou marca o item como `not_removable`. Caminhos relativos, fora da raiz, links e junções também são
marcados como não removíveis. Os passos de atalho (`shortcut:*`) ainda não são reconhecidos por este
relatório: saem como `not_removable`, e a pasta de instalação também.

## Aplicação da desinstalação

`ads-launcher --uninstall-apply --consent` remove só o que o instalador registrou. Sem `--consent`
o comando recusa, com código de saída diferente de zero, sem ler nem remover nada. Com consentimento
ele confere o diário (corrompido, de outra conta ou de esquema desconhecido: recusa antes de
remover) e imprime um relatório JSON com `id`, `status`, `target` e, quando necessário, `reason`;
o status é `removed`, `already_absent`, `preserved` ou `blocked`.

- `install_package`: remove versões e ponteiro pelo mesmo caminho verificado de `uninstall` de
  `install/uninstall_plan.rs` (recibos conferidos, sem seguir links). Fora do Windows essa remoção ainda não está
  disponível e o item sai `blocked`.
- `shortcut:<local>:<nome>.lnk`: remove o atalho do menu Iniciar ou da área de trabalho pelo caminho
  literal (`APPDATA` e `USERPROFILE` absolutos), inclusive o anunciado e não confirmado ou o que
  teve uma falha depois, só quando o arquivo é comum, sem link, e bate com o
  recibo do diário daquele destino (identidade, tamanho e SHA-256). Arquivo trocado, sem recibo,
  nome que não seja um `.lnk` simples ou variável ausente: `blocked`, sem apagar nada. Já ausente:
  `already_absent`. Se o atalho registrado em outro perfil ainda está lá, o item sai `blocked` com
  esse caminho, para desinstalar de novo a partir dele. Fora do Windows sai `blocked`.
- `control_folder`: apaga da pasta de controle da raiz, pelo nome exato, só `supervisor.lock`,
  `daemon.lock`, `state.json`, `restart` e `stop`, e depois a pasta vazia. Com o lançador ou o daemon
  em execução sai `blocked`, sem apagar nada; as travas ficam presas durante a remoção, e a do lançador
  sai por último. Com outro arquivo dentro (por exemplo, `installer.toml`),
  a pasta fica e sai `preserved`.
- `root_launcher`: apaga `ads-launcher.exe` da raiz se o SHA-256 é um dos registrados no diário;
  alterado, sai `blocked`. Também fica, `blocked`, enquanto o item das versões ou o da pasta de
  controle estiver `blocked`, para a desinstalação poder ser repetida; uma pasta de controle
  `preserved` não o segura. Um programa em execução não remove a
  si mesmo no Windows: o motivo cita o arquivo a apagar depois de fechar o programa.
- `folder:<nome>`: pastas de dados são sempre `preserved`; nunca são tocadas.
- `install_folder`: só é removida (diário primeiro, depois a pasta vazia, sem recursão) quando não
  sobra nenhuma entrada fora do diário. Com pastas preservadas o item sai `preserved`; com entrada
  não registrada, passo não reconhecido, atalho que não pôde ser removido ou falha anterior, sai `blocked`.
- Pasta de instalação que é link, junção ou ponto de reanálise sai `blocked` sem ser seguida.
- Pasta de instalação ausente: `already_absent`, com saída zero. Qualquer item `blocked` dá saída
  diferente de zero.

### Comando único de desinstalação

`ads-launcher --uninstall` pede confirmação uma única vez (`[y/N]` na entrada padrão; só `y` ou
`yes` segue, e entrada fechada ou outra resposta recusa com código de saída diferente de zero sem
remover nada) e depois executa a mesma lógica de `--uninstall-apply --consent`. Imprime uma linha
por item (`removed`, `already_absent`, `preserved` ou `blocked`, com o caminho e o motivo quando
houver) e termina com uma linha `summary:` trazendo a contagem do que foi removido, preservado e
bloqueado. Pastas de dados do usuário e arquivos fora do diário nunca são removidos. Qualquer item
`blocked` mantém o código de saída diferente de zero.

## Rollback

`ads-launcher --rollback-apply --consent` volta o ponteiro `current` para a versão anterior. O
`install_package` grava no diário a versão que ficou atual, e o rollback lê esse histórico: a versão
anterior é a última ativação registrada que difere da atual. Um segundo rollback volta, portanto,
à versão que o primeiro deixou. Antes de trocar, o comando confere que a pasta da versão anterior
existe, é privada da conta e bate com o recibo final dela; qualquer divergência recusa, sem alterar
nada. Da versão que sai, basta que `current` a nomeie e que ela conste do diário: a volta funciona
mesmo sem a pasta ou o recibo dela, ou com eles danificados (fora do diário, vale a regra da
atualização interrompida, abaixo). A troca usa a mesma gravação atômica do
ponteiro da instalação. Nenhuma pasta de versão é criada, alterada nem removida, e a versão que deixou de ser atual continua no disco.

Sem `--consent` o comando recusa e não lê nada; com `--dry-run`, no lugar de `--consent`, imprime
`rollback: would_run (<atual> -> <anterior>)` e não grava nada. Sem instalação, sem versão atual ou
sem versão anterior no diário (um diário gravado antes de o passo `install_package` registrar a
versão não tem histórico), sai com erro e código diferente de zero.

O ponteiro é trocado antes da linha do diário. Se a execução parar entre os dois, a nova execução vê
que a versão atual já é uma ativação conhecida, confere a pasta com o recibo final dela e só grava a
linha (`rollback: already_done`). Se a versão atual não confere, ela não é registrada: o rollback volta
para a versão anterior. Se outro processo segura um arquivo dela, o comando sai com erro, sem alterar
nada, e pode ser repetido.
O passo gravado continua sendo `install_package`, que a [desinstalação](#aplicação-da-desinstalação)
já reconhece.

Um `--update` que parou depois de trocar o ponteiro e antes da linha do diário também pode ser
desfeito. A versão atual não consta do diário, mas o recibo dela, final ou ainda pendente, mostra que
o lançador a instalou: o rollback grava essa ativação (`already_done`) e só então volta para a última
versão registrada. Sem linha no diário e sem recibo, ele recusa e não altera nada. Se a versão que o
`--update` reativou já constava do diário, a primeira execução só grava a linha
(`rollback: already_done`) e a segunda volta para a anterior.

## Conferência do pacote

Antes de ativar uma versão, o lançador confere a pasta extraída contra o manifesto
(`urn:ads:record:update-manifest:1`, já com a assinatura conferida): o SHA-256 de cada arquivo
listado tem de bater, nenhum arquivo pode faltar nem sobrar, e nenhum caminho pode sair da
pasta, repetir-se (sem distinguir maiúsculas), terminar em ponto ou espaço, ter nome reservado
do Windows, nem passar por link ou ponto de reanálise. O manifesto e a assinatura ficam fora da
pasta conferida. Qualquer divergência recusa o pacote inteiro. O manifesto v1 não traz o tamanho
de cada arquivo; a conferência limita o tamanho lido, por arquivo e no total.

| Chave | Padrão | Uso |
|---|---|---|
| `package_max_file_bytes` | 536870912 (512 MiB) | Maior arquivo aceito num pacote. |
| `package_max_total_bytes` | 2147483648 (2 GiB) | Soma máxima dos arquivos de um pacote; não pode ser menor que o teto por arquivo. |

### Assinatura do manifesto

Antes de olhar a pasta, o lançador confere a assinatura Ed25519 (verificação estrita) dos bytes
exatos do manifesto lido, sem lê-lo de novo depois. A assinatura fica no arquivo de nome igual ao
do manifesto mais `manifest_signature_suffix` (para `ads-<versão>.update.json`,
`ads-<versão>.update.json.sig`) e traz os 64 bytes em base64 padrão numa linha. A chave pública
traz os 32 bytes em base64 padrão numa linha. Espaços e quebra de linha nas pontas são ignorados;
arquivo que não é regular ou passa de 1 KiB é recusado. Chave ou assinatura ausente, ilegível ou
malformada, ou assinatura que não confere, recusa o pacote; o motivo nunca cita o conteúdo.
Não existe chave para desligar a conferência.

As chaves confiáveis vêm de uma só fonte por execução, nunca somadas: `--public-key <file>`, quando
dado, substitui todas; senão, `source` em `defaults/release-keys.toml` escolhe as chaves embutidas
no binário (`embedded`, padrão, conforme a [ADR 0015](../../docs/adr/0015-ci-built-artifact-with-verified-self-update.md))
ou o arquivo `manifest_public_key_file` (`file`). Com `embedded`, um arquivo de chave ao lado do
lançador é ignorado: no primeiro uso essa pasta é a do pacote, que se confirmaria sozinho. A
assinatura passa se conferir com qualquer chave embutida, o que permite trocar de chave publicando
a nova antes de aposentar a antiga. Chave revogada é recusada em qualquer fonte, inclusive em
`--public-key`. Os motivos de recusa são `public key is revoked`,
`manifest signature does not match any embedded release public key` e, sem chave embutida,
`no release public key is embedded in the launcher; pass --public-key`.

| Chave | Padrão | Uso |
|---|---|---|
| `source` (`defaults/release-keys.toml`) | `embedded` | Fonte das chaves sem `--public-key`: `embedded` ou `file`. |
| `trusted` (`defaults/release-keys.toml`) | a chave de lançamento do mantenedor ([verificação](../../docs/release-verification.md#chave-pública-de-assinatura)) | Chaves públicas de lançamento embutidas, cada uma com 32 bytes em base64 padrão. Sem repetição. |
| `revoked` (`defaults/release-keys.toml`) | `[]` | Chaves recusadas em qualquer fonte, no mesmo formato. Uma chave não pode estar nas duas listas. |
| `manifest_public_key_file` (`defaults/installer.toml`) | `update-signing.pub` | Arquivo da chave com `source = "file"`. Relativo parte da pasta do lançador; absoluto também vale. |
| `manifest_signature_suffix` (`defaults/installer.toml`) | `.sig` | Sufixo acrescentado ao caminho do manifesto para achar a assinatura. Começa com ponto, sem separador. |

Uma lista inválida, repetida ou contraditória reprova a leitura das chaves e encerra o comando. Hoje
`trusted` traz a chave de lançamento do mantenedor, então um pacote assinado por ela passa sem
`--public-key`; o CI assina o rascunho de versão, e uma chave indicada com `--public-key` substitui a embutida.

`ads-launcher --installer-plan --package <dir>` roda a conferência, assinatura incluída,
e só relata o resultado ([relatório de simulação](../../docs/installer.md#relatório-de-simulação)). Sem `--manifest`, lê o arquivo vizinho `<dir>.update.json`.
`--installer-apply --consent --package <dir>` e `--update --consent --package <dir>` rodam a mesma
conferência antes de [instalar](#instalação-do-pacote) ou [atualizar](#atualização-de-versão) o
pacote e conferem de novo a cópia. A conferência ainda não está ligada à inicialização.

## Layout de instalação por usuário e desinstalação

O módulo `install` define onde uma instalação mora: a raiz do produto é
`<pasta de dados local>/ai-develop-setup` (no Windows, `%LOCALAPPDATA%`; nos
outros sistemas, `XDG_DATA_HOME` se for absoluto, senão `~/.local/share`), com uma
pasta por versão em `versions/<versão>` e o arquivo `current`, o ponteiro de
versão atual. Uma versão só aparece completa: é montada em
`versions/.<versão>.partial` (o ponto inicial a separa dos nomes de versão
aceitos) e renomeada, e o ponteiro é trocado por último, de forma atômica (grava
um temporário novo, sincroniza no disco e renomeia; se a sincronização falhar,
o ponteiro anterior fica). Nomes e limites ficam em
[`defaults/installer.toml`](../../defaults/installer.toml), com padrão e explicação.

A raiz, `versions`, cada pasta de versão e a montagem são criadas acessíveis só
pela conta atual (no Unix, modo 0700; no Windows, dono e lista de acesso
protegida só com a conta). Uma dessas pastas já existente com outro dono ou com
acesso de outra conta além do sistema local faz a operação que a usa devolver
`PermissionDenied` antes de gravar ou remover qualquer coisa. Cada operação confere só as
pastas que usa: a instalação confere a raiz, `versions` e, numa retomada, a pasta da versão
publicada; a leitura da versão atual confere a raiz, `versions` e a pasta da versão que
`current` aponta; o dry-run e a desinstalação conferem a raiz, `versions` e todas as pastas
de versão. Assim, uma versão antiga com acesso aberto não impede a instalação de outra versão
nem a leitura da atual, mas impede o dry-run e a desinstalação. A
conferência é a mesma da pasta de controle (`ControlDir::open_user_owned`, em
`crates/private-dir`). Uma sessão elevada do Windows cria pastas com dono
Administradores, que são recusadas; instale numa sessão comum. Para seguir,
restrinja a pasta à própria conta, ou faça backup e mova-a para fora para o
lançador recriá-la.

Ao concluir a montagem, o lançador grava o recibo em um arquivo temporário
exclusivo dentro da montagem. O recibo contém a versão, os caminhos relativos
das pastas e o SHA-256 de cada arquivo. Só depois de terminar a escrita e a
sincronização, o lançador publica o recibo em `versions/.<versão>.pending`.
Um recibo pendente existente é preservado. Depois de publicar a pasta e trocar
`current`, o lançador renomeia o recibo para `.<versão>.receipt`. Se a ativação
falhar, corrija a causa e instale a mesma versão de novo. O lançador monta o
pacote novamente em `versions/.<versão>.verify` e exige que tanto a montagem
quanto a pasta publicada coincidam com o recibo pendente antes de trocar o
ponteiro. A versão anterior continua disponível. O recibo pressupõe a integridade dos metadados locais da
conta. A autenticidade do pacote depende da conferência do manifesto assinado.

Se a montagem falhar ou o processo parar antes da publicação, a versão anterior
continua atual. O lançador preserva a pasta parcial, inclusive um recibo
temporário incompleto. Faça backup e mova essa pasta antes de repetir a
instalação. Um temporário de ponteiro já existente também é preservado.

Se o processo parar depois de publicar `versions/.<versão>.pending` e antes de
renomear `versions/.<versão>.partial` para `versions/<versão>`, o recibo
pendente fica órfão: existe `.<versão>.pending`, não existe `versions/<versão>`, e o
dry-run da desinstalação o recusa como entrada não registrada. Nesse caso, faça backup
e mova a pasta parcial junto com o recibo pendente órfão para fora da raiz,
antes do dry-run ou de repetir a instalação. Mova só um recibo pendente sem pasta
`versions/<versão>` correspondente; se a pasta existir, o recibo pertence a uma
versão publicada e segue o procedimento de retomada acima.

Se só a troca do recibo falhar depois de `current` já apontar para a versão, a
instalação devolve um erro que diz isso. Instalar a mesma versão de novo confere a
pasta publicada contra o recibo pendente e termina a troca, sem montar o pacote outra
vez e sem exigir remoção no volume. No Windows, se a publicação do ponteiro
falhar, o lançador tenta remover somente o temporário que abriu para essa
tentativa, pelo próprio identificador aberto. No Unix, o temporário fica
preservado para recuperação manual, pois a remoção por nome poderia alcançar
um arquivo substituto.

Na retomada de uma versão já publicada, a montagem de conferência tem nome fixo
e é removida na mesma execução, com as conferências da desinstalação, tanto
depois de o pacote coincidir quanto depois de divergir; repetir a retomada não
acumula pastas. Se a remoção falhar (por exemplo, por um link dentro da
montagem), a pasta fica e a próxima retomada recusa com `AlreadyExists` até o
dono fazer backup e movê-la; enquanto ela existir, o dry-run da desinstalação
também recusa. Antes de criar a montagem, o lançador confere se o volume
oferece identificadores de arquivo e transação do NTFS. Sem esse suporte (Unix,
ReFS e Dev Drive, FAT e exFAT, unidade de rede), a retomada devolve
`Unsupported` sem criar nada, sempre. A opção segura nesse caso é fazer backup,
listar os caminhos exatos de origem e destino da movimentação, confirmar essa
lista, mover `versions/<versão>` e `versions/.<versão>.pending` para fora da raiz,
conferir os caminhos de novo e instalar de novo: a instalação nova não remove nada. O risco está registrado em
[`docs/risks.md`](../../docs/risks.md#desinstalação-depende-de-transação-do-ntfs).

Cabe ao programa que chama o módulo fazer backup da instalação, apresentar as
entradas de `plan_uninstall` (dry-run) e obter confirmação sobre essa lista.
`uninstall` recebe o plano confirmado, refaz a conferência de todos os recibos,
arquivos e pastas e exige o mesmo plano antes da primeira remoção. Um arquivo
alheio dentro da versão, conteúdo modificado, uma pasta parcial ou uma versão
antiga sem recibo interrompe a operação. O usuário pode guardar o conteúdo em
outro local e gerar um novo plano. Arquivos alheios diretamente na raiz ficam
fora do plano e mantêm a raiz no disco.

No Windows o plano mantém identificadores abertos para reconhecer cada objeto
até a confirmação. Na execução, o lançador reabre os filhos em relação às
pastas conferidas, compara as identidades e calcula o hash de todos os arquivos
antes da primeira remoção. A leitura e a remoção usam o mesmo identificador,
com gravação e troca bloqueadas. Uma substituição com bytes idênticos também
invalida o plano. A raiz entra na lista quando a remoção da instalação registrada
a deixaria vazia. Uma raiz vazia sem instalação registrada é preservada.
O sistema só permite remover pastas vazias, inclusive se aparecer um arquivo
novo depois da confirmação. Ao final, o lançador confere os caminhos do plano.
As remoções correm numa transação do NTFS: uma falha antes da confirmação
desfaz todas e é comunicada ao chamador, que dispõe do backup se algo falhar
depois. Em volume sem esse suporte (ReFS, FAT, unidade de rede), o dry-run
devolve erro e nada é removido.

No Unix, a operação de desvincular um nome da pasta não garante que a entrada
seja o objeto aberto para conferência. Quando há entradas a remover, o dry-run
e a desinstalação devolvem `Unsupported` e preservam a instalação.
Links e junções na raiz ou na árvore da versão, entradas especiais e árvores
mais profundas que `uninstall_max_depth` impedem a remoção. A pasta de dados
escolhida pode ter um ancestral redirecionado. O caminho da raiz deve ser
absoluto, terminar no nome do produto e respeitar as pastas protegidas.

O programa de instalação que chama essas funções e a remoção dos atalhos na desinstalação são
entregas seguintes da ADR 0029 (aceita).

## Prontidão do PowerShell

`ads-launcher --powershell-check` só lê o `PATH` e o sistema de arquivos. Imprime um JSON com `status`: `ready`, `store_alias_only` (todo `pwsh.exe` do `PATH` está em `WindowsApps` e não há PowerShell em `Program Files`) ou `not_found`. Sai com código 1 apenas em `store_alias_only`. Não instala nada nem altera o `PATH`. A correção está em [Codex no Windows](../../docs/tools.md#codex-no-windows-powershell-da-store-falha-no-sandbox).

O `--installer-apply --consent` roda a mesma conferência como passo `powershell_check`, depois das
pastas e antes de `tool_status:*`. O passo sempre termina `done`, com o `status` como `detail` no
[diário](#diário-de-instalação), e nunca falha a instalação. Em `store_alias_only`, o relatório traz
logo abaixo do passo a linha `warning: powershell_check: <mensagem> See <correção>.` e o código de
saída continua 0; `not_found` só fica no diário. O `--dry-run` lista o passo como `would_run` sem
conferir nada. Na [retomada](#retomada), o passo concluído sai como `already_done` sem conferir de
novo nem repetir o aviso; depois de corrigir, confira com `--powershell-check`. O plano e a
aplicação da desinstalação aceitam o passo no diário sem nada a remover.

## Diagnóstico da instalação

`ads-launcher --doctor` imprime, só para leitura, um JSON com a versão instalada, o estado do ponteiro de versão atual (inclusive quando ele nomeia uma versão que não está instalada), a versão anterior que um rollback restauraria, as pastas de instalação, de trabalho e de perfis, os atalhos registrados, se existem e se o destino deles existe (o destino só é lido no Windows), o resultado da conferência do PowerShell (a de `--powershell-check`) e o estado do cofre, que o lançador não sonda (`not_probed`). Sai com 0 e não grava nada em disco. Os campos estão em [docs/installer.md](../../docs/installer.md).
