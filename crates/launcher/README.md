# ads-launcher

Supervisor dos processos locais de uma instalação.

O [roteiro de instalação limpa](../../docs/clean-pc-test.md#iniciar-e-consultar-a-saúde-do-daemon) descreve a partida de teste com `--check-ready`, o prazo e os códigos de saída.

Execute `ads-launcher [--config <arquivo>]` com os binários do daemon e do host
ao lado do lançador. Os programas e `control_dir` relativos partem da pasta
do executável. Com `--config`, só os caminhos `daemon_config` e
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

`ads-launcher --installer-plan` acrescenta ao relatório um passo `check_tool_status` por nome de
`first_run_tools`, depois dos passos de pasta. O passo só nomeia a ferramenta cujo status será
consultado: o plano não executa nenhum comando, não pede consentimento nem backup. O perfil
inicial é a pasta `profiles` de `apply_folders`.

| Chave de `defaults/installer.toml` | Padrão | Uso |
|---|---|---|
| `first_run_tools` | `["claude", "codex"]` | Ferramentas cujo status entra no plano. Nomes simples (a-z, 0-9, `-`, `_`), sem repetição; lista vazia desliga os passos. A sobreposição `installer.toml` da pasta de controle também a aceita. |

## Aplicação do plano do instalador

`ads-launcher --installer-apply --consent` cria pastas privadas em
`%LOCALAPPDATA%\<install_dir_relative>`: primeiro a pasta de instalação, depois cada pasta de
`apply_folders`, na ordem do plano. Sem `--consent` o comando recusa e não lê nem cria nada.
Só executa passos que não pedem backup; um passo que pede (organização de arquivos, se
habilitada) é pulado e relatado como `skipped_needs_backup`. Para no primeiro erro, sem rodar os
passos seguintes. É idempotente: pasta que já existe vira `already_done` e nada dentro dela é
alterado, exceto o [diário](#diário-de-instalação), que ganha uma linha por passo. Se o diário não
pode ser gravado (por exemplo, a pasta de instalação não pôde ser criada, o diário está
danificado ou está em uso por outro processo), o comando para e relata o erro do diário, e o
resultado daquele passo não fica registrado; a exceção, a descarga em disco que falha depois de a
linha ser gravada, está no [diário](#diário-de-instalação). Os atalhos e o pacote ainda não fazem
parte do plano. Este plano é próprio do comando e não é o de `--installer-plan`: usa só os padrões
embutidos, sem a sobreposição da pasta de controle, e não lê `dry_run` nem
`consent_before_creating_folders`.

| Chave de `defaults/installer.toml` | Padrão | Uso |
|---|---|---|
| `apply_folders` | `["private", "profiles"]` | Pastas privadas criadas, relativas à pasta de instalação, na ordem dada. |
| `apply_journal_file` | `installer-apply.jsonl` | Nome simples do arquivo do diário dentro da pasta de instalação. |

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
arquivo. `outcome` é `done`, `already_done`, `skipped_needs_backup` ou `failed`; em falha,
`detail` traz o motivo, que pode conter o caminho absoluto e texto do sistema.
O diário fica na pasta do usuário e nunca guarda segredos.

`completed` devolve os passos cujo resultado mais recente é `done` ou `already_done`; um passo que
depois falhou ou foi pulado volta a ficar pendente. `remaining` devolve, na ordem do plano, só os
passos ainda não concluídos. Arquivo ausente ou vazio significa nenhum passo concluído. O
`--installer-apply` já grava o diário, mas ainda não usa `remaining` para pular passos: hoje
confere cada pasta de novo.

A leitura e o anexo falham, sem ignorar linha e sem alterar o arquivo, se ele for de outra conta
ou der acesso a ela, tiver linha corrompida ou incompleta (como a de uma gravação interrompida),
desfecho desconhecido ou versão de esquema desconhecida ou ausente. Um diário gravado antes de as
linhas terem `schema_version` é recusado assim. Para recomeçar, mova o arquivo para outro lugar:
todos os passos voltam a ficar pendentes.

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

A conferência ainda não está ligada à troca de versão. A consulta de saúde e a confirmação do
commit dependem de um contrato ainda ausente no daemon. A troca de versão e o rollback ficam
para a entrega de atualização da
[ADR 0015](../../docs/adr/0015-ci-built-artifact-with-verified-self-update.md).
