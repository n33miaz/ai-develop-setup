# Registro de riscos

Cada risco conhecido do produto, com dono, teto e plano B (P5, ver [AGENTS.md](../AGENTS.md)). Este arquivo não repete os detalhes: aponta para onde a mitigação está escrita ou implementada.

Estado da mitigação, em cada risco:

- **implementada e testada**: há código em `develop` e um teste ou um job de CI que a cobra;
- **decidida, não implementada**: há ADR ou Schema, e nenhum código a aplica ainda;
- **ausente**: nem decisão nem código.

"Teto" é o parâmetro que limita o pior caso, quando existe. "Não definido" quer dizer que ainda não há parâmetro.

## Resumo

| Risco | Dono | Estado da mitigação |
|---|---|---|
| [Ação destrutiva fora do escopo](#ação-destrutiva-fora-do-escopo) | portão de ações e executor de arquivos | implementada e testada; ligada só na biblioteca do daemon, com itens da #26 abertos |
| [Troca no disco durante a execução](#troca-no-disco-durante-a-execução) | executor de arquivos | implementada e testada, com limites escritos |
| [Salvamento do editor perdido na lista do dono](#salvamento-do-editor-perdido-na-lista-do-dono) | caixa de entrada do dono (`tools/inbox.py`) | parcial: janela mínima restante, sem coordenação com o editor |
| [Notificação da caixa de entrada perdida ou repetida](#notificação-da-caixa-de-entrada-perdida-ou-repetida) | caixa de entrada do dono (`tools/inbox.py`) | parcial: uma por dia testada; o Windows não confirma a exibição |
| [Tarefa agendada da caixa de entrada parada ou indesejada](#tarefa-agendada-da-caixa-de-entrada-parada-ou-indesejada) | caixa de entrada do dono (`tools/inbox.py`) | parcial: testada com o Agendador simulado |
| [Contagens da caixa de entrada desatualizadas no painel](#contagens-da-caixa-de-entrada-desatualizadas-no-painel) | caixa de entrada do dono (`tools/inbox.py`) | parcial: contagem antiga só some depois do teto |
| [Licença de execução usada duas vezes](#licença-de-execução-usada-duas-vezes) | portão, executor e armazenamento | implementada e testada com o `EventLog` ancorado; execução pela API local pendente |
| [Desinstalação depende de transação do NTFS](#desinstalação-depende-de-transação-do-ntfs) | lançador e pasta privada | implementada e testada: sem suporte, nada é removido; volumes reais sem teste |
| [Perda de sessões de terminal](#perda-de-sessões-de-terminal) | host de terminais | implementada e testada; host supervisionado pelo [lançador](../crates/launcher/README.md) |
| [Terminal web quebrado no navegador](#terminal-web-quebrado-no-navegador) | interface, daemon e host de terminais | parcial: teste com navegador real no Linux; Windows e macOS sem cobertura no CI |
| [Outro usuário da máquina alcança as sessões](#outro-usuário-da-máquina-alcança-as-sessões) | host de terminais e daemon | implementada e testada no Windows; teste com duas contas ausente |
| [Credencial de CLI de IA vaza para o processo filho](#credencial-de-cli-de-ia-vaza-para-o-processo-filho) | adaptadores de ferramenta e host | parcial: filtro do ambiente implementado |
| [Programa ou pasta configurados por um link](#programa-ou-pasta-configurados-por-um-link) | adaptadores de ferramenta | implementada e testada; a abertura usa o caminho resolvido |
| [Página ou programa local comanda os terminais](#página-ou-programa-local-comanda-os-terminais) | daemon (API local) | implementada e testada; ADR aceita; conferência manual da porta da interface |
| [Outro usuário ocupa a porta da interface](#outro-usuário-ocupa-a-porta-da-interface) | daemon e interface | parcial: endereço e origens testados; propriedade da porta conferida à mão |
| [Origem da WebView compartilhada no Windows](#origem-da-webview-compartilhada-no-windows) | casca e daemon | implementada e testada |
| [Outra conta ocupa a porta do daemon após a saída](#outra-conta-ocupa-a-porta-do-daemon-após-a-saída) | casca e daemon | implementada e testada; janela indisponível até o reinício do daemon |
| [Outra conta ocupa vagas de autenticação pendente](#outra-conta-ocupa-vagas-de-autenticação-pendente) | daemon (API local) | parcial: teto e expulsão testados; sem limite por conta |
| [Outra conta comanda o lançador pela pasta de controle](#outra-conta-comanda-o-lançador-pela-pasta-de-controle) | lançador e pasta privada | implementada e testada; outra conta simulada nos testes |
| [Dado sensível em claro no disco](#dado-sensível-em-claro-no-disco) | armazenamento | parcial: `data` dos eventos cifrado no banco e testado; chave no cofre do Windows |
| [Perda do estado local](#perda-do-estado-local) | armazenamento | parcial: abertura recusa arquivo corrompido sem alterá-lo; backup ausente |
| [Atualização ruim instalada](#atualização-ruim-instalada) | lançador | parcial: assinatura, atualização, rollback e, no Windows, conferência do daemon depois da troca implementados; conferência do commit esperado, prova de 10 minutos e publicação assinada pendentes |
| [Package file replaced during verification](#package-file-replaced-during-verification) | launcher | partial: size and digest checks; metadata check and open are separate |
| [Elevação de privilégio](#elevação-de-privilégio) | lançador e daemon | parcial: recusa de sessão elevada no Windows |
| [Exposição pelo transporte remoto](#exposição-pelo-transporte-remoto) | relé e sessão cifrada | decidida, não implementada |
| [Cliente remoto adulterado pelo Worker](#cliente-remoto-adulterado-pelo-worker) | relé e interface remota | ausente (ADR 0023 aceita, não implementada) |
| [Comando remoto repetido ou de aparelho indevido](#comando-remoto-repetido-ou-de-aparelho-indevido) | núcleo e sessão cifrada | decidida (ADR 0023 aceita), não implementada |
| [Tráfego do relé guardado para decifrar depois](#tráfego-do-relé-guardado-para-decifrar-depois) | relé e sessão cifrada | decidida (ADR 0023 emendada), não implementada |
| [Suspensão de conta por uso automatizado de CLI](#suspensão-de-conta-por-uso-automatizado-de-cli) | adaptadores e política de troca de conta | decidida, não implementada |
| [Login sem chave do Console desfaz os perfis do Claude](#login-sem-chave-do-console-desfaz-os-perfis-do-claude) | mantenedor e adaptador Claude | só regra escrita |
| [Isolamento falso entre perfis do Codex](#isolamento-falso-entre-perfis-do-codex) | mantenedor e adaptador Codex | ausente; teste na máquina pendente |
| [Pasta de perfil lida ou alterada pelo produto](#pasta-de-perfil-lida-ou-alterada-pelo-produto) | núcleo (ligação ao perfil) e coletores | decidida, não implementada |
| [Chave passa na frente do login do perfil](#chave-passa-na-frente-do-login-do-perfil) | adaptadores de ferramenta | parcial: filtro do ambiente do pai |
| [Gasto de IA sem teto](#gasto-de-ia-sem-teto) | núcleo (orçamento) | parcial |
| [Reserva de gasto presa por falha no transporte](#reserva-de-gasto-presa-por-falha-no-transporte) | adaptador de API | parcial: a guarda em uso retém o valor no mês; sem registro de uso |
| [Teto mensal recomeça a cada partida do daemon](#teto-mensal-recomeça-a-cada-partida-do-daemon) | daemon e adaptador de API | aberto: sem livro-caixa; adaptador desligado e sem comando na API local |
| [Texto de ferramenta tratado como instrução](#texto-de-ferramenta-tratado-como-instrução) | núcleo e adaptadores | só regra escrita |
| [Gravador de sessões com contexto injetado ou misturado](#gravador-de-sessões-com-contexto-injetado-ou-misturado) | núcleo | parcial: política e gravador testados; gravador desligado por padrão |
| [Bloco de instruções na pasta da ferramenta](#bloco-de-instruções-na-pasta-da-ferramenta) | mantenedor e `ads-adapter-fs` | parcial: ensaio e aplicação implementados e testados; comando e confirmação pendentes |
| [Compactação de saída nas configurações do agente](#compactação-de-saída-nas-configurações-do-agente) | mantenedor e `ads-adapter-fs` | parcial: `enable`, `record-sizes`, `undo` e hook implementados e testados; conferência em sessão real e medição pendentes |
| [Instruções de agente sobrepostas ou ignoradas](#instruções-de-agente-sobrepostas-ou-ignoradas) | mantenedor | parcial |
| [Segredo ou dado pessoal no repositório público](#segredo-ou-dado-pessoal-no-repositório-público) | mantenedor e CI | parcial |
| [Dependência com licença incompatível](#dependência-com-licença-incompatível) | mantenedor e CI | implementada e testada |
| [Cadeia de suprimento do CI e das dependências](#cadeia-de-suprimento-do-ci-e-das-dependências) | mantenedor e CI | parcial |
| [Código `unsafe`](#código-unsafe) | crates com exceção | implementada e testada |
| [Compatibilidade dos contratos da fila contínua](#compatibilidade-dos-contratos-da-fila-contínua) | núcleo e contratos | parcial: leitura das versões preservada; regra das marcas combinantes pendente |
| [Perda do contexto de admissão da fila](#perda-do-contexto-de-admissão-da-fila) | núcleo e produtor da fila | parcial: filas novas gravam a política; fila sem ela admite com a embutida |
| [Stream da fila no teto de eventos](#stream-da-fila-no-teto-de-eventos) | armazenamento e produtor da fila | implementada e testada; aviso na interface pendente |
| [Memória da leitura do stream da fila](#memória-da-leitura-do-stream-da-fila) | armazenamento e produtor da fila | parcial: sem medição |
| [Carimbo adiantado aceito no replay da fila](#carimbo-adiantado-aceito-no-replay-da-fila) | produtor da fila | implementada e testada na admissão ao vivo; reancoragem sem comando no daemon |

## Arquivos e ações destrutivas

### Ação destrutiva fora do escopo

- **Descrição.** Um agente pede para apagar, mover ou sobrescrever algo fora da pasta de trabalho, uma pasta protegida (raiz, pasta do usuário, sistema) ou um repositório inteiro, por erro de texto, de caminho ou de plano.
- **Impacto.** Perda de dados do usuário sem volta.
- **Dono.** Portão de ações ([`crates/core`](../crates/core/README.md#portão-de-ações-destrutivas-srcgate)) e executor de arquivos ([`crates/adapters/fs`](../crates/adapters/fs/README.md)).
- **Teto.** `approval_item_limit` e `approval_byte_limit` (acima deles, aprovação), `quarantine_enabled` (apagar vira mover para a quarentena) em [`defaults/action-gate.toml`](../defaults/action-gate.toml); `definitive_delete` em [`defaults/fs-executor.toml`](../defaults/fs-executor.toml).
- **Mitigação existente (implementada e testada).** O portão normaliza o caminho só por texto, nega pastas protegidas, raiz de trabalho, raízes permitidas e repositórios, exige aprovação acima dos limites e reescreve apagar como quarentena ([regras](../crates/core/README.md#regras)); a aprovação vale só para o `plan_hash` do plano julgado ([máquina de estados](../crates/core/README.md#máquina-de-estados)). A composição do daemon tira a raiz dos parâmetros de abertura da sessão e vincula a política a todos os apelidos de pasta de trabalho. Isso protege as quarentenas dos demais apelidos. Ela também vincula o estado do próprio produto ao log que o portão grava (`audit::open_product`): o banco de auditoria com seus arquivos `-wal`, `-shm` e `-journal`, a pasta do cofre e da trava e a pasta da trava do lançador, na grafia configurada, na resolvida no disco e na de cada link do caminho. Alvo que é um deles, fica dentro ou contém um é sempre negado (`protected.product_data`), mesmo dentro de uma pasta de trabalho, por curinga ou com a quarentena desligada, e o executor nega de novo uma licença emitida sem essa proteção; link sem destino recusa a abertura, e o portão recusa um log de outro estado. O executor abre por identificador sem seguir link, registra os repositórios encontrados no plano, inclusive pelo alcance de curingas, e confere os fatos novamente ao executar. Só move ou apaga o que levantou ([o que é conferido](../crates/adapters/fs/README.md#o-que-é-conferido-antes-da-primeira-alteração)). Testes em `crates/core/tests/gate_*.rs`, `crates/adapters/fs/tests/` e na composição do daemon (`crates/daemon/src/audit_tests.rs`, com junções no Windows); os jobs `rust` e `fs-windows` do CI rodam os dois primeiros, e `rust` e `pty-windows` rodam os do daemon.
- **Plano B.** Quarentena com [restauração](../crates/adapters/fs/README.md#restauração); execução que para diz exatamente o que mudou ([falha no meio](../crates/adapters/fs/README.md#falha-no-meio-e-recuperação)).
- **Quarentena e raiz de trabalho declarada (fechado).** O plano usa a pasta configurada da sessão. O diário recusa ações de outra raiz e o executor confere os fatos de repositório novamente antes de agir.
- **Mudança de política com ação gravada.** O diário reconstrói o estado com o veredito autenticado e permite registrar o resultado de uma ação iniciada. Uma divergência antes da concessão de aprovação ou do início gera uma recusa gravada. Para prosseguir sob a política vigente, o operador cria outro plano. Os testes cobrem a recusa de uma ação aprovada e a gravação do resultado após reabrir o diário ancorado.
- **Custo da classificação.** O portão limita o trabalho de comparação de alvos e de montagem de entradas no destino. A reescrita para quarentena usa o mesmo orçamento do plano pedido. Um plano acima do [teto de classificação](../crates/core/README.md#regras) é recusado antes de entrar no diário. Se os repositórios encontrados no disco esgotarem o orçamento durante a execução, o adaptador para antes da primeira alteração. Dividir o lote reduz o trabalho. Os testes cobrem o esgotamento do teto e uma ida à quarentena de 10 mil alvos.

- **Decisão de ligar o executor.** `SessionGate::execute` liga o portão ao executor de arquivos antes de fechar todos os itens da issue #26, que pedia o contrário. O portão confere a ordem dos instantes de eventos novos com tolerância configurável. Na leitura do histórico autenticado, um recuo acima da tolerância vigente pode gerar aviso na consulta. O resultado da execução pode ser registrado com um carimbo válido. A confiabilidade do relógio que fornece os instantes e os pré-requisitos de execução continuam pendentes. É aceitável porque a ligação existe só como biblioteca Rust: o executável do daemon não liga nenhuma operação de arquivo à API local (os comandos `organize.plan` e `organize.apply` existem, sem o serviço), então nenhum cliente dele alcança a ação destrutiva. Expor a ação pela API depende de fechar esses itens ou de nova decisão registrada ([portão do núcleo](../crates/core/README.md#máquina-de-estados)).
- **O que falta.** O executável ainda não liga operações de arquivo à API local. Curinga, `fs.overwrite`, `fs.clean_untracked` e mover para fora da quarentena são recusados por falta de definição ([o que não é executado](../crates/adapters/fs/README.md#o-que-não-é-executado)). A purga de leva com repositório é negada, e ainda falta definir como esvaziá-la. A proteção de quarentenas de outros projetos depende dos apelidos que permanecem configurados. Um caminho protegido escrito em outra forma Unicode não é reconhecido pelo texto; só o executor, no disco, o alcança.

### Troca no disco durante a execução

- **Descrição.** Outro processo troca uma pasta por um link, renomeia ou substitui uma entrada entre a conferência e a operação.
- **Impacto.** A operação age sobre outro objeto, inclusive fora da cerca.
- **Dono.** Executor de arquivos.
- **Teto.** `definitive_delete = "contained"` (padrão) ou `"isolated"` (compatibilidade): no Linux nenhum apagar definitivo.
- **Mitigação existente (implementada e testada).** Identificadores abertos em vez de caminhos, pastas seguradas no lugar no Windows, conferência de identidade e tamanho, mover sem substituir; o que é garantido para cada tipo de adversário está no [Modelo de ameaça](../crates/adapters/fs/README.md#modelo-de-ameaça). Testes em `tests/review_*.rs`, `tests/contain.rs` e `tests/settle.rs` do crate.
- **Plano B.** No Linux, usar quarentena e restauração: o executor recusa a exclusão definitiva, inclusive a purga da quarentena. Os testes `by_default_nothing_is_removed_for_good_where_folders_cannot_be_held` e `isolated_requires_the_same_containment_as_the_default`, em `tests/contain.rs`, verificam a recusa sem alterações no disco. Quando a chegada não confere, o passo sai "não verificado"; nada é apagado nem sobrescrito por esses caminhos.
- **O que falta.** Escritor concorrente depois da última conferência, contenção de quarentena e restauração contra processo hostil, montagem real e corte de energia real sem teste, letra de unidade remapeada, caminhos longos e arquivo em uso sem teste. Ver [Deliberadamente fora](../crates/adapters/fs/README.md#deliberadamente-fora).

### Salvamento do editor perdido na lista do dono

- **Descrição.** O editor do dono não participa da trava da caixa de entrada. Se ele salva entre a última conferência e a troca atômica da lista, a troca sobrescreve esse salvamento.
- **Impacto.** Perde-se a edição feita nessa janela (marcação, texto ou linha nova); o armazenamento JSON e as demais linhas ficam íntegros.
- **Dono.** Caixa de entrada do dono ([`docs/inbox.md`](inbox.md#proteções)).
- **Teto.** Uma edição por troca, e só se o salvamento cair entre a conferência e a troca (milissegundos); `sync.write_attempts` limita as renderizações refeitas.
- **Mitigação existente (implementada e testada).** Troca por arquivo temporário sob trava do sistema operacional; conferência do conteúdo imediatamente antes da troca e nova renderização se ele mudou (`test_owner_save_during_a_render_is_not_overwritten`).
- **Plano B.** O dono refaz a edição perdida a partir do editor (histórico de desfazer) e roda `inbox.py render`; antes de apontar a ferramenta para um arquivo existente, copiá-lo.
- **O que falta.** Fechar a janela exige que todos os escritores usem o mesmo protocolo; não há como fazer a troca condicional num arquivo que um editor comum grava.

### Notificação da caixa de entrada perdida ou repetida

- **Descrição.** O Windows aceita a notificação sem confirmar que ela apareceu: o modo Não incomodar pode escondê-la. No sentido oposto, se o envio passa do tempo limite ou o processo morre depois de mostrar a notificação e antes de gravar o dia, a execução seguinte avisa de novo.
- **Impacto.** Um item urgente só é visto ao abrir a lista, ou o dono vê o mesmo aviso mais de uma vez.
- **Dono.** Caixa de entrada do dono ([`docs/inbox.md`](inbox.md#notificação-diária)).
- **Teto.** Um envio confirmado por dia; `notify.timeout_seconds` limita cada envio. Repetição só nas falhas descritas acima, no máximo uma por execução do comando.
- **Mitigação existente (implementada e testada).** Trava própria e registro atômico do dia, com teste de gravação antes do envio; notificações desligadas no Windows contam como falha e deixam o dia livre. Os testes usam um remetente falso; a exibição real não é testada.
- **Plano B.** `notify.toast = "off"` desliga o aviso; a lista e o bloco de `handoff` continuam mostrando os urgentes.
- **O que falta.** Confirmação de exibição e identidade própria do aplicativo na notificação.

### Tarefa agendada da caixa de entrada parada ou indesejada

- **Descrição.** A execução sem janela falha sem aviso (clone ou Python movido, configuração inválida), ou a tarefa fica registrada depois de o dono deixar de usar a caixa.
- **Impacto.** Itens com condição não fecham e o aviso diário não sai; ou um processo roda sem necessidade.
- **Dono.** Caixa de entrada do dono ([`docs/inbox.md`](inbox.md#tarefa-agendada)).
- **Teto.** Uma execução por vez, a cada `schedule.interval_minutes`, encerrada após `schedule.time_limit_minutes`.
- **Mitigação existente (implementada e testada).** Só `schedule register --yes` cria a tarefa; tarefa alheia de mesmo nome não é tocada; a definição anterior é salva antes de trocar ou remover.
- **Plano B.** `schedule remove --yes`, ou desativar a tarefa no Agendador de Tarefas.
- **O que falta.** Registro real no Windows sem teste automatizado e registro das falhas das execuções sem janela.

### Contagens da caixa de entrada desatualizadas no painel

- **Descrição.** O painel mostra o arquivo de contagens gravado pelos comandos da caixa de entrada. Ele fica para trás quando a lista é editada à mão, quando a execução agendada para, ou quando o armazenamento muda de lugar e `inbox_counts_file` não.
- **Impacto.** A tela mostra números antigos ou nenhum número, e um item novo ou vencido pode passar despercebido.
- **Dono.** Caixa de entrada do dono ([`docs/inbox.md`](inbox.md#contagens-no-painel)).
- **Teto.** `inbox_counts_max_age_minutes` ([`defaults/daemon.toml`](../defaults/daemon.toml)) limita a idade de uma contagem exibida.
- **Mitigação existente (implementada e testada).** A tela mostra o horário da contagem; sem arquivo, com arquivo fora do contrato ou com contagem mais antiga que o teto, mostra o texto de indisponível.
- **Plano B.** Rodar um comando da caixa que grava as contagens, como `inbox.py render`; depois de mover o armazenamento, ajustar `inbox_counts_file`. A lista continua sendo a referência.
- **O que falta.** Atualizar as contagens assim que a lista é editada à mão e avisar quando o caminho configurado não é o do armazenamento em uso.

### Licença de execução usada duas vezes

- **Descrição.** A mesma aprovação ou a mesma licença executa a ação mais de uma vez, por repetição, por reinício ou por dois executores.
- **Impacto.** A ação roda de novo sobre um disco que já mudou.
- **Dono.** Portão, executor e armazenamento.
- **Teto.** Um início por ação e uma ação por aprovação. O tempo de espera pelo lock é `busy_timeout_ms`.
- **Mitigação existente.** Dentro de um processo, nem a ação nem a licença podem ser copiadas e o `replay` recusa log com `action.started` repetido ([máquina de estados](../crates/core/README.md#máquina-de-estados)); o executor exige que o diário registre o consumo antes de tudo e lembra as licenças recebidas (`E_FS_PERMIT_REUSED`); a pasta da ação na quarentena é criada de forma exclusiva ([entrada do executor](../crates/adapters/fs/README.md#entrada)).
- **Plano B.** A quarentena deixa marca no disco que recusa a repetição.
- **Mitigação no log.** O [diário do portão](../crates/storage/README.md#diário-do-portão) verifica a cadeia HMAC antes de confiar em colisões, confirma a gravação antes de entregar a licença e bloqueia a reexecução após reinício. Isso vale para o `EventLog` ancorado: `StartedExecution` prova só que `GateJournal::append` devolveu `Ok`, e a durabilidade é a da implementação do traço, que é público. O caminho `Executor::execute` com um `Journal` fornecido pelo chamador continua com a garantia desse diário. Os testes cobrem corrida entre conexões, abandono de uma licença já gravada, segundo início e aprovação de outra ação com `seq` livre, remoção do início gravado e alteração de um registro com conexão aberta.
- **Custo.** Uma verificação completa da cadeia por transição do portão, sob o lock de escrita, duas por execução; linear no número de linhas do log ([diário do portão](../crates/storage/README.md#diário-do-portão)).
- **O que falta.** Medir a latência em históricos grandes, definir um teto para o log e expor a execução na API local. Uma queda entre a atualização da âncora e o commit pode bloquear o banco até a [recuperação confirmada](../crates/storage/README.md#âncora-no-cofre); isso vale também para o fechamento das ações abertas na partida, que roda a cada início e só publica a âncora quando grava. Depois de um início confirmado, o operador confere o disco e prepara outra ação com nova decisão se ainda houver trabalho.

### Desinstalação depende de transação do NTFS

- **Descrição.** No Windows, a desinstalação e a limpeza da montagem de conferência na retomada de uma instalação removem cada entrada pelo identificador conferido, dentro de uma transação do NTFS (`CreateTransaction`, `CreateFileTransactedW`). A Microsoft marca essas transações como obsoletas e possivelmente indisponíveis em versões futuras; ReFS (inclusive Dev Drive), FAT, exFAT e unidades de rede não as oferecem nem sempre dão identificador de arquivo. No Unix não há como desvincular o objeto conferido.
- **Impacto.** Sem o suporte, a instalação não sai pelo produto e a retomada de uma ativação interrompida não termina. Nada é apagado: o risco é ficar travado, não perder dados.
- **Dono.** Lançador ([`crates/launcher`](../crates/launcher/README.md#layout-de-instalação-por-usuário-e-desinstalação)) e pasta privada (`crates/private-dir`, `RemovalTransaction`).
- **Teto.** Zero remoções sem transação. O dry-run e a desinstalação devolvem `Unsupported` antes da primeira remoção; a retomada confere o volume antes de criar a montagem e devolve `Unsupported` sem criar nada, a cada tentativa. Uma falha antes da confirmação da transação desfaz todas as remoções. A montagem de conferência tem nome fixo, então no máximo uma sobra por versão, que bloqueia a retomada e o dry-run até o dono movê-la.
- **Mitigação existente (implementada e testada).** Testes `unsupported_unlink_preserves_every_entry_and_offers_no_removal`, `retry_without_removal_support_refuses_before_staging_every_time`, `a_leftover_verification_folder_is_kept_until_moved_by_the_owner` e `moving_out_an_unactivated_version_lets_a_fresh_install_finish` em `crates/launcher/src/install_tests.rs`, com o desvinculamento sem suporte injetado em qualquer plataforma.
- **Plano B.** Opção segura sem transação: fazer backup e mover para fora da raiz `versions/<versão>` e `versions/.<versão>.pending` (retomada) ou a raiz inteira (desinstalação), sem apagar; a instalação nova não remove nada. Sem dry-run, o procedimento manual segue a ordem: backup, lista exata de origem e destino de cada movimento, confirmação do dono sobre essa lista e nova conferência dos caminhos imediatamente antes de mover qualquer coisa. Se as transações deixarem de existir, substituir a remoção por mover cada entrada conferida para uma quarentena no mesmo volume, pelo identificador aberto e sem substituir destino, sem afrouxar a conferência de identidade e hash.
- **O que falta.** Validar em volume real ReFS ou Dev Drive, FAT ou exFAT e unidade de rede (hoje só simulado por injeção), e acompanhar a disponibilidade das transações em versões novas do Windows.

## Terminais

### Perda de sessões de terminal

- **Descrição.** Atualizar, reiniciar ou derrubar o núcleo encerra as sessões de terminal em andamento ou perde parte da saída.
- **Impacto.** Trabalho de agente interrompido; saída perdida.
- **Dono.** Host de terminais ([`crates/ptyhost`](../crates/ptyhost/README.md)) e o cliente dele no [daemon](../crates/daemon/README.md).
- **Teto.** `replay_capacity_bytes`, `subscriber_queue_chunks`, `max_sessions` e `max_frame_bytes` em [`defaults/ptyhost.toml`](../defaults/ptyhost.toml).
- **Mitigação existente (implementada e testada).** Processo separado ([ADR 0003](adr/0003-separate-pty-host-process.md)) com anel de replay numerado: quem reconecta retoma pelo `seq`, sem buraco e sem duplicata, e pedido fora do anel volta erro com o limite ([regras do replay](../crates/ptyhost/README.md#regras-do-replay)). Testes `client_dropped_twenty_times_loses_and_repeats_nothing`, `real_terminal_survives_twenty_client_drops_without_losing_a_byte` e os 20 ciclos de ConPTY (`twenty_cycles_leave_no_process_and_no_handle`) no job `pty-windows`. Na API local, a preparação que vence após uma abertura confirmada preserva a vaga até o host confirmar a limpeza. O descarte por cota de uma espera acorda o assinante ocioso e encerra só a assinatura dessa encarnação. No Windows, uma sessão cujo shell sai deixando vivo um filho num console próprio, dentro do job, não deixa processo depois da devolução automática da vaga (`ended_session_leaves_no_child_behind_on_windows`). Ao reiniciar, o daemon retoma a sessão da tarefa que estava em `running` ou, sem resposta do host em `host_confirm_seconds`, cancela a tarefa sem gastar tentativa; a sessão que reaparece é fechada antes de a fila iniciar outra (`a_host_back_after_the_deadline_closes_the_old_session_first`). Os limites estão no [README do daemon](../crates/daemon/README.md).
- **Plano B.** Condição de reversão da ADR 0003; para o PTY no Windows, ConPTY direto.
- **O que falta.** Reassumir a supervisão do host após `stop` segue pendente no [lançador](../crates/launcher/README.md). Os limites de desligamento, criação de processos e conexões estão no [README do host](../crates/ptyhost/README.md#limites-conhecidos). Ao reiniciar, o daemon só retoma a sessão da tarefa em execução da fila; as demais sessões antigas não são adotadas.

### Terminal web quebrado no navegador

- **Descrição.** Uma mudança na interface, no daemon ou no host de terminais quebra a conexão, a entrada ou a saída do terminal no navegador, mesmo com os testes de cada parte passando.
- **Impacto.** Terminal inutilizável, ou bytes errados enviados à ferramenta ao digitar ou colar.
- **Dono.** Interface, daemon e host de terminais.
- **Teto.** Não se aplica.
- **Mitigação existente (implementada e testada).** O job `browser-terminal` do CI compila `ads-ptyhost` e `ads-daemon` no Linux e roda [`web-terminal-browser.mjs`](../ui/tests/web-terminal-browser.mjs) com o navegador do runner: conexão pelo link do daemon, abertura de um processo substituto, bytes dos atalhos de colar e de interromper, cópia da seleção e os avisos de conexão perdida e de exemplo. Falha se não achar navegador e entra no `ci-ok` ([quando roda](../ui/README.md#teste-de-fumaça-do-terminal-no-navegador)).
- **Plano B.** Reverter a mudança que quebrou o terminal.
- **O que falta.** Windows (named pipe, ConPTY e Edge) e macOS (socket Unix com limite de caminho menor) não rodam esse teste no CI; no Windows ele roda à mão. Firefox e Safari não são exercitados. O teste usa o Vite de desenvolvimento, não o bundle publicado nem a janela da casca, um processo substituto no lugar de um CLI real e um daemon sem armazenamento. O navegador é o da imagem do runner, sem versão fixada. Em PRs, mudança fora dos filtros `ui` e `pty` não dispara o job; ele só roda no push na `develop`, depois da junção.

### Outro usuário da máquina alcança as sessões

- **Descrição.** Outra conta da mesma máquina, ou um serviço, conecta no canal do host e lê ou comanda os terminais.
- **Impacto.** Quebra do isolamento entre usuários (P3).
- **Dono.** Host de terminais e daemon.
- **Teto.** Não se aplica.
- **Mitigação existente (implementada e testada).** Named pipe com lista de acesso de uma entrada só, a do usuário, e recusa de subir se o nome já existe; socket Unix `0600` ([como roda](../crates/ptyhost/README.md#como-roda)). No Windows o cliente só entrega a conexão depois de confirmar que o pipe é servido pelo usuário atual, antes de enviar qualquer byte ([daemon](../crates/daemon/README.md)). Testes `pipe_grants_access_to_the_current_user_only` em `crates/ptyhost/src/channel.rs`, `crates/ptyhost/tests/pipe_owner.rs` (recusa e liberação dos handles com falhas repetidas das consultas reais) e `crates/daemon/tests/channel_owner.rs` (pela entrada pública, o servidor filho que fecha processo ou token aos outros não recebe o `host.hello`; o pipe do próprio usuário recebe um `host.hello` completo).
- **Plano B.** Não há.
- **O que falta.** O teste com duas contas que o P3 pede não roda sozinho: a recusa de um pipe de outro usuário é testada com identificadores sintéticos, com as consultas reais comparadas a outra identidade e com um servidor do mesmo usuário cujo processo ou token os outros não abrem; os casos com outra conta e com níveis de elevação diferentes são testes manuais, ignorados por padrão e ainda não rodados ([limites conhecidos](../crates/ptyhost/README.md#limites-conhecidos)). Fora do Windows o cliente não confere quem serve o socket. Um host elevado que dá o pipe ao grupo de administradores é recusado por um cliente não elevado do mesmo usuário; um cliente elevado aceita o host não elevado do mesmo usuário (o que o código decide, ainda não conferido na máquina).

### Credencial de CLI de IA vaza para o processo filho

- **Descrição.** Variáveis de autenticação do ambiente do usuário, ou arquivos de credencial de um CLI de IA, chegam a um processo que não deveria vê-los, ou são lidos pelo produto (C1).
- **Impacto.** Credencial exposta ou login do CLI alterado.
- **Dono.** Adaptadores de ferramenta e host de terminais.
- **Teto.** Não se aplica.
- **Mitigação existente.** [`child_env`](../crates/child-env/src/lib.rs) filtra o ambiente herdado com a lista comum `allow` e os padrões `deny` de [`[env]`](../defaults/harnesses.toml), para as duas ferramentas integradas. O processo filho vê só o `env` do pedido, nada herdado do host (testes `the_child_environment_is_exactly_what_the_spec_carries` e `child_sees_only_the_environment_of_the_spec`). O comando `session.open` da API local recusa `program`, `args`, `env` e `cwd` no Schema ([API local](../contracts/README.md#api-local)). Os erros do cliente do daemon não carregam ambiente (`errors_never_include_the_host_message_or_environment`).
- **Plano B.** Não há.
- **Mitigação existente (ambiente das ferramentas).** O filho recebe os nomes de `allow` e os valores de `env.set`. O lançador recusa credenciais conhecidas nas duas listas durante a carga, antes de preparar a abertura (`launcher_configuration_refuses_credentials_before_a_session_exists`). O teste `a_real_child_gets_exactly_the_allowed_names_and_the_set_values` executa um programa do sistema com o ambiente montado pelo núcleo e confere os nomes e valores recebidos. No Windows, a cópia do pai compara só ASCII. A recusa de duplicatas e a precedência de `env.set` usam uma comparação mais ampla, que também trata `ÄX` e `äx` como equivalentes.
- **O que falta.** Ainda falta o teste da regra C1 que compara o status do CLI antes e depois da sessão. Os padrões cobrem credenciais pelo nome, inclusive nomes genéricos de sessão como `APP_SESSION_ID`. Uma credencial sob um nome que escape dos padrões ainda pode passar se esse nome for incluído em `allow` ou `env.set`. Em Linux e macOS ainda falta verificar com um CLI real se a ferramenta e os programas que ela abre acham suas configurações sem `HOME`.

### Programa ou pasta configurados por um link

- **Descrição.** O programa ou a pasta de trabalho configurados são uma junção ou um link simbólico. As conferências da configuração leem só o texto; ao abrir a sessão, a busca segue o link.
- **Impacto.** Um link pode levar a outro programa, a uma pasta fora do local esperado, à raiz de um volume ou a um compartilhamento de rede.
- **Dono.** Adaptadores de ferramenta (`ads-core::tool_launch`).
- **Teto.** Não se aplica.
- **Mitigação existente.** Na abertura, o núcleo canonicaliza o caminho, recusa destinos de rede e prefixos de dispositivo no Windows, e recusa uma pasta de trabalho que resolva para a raiz. O programa deve resolver para um arquivo e a pasta para um diretório. O host recebe o caminho resolvido. Os testes em disco usam junções no Windows e links simbólicos nos demais sistemas.
- **Plano B.** Corrigir o caminho no arquivo de configuração se o destino for recusado.
- **O que falta.** O lançamento ainda usa caminhos. Uma entrada no caminho resolvido pode mudar entre a conferência e o uso pelo host. No Linux e no macOS uma montagem de rede (NFS, SMB) parece um caminho local e não é reconhecida. Passar o caminho resolvido quebra programas que dependem do nome com que são chamados (atalhos de gerenciadores de versão, `busybox`, atalhos de aplicativos da Microsoft Store no Windows); nesse caso, configure o programa real.

### Página ou programa local comanda os terminais

- **Descrição.** Uma página aberta no navegador (WebSocket não tem política de mesma origem), DNS rebinding, outro usuário da máquina ou outro programa conecta na API local em loopback.
- **Impacto.** Comando arbitrário num terminal do usuário com uma ferramenta de IA dentro.
- **Dono.** Daemon (API local).
- **Teto.** Prazo do `auth.hello` (padrão proposto 5 s).
- **Mitigação existente (implementada, ADR aceita).** [ADR 0020](adr/0020-local-api-authentication.md): porta efêmera em `127.0.0.1`, conferência de `Host` e `Origin`, token por execução entregue pelo fragmento e conferido em tempo constante, recusa de origem remota. Os testes em [`local_api.rs`](../crates/daemon/tests/local_api.rs) exercitam a autenticação, inclusive o prazo único. O Schema `urn:ads:command:auth.hello:1` existe.
- **Plano B.** Condição de reversão da ADR 0020.
- **O que falta.** A propriedade da porta da interface ainda exige [conferência manual](#outro-usuário-ocupa-a-porta-da-interface). O [README da interface](../ui/README.md) descreve o cliente.

### Outro usuário ocupa a porta da interface

- **Descrição.** Outra conta ocupa a porta de desenvolvimento da interface antes do servidor legítimo; sua página recebe o token no fragmento da URL impressa.
- **Impacto.** Controle das sessões do usuário, mesmo com a API escutando só em loopback.
- **Dono.** Daemon (entrega do token) e interface (servidor de desenvolvimento).
- **Teto.** Um token por execução; o alcance fica nas sessões dessa execução. Não há teto de dano dentro de um terminal autorizado, portanto não abrir a URL sem verificar a propriedade da porta.
- **Mitigação existente.** `ui_base_url` parametrizável em `defaults/daemon.toml`; `allowed_origins` vazio deriva somente a origem dessa URL. O Vite usa porta fixa e `strictPort` no desenvolvimento e na prévia, escutando em `127.0.0.1`; o `ui_base_url` padrão usa o mesmo endereço, e não `localhost`, para o navegador não tentar `[::1]:5173`, que outra conta pode ocupar sem colidir com o `strictPort`. Um teste compara os dois endereços. Só abrir depois de conferir que o processo que escuta é do próprio usuário. Configuração e igualdade exata das origens têm testes; a propriedade da porta da interface ainda depende da conferência manual.
- **Plano B.** Não abrir a URL quando a propriedade não puder ser confirmada; parar o daemon para invalidar o token e reiniciá-lo depois de resolver a ocupação da porta.
- **O que falta.** No desktop, a casca carrega o bundle local e recebe a credencial pelo pipe, sem usar a porta da interface. Servir a interface no navegador pela porta efêmera do daemon e o teste com duas contas no Windows continuam pendentes. Veja o [limite conhecido da ADR 0020](adr/0020-local-api-authentication.md#limite-conhecido).

### Origem da WebView compartilhada no Windows

- **Descrição.** Outros aplicativos Tauri e páginas locais podem usar `http://tauri.localhost`.
- **Impacto.** Usar essa origem como identidade da janela permitiria upgrades WebSocket de outras páginas.
- **Dono.** Casca e daemon.
- **Teto.** O listener desktop recusa qualquer `Origin`. Um cliente nativo ainda alcança o loopback e precisa do token da execução para comandar sessões.
- **Mitigação existente.** O Rust autentica pelo WebSocket, mantém o token fora do JavaScript e encaminha mensagens por IPC somente à janela principal. Como essa conferência olha a URL do documento principal e não a origem de quem chama, a política de conteúdo da janela proíbe frames e objetos incorporados, e um teste da configuração exige essa regra. Um teste confere a recusa de `http://tauri.localhost`.
- **Plano B.** Invalidar a credencial reiniciando o daemon. Se a restrição por janela falhar, suspender o modo desktop até corrigir a fronteira IPC.

### Outra conta ocupa a porta do daemon após a saída

- **Descrição.** Uma conta local pode ocupar a porta depois de o daemon encerrar, enquanto a janela ainda estiver aberta.
- **Impacto.** Indisponibilidade: com a credencial antiga, a janela não consegue abrir conexão, seja numa tentativa já em curso, seja ao recarregar a interface. Uma prova ausente ou inválida bloqueia novas aberturas até o fim dessa execução da casca.
- **Dono.** Casca e daemon.
- **Teto.** A casca só envia o token e a entrada do usuário se o servidor provar conhecer a credencial recebida pelo pipe, com uma prova vinculada à conexão. Um teste confirma que a porta reocupada não recebe mensagens da casca.
- **Plano B.** Quando o lançador consegue iniciar uma nova execução do daemon, ele substitui a janela, que recebe a porta e o token novos. Se ele desistiu ou o daemon não foi reiniciado, crie o arquivo `restart` na pasta de controle do [lançador](../crates/launcher/README.md). Abrir outro lançador não resolve: a trava da pasta de controle recusa a segunda instância.

### Outra conta ocupa vagas de autenticação pendente

- **Descrição.** Outra conta local pode manter conexões TCP abertas e renová-las para ocupar as vagas pendentes.
- **Impacto.** Novas conexões da interface podem falhar. As conexões já autenticadas têm vagas próprias.
- **Dono.** Daemon (API local).
- **Teto.** O padrão de `max_pending_auth` é 32 vagas, com o prazo de `auth_timeout_ms` por conexão, incluindo o handshake.
- **Mitigação existente.** O padrão de 32 exige mais sockets simultâneos para ocupar toda a fila. O limite conta tarefas, inclusive as que estão sendo expulsas, até terminarem. Com a fila cheia, a conexão mais antiga que ainda não concluiu o upgrade é expulsa e a nova entra quando a vaga volta: segurar as vagas com sockets crus exige abri-los sem parar. A espera entre falhas de aceitação permite que o serviço continue atendendo as conexões já autenticadas. Uma conexão que já fez upgrade conserva a vaga até autenticar ou vencer `auth_timeout_ms`, então a interface não é expulsa entre o upgrade e o `auth.hello`; se todas as vagas estiverem nessa fase, a conexão nova é recusada. Testes em `crates/daemon/tests/local_api.rs` (33ª conexão, conexão em autenticação preservada, recusa com todas em autenticação) e em `crates/daemon/src/api.rs` (teto que inclui as expulsas).
- **Plano B.** Ajustar `max_pending_auth` em `defaults/daemon.toml` ou na configuração local e reiniciar o daemon.
- **O que falta.** Quem renova sockets mais rápido do que a interface conclui o upgrade ainda pode expulsá-la antes dele; quem faz upgrade em todas as vagas e não manda `auth.hello` bloqueia conexões novas até `auth_timeout_ms` vencer, e precisa repetir isso a cada prazo. Não há limite por endereço nem por conta, porque em loopback todas as contas chegam de `127.0.0.1`. Um transporte restrito à conta do usuário permitiria separar as vagas no desktop. A entrega do token pelo pipe protege a credencial e a API ainda usa TCP em loopback.

### Outra conta comanda o lançador pela pasta de controle

- **Descrição.** Outra conta local cria os sinais `stop` ou `restart` na pasta de controle do lançador, troca a pasta ou um ancestral por um link, ou lê e altera a trava e o `state.json`.
- **Impacto.** Daemon, janela e lançador encerrados ou reiniciados por quem não é o usuário; estado da instalação lido por outra conta.
- **Dono.** Lançador ([`crates/launcher`](../crates/launcher/README.md)) e pasta privada (`crates/private-dir`).
- **Teto.** Um lançador por pasta de controle, pela trava do sistema operacional.
- **Mitigação existente (implementada e testada).** A pasta, a trava e o estado nascem acessíveis só pela conta atual; pasta ou trava existente com outro dono ou com acesso de outra conta é recusada antes de iniciar qualquer processo. Sinal de outro dono ou que dá acesso a outra conta fica no lugar, é ignorado e aparece em `last_error`; o sinal apagado é o mesmo arquivo conferido. Tudo é aberto relativo à pasta já conferida, sem seguir link ([README do lançador](../crates/launcher/README.md)). Testes `refuses_a_control_folder_other_accounts_can_use`, `refuses_a_lock_file_other_accounts_can_use`, `ignores_a_signal_file_owned_by_another_account`, `ignores_a_signal_file_other_accounts_can_use` e `removes_only_the_signal_it_checked` em `crates/launcher/src/supervisor_tests/control_folder.rs`, no job `launcher-windows`.
- **Plano B.** Apagar a pasta ou a trava recusada para o lançador recriá-la, ou restringi-la à conta do usuário.
- **O que falta.** No Windows, o sistema local e o grupo Administradores são tolerados na lista de acesso. A outra conta dos testes é uma identidade simulada; não há teste com duas contas reais. Programas da mesma conta do usuário criam sinais válidos.

## Estado local

### Dado sensível em claro no disco

- **Descrição.** Texto de terminal, prompts e caminhos gravados sem cifra, ou chave em arquivo.
- **Impacto.** Quem lê o disco lê o trabalho do usuário.
- **Dono.** Armazenamento ([`crates/storage`](../crates/storage/README.md)) e cofre ([`crates/adapters/vault`](../crates/adapters/vault/README.md)).
- **Teto.** Não se aplica.
- **Mitigação existente.** [ADR 0005](adr/0005-column-level-encryption.md): cifra autenticada por coluna, chave no cofre do sistema. A cifra (XChaCha20-Poly1305, com dados associados autenticados) está implementada e testada em `crates/storage/src/cipher.rs`, inclusive recusa de chave e de dados associados trocados e diagnóstico sem chave nem texto ([ADR 0021](adr/0021-storage-atomic-file-and-cipher.md), aceita). O log de eventos (`crates/storage/src/log.rs`) grava o `data` de todo evento cifrado, com as colunas em claro da linha como dados associados; o teste da ADR 0005 procura uma frase sentinela no banco, no `-wal` e no `-shm`, reabre e recusa chave errada (`crates/storage/src/event_log_tests/encryption.rs`). O executável no Windows abre o log para o diário do portão e a fila, com a chave no cofre. O anel de replay fica só em memória e o cliente do daemon não persiste saída nem tem telemetria ([daemon](../crates/daemon/README.md)).
- **Plano B.** Banco inteiro cifrado (condição de reversão da ADR 0005).
- **O que falta.** A composição recusa fila e aprovações se o cofre estiver indisponível ou se a plataforma não tiver suporte. A perda da chave ou das identidades bloqueia os controles de auditoria. O mantenedor do armazenamento restaura a chave e as identidades correspondentes e confere a abertura pelo diagnóstico de partida. O impacto fica restrito aos controles persistentes. O limite por entrada e a execução do teste local estão no [README do cofre](../crates/adapters/vault/README.md). Ficam em claro, por decisão da ADR 0005, `id`, `type`, `ts`, `stream`, `seq`, autor, `cause`, classe do dado, `action_id` e `approval_id` (os dois só nos eventos do portão, e o primeiro já está no nome do stream): revelam o ritmo de uso e os nomes dos streams.

### Perda do estado local

- **Descrição.** Banco local corrompido ou apagado.
- **Impacto.** Perda de auditoria, métricas e estado das tarefas.
- **Dono.** Armazenamento.
- **Mitigação existente.** A abertura confere o arquivo antes de tocá-lo e recusa arquivo estranho, mais novo, truncado ou corrompido sem alterar os bytes do banco nem do `-wal`, recusa `-journal` ou `-wal` sobrando que o SQLite desfaria ou apagaria e recusa WAL do produto em que o SQLite descartaria commits confirmados ([reparo manual](../crates/storage/README.md#reparo-de--journal-sobrando)); `synchronous = FULL`; as linhas e os registros de chaves ficam num arquivo só ([ADR 0021](adr/0021-storage-atomic-file-and-cipher.md), aceita). Testes em `crates/storage/tests/open.rs`. O log de eventos é só-anexo e encadeado: gatilhos recusam UPDATE, DELETE, substituição e salto de `seq` por stream, e `verify_chain` aponta a primeira linha alterada, forjada, fora de ordem ou faltando no meio, com a cadeia em HMAC de chave derivada da chave da cifra; a conexão do produto recusa DDL depois da migração (`crates/storage/src/event_log_tests/encryption.rs`).
- **Teto.** `inspection_max_bytes`, `integrity_check_on_open`, `max_event_bytes`, `read_page_limit` e `read_page_max_bytes` em [`defaults/storage.toml`](../defaults/storage.toml).
- **Plano B.** Restaurar uma cópia que corresponda à âncora ou usar a [recuperação confirmada](../crates/storage/README.md#âncora-no-cofre) após conferir a cadeia. Cofre inacessível ou divergência bloqueiam escrita.
- **Exposição da pasta de auditoria.** O daemon cria a pasta final com permissões da conta atual e recusa pastas existentes com acesso de terceiros, compartilhamentos de rede e destinos dentro de raízes de trabalho. A recusa ocorre antes da abertura do banco. Para retomar, use um local privado e siga a recuperação confirmada quando houver mudança de endereço. [Configuração e erros](../crates/storage/README.md#âncora-no-cofre).
- **O que falta.** Backup e restauração testada (P5). Quem escreve no arquivo pode remover os gatilhos e alterar linhas; sem a chave não recalcula a cadeia, e a abertura confere a âncora para detectar alterações no fim do log, nos registros de chaves e nos artefatos de handoff. A abertura também inspeciona o esquema e verifica a cadeia integralmente. Para recuperar, o dono roda `ads-daemon recover-audit`, que mostra o plano, e o aplica com `--confirm`.

## Atualização e privilégio

### Atualização ruim instalada

- **Descrição.** Uma versão juntada à `develop` (que é a produção) quebra o programa instalado, ou um binário adulterado é instalado.
- **Impacto.** Produto parado ou código não confiável rodando.
- **Dono.** Lançador ([`crates/launcher`](../crates/launcher/README.md)).
- **Teto.** Duas trocas por dia; prova de 10 minutos com volta em três quedas (ADR 0015).
- **Mitigação existente (parcial).** [ADR 0015](adr/0015-ci-built-artifact-with-verified-self-update.md): manifesto assinado e conferido com chave embutida, versão anterior guardada, volta para ela. Os Schemas `record.update-manifest` e `record.update-status` existem. Implementado e testado no lançador: `--installer-plan`, `--installer-apply` e `--update` recusam o pacote sem assinatura Ed25519 do manifesto que confira com a chave de lançamento, a de `manifest_public_key_file` ou `--public-key`, e recusam chave revogada ([assinatura do manifesto](../crates/launcher/README.md#assinatura-do-manifesto); testes em `crates/launcher/src/verify_tests.rs`). `--update --consent` instala a nova versão ao lado da anterior, troca o ponteiro `current` de forma atômica e restaura a anterior se a falha vier depois da troca ([atualização de versão](../crates/launcher/README.md#atualização-de-versão)); no Windows, inicia o daemon da versão nova sem abrir os dados do usuário e volta se ele não responder em 60 segundos ([ADR 0039](adr/0039-daemon-readiness-check-after-update.md)); `--rollback-apply --consent` volta o ponteiro à versão anterior ([rollback](../crates/launcher/README.md#rollback)). O workflow `package.yml` gera o artefato do pacote com o manifesto de atualização ([estado de cada fatia](installer.md#estado-de-cada-fatia)).
- **Plano B.** Suspender a atualização automática (condição de reversão da ADR 0015); rollback manual pelo lançador.
- **O que falta.** A chave pública de lançamento está publicada e embutida no lançador, mas ainda não há publicação assinada. O workflow manual `release-draft.yml` assina o manifesto e cria só rascunho ([Rascunho de versão](installer.md#rascunho-de-versão)), com a chave privada no ambiente `update-signing`, liberado só para a `develop` e lido só por jobs que não executam código do repositório. Se a chave privada vazar: apagar o segredo, gerar outra chave, listar a chave vazada em `revoked` de `defaults/release-keys.toml` e a nova em `trusted`, entregar essa lista por uma versão do lançador assinada por uma chave ainda confiável (lançadores já instalados continuam aceitando a chave vazada até receberem essa atualização) e refazer os rascunhos ainda não publicados. A conferência do daemon não abre o banco nem o cofre, então uma migração defeituosa só aparece no primeiro uso; fora do Windows ela não roda. Encerrar o lançador à força durante ela pode deixar o host de terminal da conferência rodando e a pasta `daemon-check-*` no disco. Faltam a conferência do commit esperado (a resposta do daemon ainda não o informa, então um pacote assinado com um daemon de outro commit passa), a prova de 10 minutos com volta automática em três quedas, o limite de duas trocas por dia e o uso do verificador na inicialização. Não há programa de instalação; a desinstalação é o comando `--uninstall`.

### Package file replaced during verification

- **Description.** A process with write access to the extracted package can replace a file between the verifier's metadata check and the subsequent open by path.
- **Impact.** The verifier may read a different object than the one it checked. Opening or reading a replacement can block package verification.
- **Owner.** Launcher ([`crates/launcher`](../crates/launcher/README.md)).
- **Limit.** `package_max_file_bytes` and `package_max_total_bytes` bound the bytes accepted for hashing. There is no time limit for opening or reading a file.
- **Existing mitigation (partial).** The verifier checks file types and SHA-256 digests against the manifest. Installation copies files through checked handles and verifies the staged copy before activation.
- **Fallback.** Stop the installation if the package may have changed. Re-extract a trusted copy into a private directory with no concurrent writers and verify it again before installing.
- **Remaining work.** Open package entries relative to checked directory handles and validate file metadata on the same handles used for hashing.

### Elevação de privilégio

- **Descrição.** O produto ganha direitos de administrador além do necessário, ou um núcleo comprometido se eleva.
- **Impacto.** Comprometimento da máquina.
- **Dono.** Lançador e daemon na partida. O auxiliar previsto na ADR 0009 responderia pela elevação por ação.
- **Teto.** Para o auxiliar previsto, lista fechada de verbos e uma confirmação do sistema por ação.
- **Mitigação existente (parcial).** No Windows, o [lançador](../crates/launcher/README.md) e o daemon recusam a partida antes de criar arquivos quando o dono padrão do token é diferente do usuário, como numa sessão elevada com dono Administradores. Os testes exercitam essa recusa com identidade simulada.
- **Plano B.** Reiniciar em sessão comum se a partida for recusada. Para uma ação que exige elevação, só mostrar o comando (condição de reversão da ADR 0009).
- **O que falta.** A elevação por ação e o auxiliar assinado previstos na [ADR 0009](adr/0009-elevation-by-uac-signed-broker-later.md).

## Remoto e provedores

### Exposição pelo transporte remoto

- **Descrição.** O relé vê texto em claro, guarda credencial, ou aceita comando não assinado.
- **Impacto.** Terminais comandados de fora da máquina.
- **Dono.** Relé ([`crates/adapters/relay`](../crates/adapters/relay/README.md)) e sessão cifrada ([`crates/e2e`](../crates/e2e/README.md)).
- **Teto.** `remote.transport = none` por padrão, decidido na ADR 0008; o parâmetro ainda não existe em `defaults/`.
- **Mitigação existente (decidida, não implementada).** [ADR 0008](adr/0008-relay-worker-as-first-remote-transport.md): cifra de ponta a ponta, comandos assinados pelo aparelho, relé na conta do próprio usuário. Schemas `relay.envelope` e `relay.device`; a API local recusa `origin: "remote"` (ADR 0020).
- **Plano B.** Trocar de transporte (condição de reversão da ADR 0008).
- **O que falta.** O adaptador do relé tem transporte por WebSocket e confere endereço e tamanho sem abrir o texto cifrado; faltam o relé publicado, a inscrição do aparelho e a ligação no daemon. A [sessão cifrada](../crates/e2e/README.md) ainda não tem acordo de chaves nem consumidor; a [chave estática da máquina](../crates/core/src/pairing_key.rs) já é criada e lida só no cofre do sistema.

### Cliente remoto adulterado pelo Worker

- **Descrição.** O Worker que serve a PWA (ADR 0008) é comprometido, por exemplo pela conta do provedor, e entrega ao celular um JavaScript adulterado.
- **Impacto.** O cliente adulterado lê o que decifra e assina comandos em nome do aparelho; a cifra de ponta a ponta não protege contra quem entrega o código do cliente.
- **Dono.** Relé e interface remota.
- **Teto.** `remote.transport = none` por padrão (ADR 0008). Não definido com o remoto ligado.
- **Mitigação existente.** Ausente. A [ADR 0023](adr/0023-remote-session-encryption.md) (aceita) registra o risco.
- **Plano B.** Desligar o transporte remoto e revogar todos os aparelhos no PC.
- **O que falta.** PWA instalada e fixada por versão, com conferência de integridade do pacote; confirmação no PC para ação destrutiva vinda do remoto; proteção da conta do Worker (segundo fator) no roteiro de instalação.

### Comando remoto repetido ou de aparelho indevido

- **Descrição.** Um comando assinado é reenviado, um QR de pareamento é fotografado, ou um aparelho roubado continua inscrito.
- **Impacto.** Comando executado de novo ou por quem não devia, num terminal do usuário.
- **Dono.** Núcleo (conferência de assinatura e inscrição) e sessão cifrada ([`crates/e2e`](../crates/e2e/README.md)).
- **Teto.** Validade proposta de 5 minutos para o código de pareamento e de 60 segundos para o comando; número máximo de aparelhos configurável ([ADR 0023](adr/0023-remote-session-encryption.md), aceita).
- **Mitigação existente (decidida, não implementada).** O Schema `command.request` já exige `device_id`, assinatura, `nonce`, `counter` e `expires_at` para origem remota; a ADR 0023 define código de uso único confirmado no PC, passkey conferida pelo núcleo dentro do canal e revogação no PC.
- **Plano B.** Revogar o aparelho; desligar o transporte remoto.
- **O que falta.** Biblioteca, uso por WASM e conta do Worker aguardam decisão do mantenedor; persistência do contador antes de executar; vetores de teste comuns ao PC e ao celular.

### Tráfego do relé guardado para decifrar depois

- **Descrição.** Quem opera ou compromete o relé guarda os envelopes cifrados hoje e os decifra no futuro com um computador quântico ("guardar agora, decifrar depois"). O [NIST IR 8547](https://csrc.nist.gov/pubs/ir/8547/final) descontinua ECDH depois de 2030 e o proíbe depois de 2035.
- **Impacto.** Conteúdo das sessões remotas de terminal exposto retroativamente.
- **Dono.** Sessão cifrada ([`crates/e2e`](../crates/e2e/README.md)).
- **Teto.** `remote.transport = none` por padrão (ADR 0008). Sem a troca híbrida, o tráfego guardado durante o uso fica exposto.
- **Mitigação existente (decidida, não implementada).** [ADR 0023](adr/0023-remote-session-encryption.md) (emendada): handshake híbrido X25519 + ML-KEM-768, com recusa de par só clássico. Assinaturas Ed25519 dos comandos ficam como estão (validade curta, nada a guardar).
- **Plano B.** Desligar o transporte remoto e reinscrever os aparelhos com outra biblioteca ou composição, conforme a condição de reversão da ADR 0023.
- **O que falta.** Escolher a biblioteca e verificar compilação para WASM, tamanho, licença, auditoria e o conjunto exato X25519 + ML-KEM-768; testes do handshake híbrido e da recusa de par só clássico.

### Suspensão de conta por uso automatizado de CLI

- **Descrição.** Uso automatizado de uma CLI de IA fora dos termos do fornecedor, inclusive troca automática entre contas de assinatura.
- **Impacto.** Conta do usuário suspensa.
- **Dono.** Adaptadores de ferramenta e política de troca de conta.
- **Teto.** `adapters.agy.headless = false` por padrão, decidido na ADR 0010. Troca de conta: `switch = "propose"` por padrão (o mantenedor confirma cada troca) até o isolamento por perfil estar validado; Antigravity fixo em manual ([ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md)). A continuação após o limite de uso segue o mesmo modo de troca e para depois de `max_attempts` continuações (padrão 4) por execução ([ADR 0034](adr/0034-resume-after-usage-limit.md)).
- **Mitigação existente (decidida, não implementada).** [ADR 0010](adr/0010-api-key-for-automation-agy-headless-on-demand.md): automação pela chave de API, modo sem interface só depois de aceite registrado. [ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md): troca só entre pastas de perfil em que o mantenedor fez o login, nunca no meio da sessão. O FAQ do Antigravity declara a rotação automática fora dos termos; Claude Code e Codex documentam várias contas por pasta, sem dizer se a troca automática entre elas é aceita.
- **Plano B.** Voltar a troca para manual em todas as ferramentas (condição de reversão da ADR 0022); retirar a CLI do produto (condição de reversão da ADR 0010).
- **O que falta.** O adaptador de Antigravity só identifica a ferramenta para a política de abertura e ainda não está ligado ao daemon, e o de API tem transporte de rede, mas nenhum comando da API local o usa ([mapa de módulos](modules.md)). O parâmetro `adapters.agy.headless` ainda não existe em `defaults/`. `switch` e `switch_at_pct` estão em [`defaults/harnesses.toml`](../defaults/harnesses.toml) e o núcleo os valida na carga, mas nada aplica a troca de conta ([perfis de conta](../crates/core/README.md#perfis-de-conta)). Os termos atuais de Claude e Codex sobre troca automática entre contas não foram conferidos.

### Gasto de IA sem teto

- **Descrição.** Tarefas ou tentativas repetidas consomem cota ou custo sem limite.
- **Impacto.** Custo inesperado ou cota esgotada.
- **Dono.** Núcleo (orçamento por tarefa, roteamento e guarda mensal).
- **Teto.** USD faturável, percentual de cota, turnos e tempo definidos no pacote de cada tarefa. Para chamadas diretas, o teto mensal de custo estimado é compartilhado pelo adaptador de API e configurado em `monthly_cap_usd` ([`defaults/api-adapter.toml`](../defaults/api-adapter.toml)). O padrão é `enabled = false` e teto sem valor.
- **Mitigação existente.** O núcleo avalia o consumo observado por tarefa e calcula uma rota alternativa quando há cota ([orçamento e roteamento](../crates/core/README.md#orçamento-e-roteamento)). No fluxo de chamadas diretas, o adaptador calcula o pior caso pela tarifa do provedor e consulta a [guarda mensal do núcleo](../crates/core/src/spend.rs) antes de enviar. A guarda recusa se estiver desligada, se faltar teto, se o teto já tiver sido atingido ou se a estimativa exceder o saldo após descontar gasto e reservas em aberto. Após o envio, o adaptador liquida com o custo calculado a partir do uso informado quando válido, ou com a estimativa reservada. Se o transporte confirmar que nada saiu, devolve a reserva.
- **Plano B.** Manter a rota manual em observação. Sem alternativa elegível, a proposta fica vazia. Manter as chamadas diretas desligadas com `enabled = false` e conferir o gasto na fatura do provedor.
- **O que falta.** Na execução de tarefas, coletar o uso e aplicar a decisão de parada entre tentativas. Com `enabled = true`, o daemon monta na partida o adaptador de API, com transporte HTTPS, leitura da chave no cofre a cada envio e a guarda do teto mensal, mas nenhum comando da API local faz a chamada. Falta a integração com o livro-caixa para persistir os registros de uso e reconstruir a guarda com o total do mês.

### Reserva de gasto presa por falha no transporte

- **Descrição.** Um panic no transporte atravessa o fluxo de chamada do adaptador de API: a reserva não é liquidada nem devolvida e nenhum registro de uso é produzido.
- **Impacto.** Na guarda em uso, o valor reduz o que sobra do teto sem uso registrado. O pedido pode ter chegado ao provedor e ser cobrado; uma guarda reconstruída do livro-caixa não conta esse valor, e o gasto pode passar do teto.
- **Dono.** Adaptador de API ([`crates/adapters/api`](../crates/adapters/api/README.md#fluxo-de-uma-chamada)).
- **Teto.** Por chamada, a reserva do pior caso estimado, retida até a guarda passar para um mês posterior. Na mesma guarda e no mesmo mês, as reservas presas contam para `monthly_cap_usd` em [`defaults/api-adapter.toml`](../defaults/api-adapter.toml). Para o total que escapa a guardas reconstruídas, não definido.
- **Mitigação existente (parcial).** A guarda do núcleo mantém a reserva no mês em que foi feita. No adaptador, o teste `a_panic_in_the_transport_keeps_the_reservation_held` cobre a retenção e a virada do mês. O adaptador vem desligado.
- **Plano B.** Conferir a fatura do provedor, que manda sobre a estimativa, e desligar o adaptador (`enabled = false`) para recusar novas chamadas.
- **O que falta.** Tratar a falha no fluxo da chamada e persistir a reserva antes do envio para reconciliar o valor quando o desfecho for desconhecido. O livro-caixa ainda está pendente.

### Teto mensal recomeça a cada partida do daemon

- **Descrição.** Sem livro-caixa de uso, o daemon monta a guarda de gasto com o mês corrente e nada gasto a cada partida, e o registro de uso de cada chamada não é gravado.
- **Impacto.** Reiniciar o daemon libera de novo o teto inteiro do mês: o gasto estimado pode passar de `monthly_cap_usd` tantas vezes quantas forem as partidas.
- **Dono.** Daemon ([`api_calls`](../crates/daemon/src/api_calls.rs)) e adaptador de API.
- **Teto.** Por partida, `monthly_cap_usd` em [`defaults/api-adapter.toml`](../defaults/api-adapter.toml). Entre partidas, não definido.
- **Mitigação existente.** O adaptador vem desligado (`enabled = false`), ligado sem teto recusa tudo, e nenhum comando da API local chega ao fluxo.
- **Plano B.** Limite de gasto no painel do provedor e `enabled = false`.
- **O que falta.** Gravar o registro de cada chamada no livro-caixa e remontar a guarda a partir dele na partida, antes de expor um comando que chame o fluxo.

### Texto de ferramenta tratado como instrução

- **Descrição.** Saída de terminal, conteúdo da web ou o pacote de uma tarefa é obedecido como ordem.
- **Impacto.** Ação não pedida pelo usuário.
- **Dono.** Núcleo e adaptadores.
- **Teto.** Não se aplica.
- **Mitigação existente.** Só regra: o [AGENTS.md](../AGENTS.md) diz que esse texto é dado; o Schema `record.task-packet` diz que permissões vêm da configuração do usuário, não do pacote; toda ação destrutiva passa pelo portão.
- **Plano B.** O portão de ações limita o dano em arquivos.
- **O que falta.** Nada no código separa instrução de dado além do portão.

### Gravador de sessões com contexto injetado ou misturado

- **Descrição.** Um gravador de sessões injeta contexto que ninguém lê, gera perfil sem modelo de linguagem, mistura sessões de pastas de trabalho com as pessoais e deixa o armazenamento crescer sem limite.
- **Impacto.** Custo de contexto, preferências falsas promovidas a regra, dado de trabalho no armazenamento pessoal e disco cheio. Medido numa estação de trabalho do mantenedor em 15 dias: injeção em 98,5% de 1.253 sessões, 2 leituras de volta, 11 GiB.
- **Dono.** Núcleo ([`memory_layers`](../crates/core/src/memory_layers.rs)).
- **Teto.** `max_store_gib`, `observation_days`, `log_days`, `backups_kept`, `max_body_bytes` e `spool_max_mib` em [`defaults/memory-layers.toml`](../defaults/memory-layers.toml).
- **Mitigação existente.** [ADR 0036](adr/0036-memory-layers.md): gravador desligado por padrão, sem injeção em sessão sem interface, sem perfil sem modelo, sem provedor pago, lista de pastas isoladas com conferência que falha fechada, conferência de saúde que só conta e cópia fora do perfil e do volume do armazenamento. [ADR 0040](adr/0040-native-session-recorder.md): com `capture_mode = "allow"` (padrão), só pastas listadas são gravadas; nos dois modos a pasta de trabalho nunca é gravada; com `drop_mentions = true` (padrão), o texto que a cita é descartado (`capture_decision`). Testes em `crates/core/tests/memory_layers.rs`.
- **Plano B.** Manter `recorder.enabled = false`.
- **O que falta.** O gravador ([`ads-memory hook`](../crates/memory-cli/README.md)), `hooks-print` e `health` existem, mas o instalador ainda não traz o programa; o executável do daemon não roda a conferência semanal; a comparação de caminhos não resolve links simbólicos.

## Contas por pasta de perfil

Riscos da troca de conta por pasta de perfil ([ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md)). O núcleo valida a configuração de perfil e oferece a ligação após o filtro de ambiente. A abertura ainda usa o filtro sem ligação a perfil.

### Login sem chave do Console desfaz os perfis do Claude

- **Descrição.** Num perfil do Claude Code, alguém escolhe o login do Console sem criar chave. A documentação oficial diz que esse login fica fora da pasta de configuração e desfaz todos os logins claude.ai da máquina.
- **Impacto.** Todos os perfis do Claude perdem o login de uma vez; a troca de conta para.
- **Dono.** Mantenedor (preparo dos perfis) e adaptador Claude (observação do status).
- **Teto.** Não se aplica.
- **Mitigação existente.** Só regra: o roteiro de preparo dos perfis proíbe esse login.
- **Plano B.** Refazer o login claude.ai de cada perfil, pela própria ferramenta.
- **O que falta.** A sonda de status (`claude auth status`, campo `authMethod`) acusar perfil fora do método esperado e bloquear a troca para ele.

### Isolamento falso entre perfis do Codex

- **Descrição.** Com o login no chaveiro do sistema, dois valores de `CODEX_HOME` podem usar a mesma entrada; a documentação oficial não diz qual é o padrão de `cli_auth_credentials_store` nem se a entrada do chaveiro depende de `CODEX_HOME`.
- **Impacto.** Dois perfis na mesma conta sem ninguém perceber, ou o login de um perfil sobrescrevendo o de outro.
- **Dono.** Mantenedor (teste na máquina) e adaptador Codex.
- **Teto.** Não se aplica.
- **Mitigação existente.** Ausente. A ADR 0022 só dá o isolamento como confirmado com `cli_auth_credentials_store = "file"` em cada perfil e depois do teste na máquina.
- **Plano B.** Troca de conta do Codex só manual; se o isolamento por pasta não funcionar, a ADR 0022 é revista.
- **O que falta.** O teste de isolamento na máquina do mantenedor; a sonda conferir pelo `codex login status` que cada perfil está no método esperado. Com `file`, `auth.json` fica em texto na pasta do perfil, protegido só pelas permissões da pasta do usuário.

### Pasta de perfil lida ou alterada pelo produto

- **Descrição.** Um coletor de uso ou outro módulo abre arquivo de credencial dentro da pasta do perfil, ou o caminho do perfil chega ao filho por herança ou por `env.set`.
- **Impacto.** Quebra da regra C1; credencial exposta.
- **Dono.** Núcleo (ligação ao perfil) e coletores de uso.
- **Teto.** Lista de subpastas permitidas por ferramenta.
- **Mitigação existente.** O núcleo valida a sobreposição de caminhos por texto. A ligação ao perfil está fora da abertura de ferramentas. O filtro `env.deny` continua barrando `CLAUDE_*` e `CODEX_*`. Coletores que leiam subpastas do perfil dependem de decisão do mantenedor e de exceção explícita na regra C1; até lá, só o comando de status.
- **Plano B.** Remover a ligação ao perfil (condição de reversão da ADR 0022).
- **O que falta.** A pasta do perfil e seus ancestrais ainda podem conter links simbólicos ou junções que contornem a comparação por texto. O núcleo deve conferir esses caminhos no PR que ligar os perfis à abertura, após a validação do isolamento na máquina do mantenedor. Até lá, a abertura segue sem seleção de perfil. Qualquer coletor de perfil exige a decisão prevista na ADR e um teste de arquivo sentinela.

### Chave passa na frente do login do perfil

- **Descrição.** Uma variável de chave (`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`) ou um `apiKeyHelper` tem precedência sobre o login da pasta, e a sessão roda em outra conta ou é cobrada por uso.
- **Impacto.** Consumo na conta errada ou custo por chave não previsto.
- **Dono.** Adaptadores de ferramenta.
- **Teto.** Não definido.
- **Mitigação existente (parcial).** O filtro do núcleo barra essas variáveis do processo pai ([credencial de CLI](#credencial-de-cli-de-ia-vaza-para-o-processo-filho)).
- **Plano B.** Não abrir sessão no perfil cujo status mostra método diferente do esperado.
- **O que falta.** Configurações gravadas dentro do perfil são da ferramenta e o produto não as lê; só a sonda de status (`authMethod`) pode acusar o problema.

## Arquivos de instruções

### Bloco de instruções na pasta da ferramenta

- **Descrição.** A gravação permitida pela [ADR 0031](adr/0031-managed-instructions-block-exception.md) alcança outro arquivo, estraga o texto do usuário, espalha uma instrução errada ou é ignorada pela ferramenta.
- **Impacto.** Quebra da regra C1, perda de instruções pessoais ou agente seguindo regra errada em toda sessão.
- **Dono.** Mantenedor e o módulo `instructions` do `ads-adapter-fs`.
- **Teto.** Um arquivo por pasta registrada, só os nomes da tabela da ADR; escrita desligada por padrão.
- **Mitigação existente.** O [módulo de escrita](../crates/adapters/fs/README.md#bloco-de-instruções) aceita só caminhos absolutos da lista, com o nome fixo da ferramenta e um alvo por pasta, e recusa `..`, caminho de rede ou de dispositivo, alvo repetido em outra grafia e a mesma pasta por outro caminho, conferida pela identidade; abre a pasta nome a nome desde a raiz do volume, recusando link ou junção em qualquer pasta do caminho, e age só por essa pasta aberta, nunca por caminho; não lista nem cria a pasta registrada; recusa link, junção, vínculo físico múltiplo e marcador inválido; mostra no ensaio só o diff do bloco; grava só com decisão `Allowed` do portão de quem chama, pedida depois de conferir pasta e arquivo e antes de qualquer gravação; não move, não apaga e não cria outro arquivo além do alvo e das cópias; grava só entre os marcadores, depois da cópia privada (`0600` no Linux; no Windows, lista de acesso protegida só com o usuário), no próprio arquivo, se ele ainda é, em texto e identidade, o do ensaio, mantendo dono e permissões, e relê para conferir. Arquivos sentinela na pasta, fechados ao processo durante a aplicação, provam que nada além do alvo e das cópias é aberto. Testado em pastas temporárias, no Linux e no Windows.
- **Janela residual (edição concorrente).** Gatilho: outro programa (editor, a própria ferramenta) grava no arquivo de instruções entre a última conferência do hash e a gravação. No Windows não há janela: o identificador conferido fica aberto sem outro escritor até o fim da gravação. No Linux, sem trava obrigatória, uma gravação no lugar feita nesse intervalo é sobrescrita; uma troca atômica feita pelo editor nesse intervalo deixa o produto gravando no objeto antigo, e a releitura pelo nome acusa (`Unconfirmed`), com a edição do usuário intacta. Consequência: a edição no lugar é descartada sem aviso, porque a releitura compara só com o texto planejado. Limite do backup: a cópia `.antes-AAAA-MM-DD` tem o texto lido antes da janela, não a edição perdida. Teto: entre a conferência final e a gravação não há outra chamada ao sistema.
- **Gravação interrompida.** Gatilho: queda de energia ou processo encerrado durante a gravação no próprio arquivo. Consequência: o arquivo fica com parte do texto novo. Teto: um arquivo; a cópia do texto anterior já está completa e sincronizada antes de a gravação começar. Um arquivo criado pela metade fica com marcador sem par e é recusado até ser corrigido à mão; uma cópia interrompida fica com o nome, porque cópias nunca são apagadas.
- **Plano B.** Restaurar a cópia feita antes da escrita e desligar a gravação (condição de reversão da ADR 0031). Para a janela residual: aplicar com as ferramentas e editores do arquivo fechados; uma edição perdida volta pelo histórico do editor ou é refeita sobre a cópia. Para a gravação interrompida: restaurar a cópia do dia ou, num arquivo criado, apagar o bloco pela metade à mão.
- **O que falta.** O comando que liga a renderização, a lista de alvos da configuração e a confirmação sobre essa lista (R6); o portão real que responde a cada passo de `apply` (hoje só os testes respondem); o registro de alvo, resultado e hash.

### Compactação de saída nas configurações do agente

- **Descrição.** A opção troca uma configuração do usuário, esconde trechos de diff ou vale numa pasta restrita.
- **Impacto.** Configuração perdida, revisão feita sobre saída incompleta ou código de terceiro lendo saída restrita.
- **Dono.** Mantenedor e o módulo `compaction` do `ads-adapter-fs`.
- **Teto.** Um arquivo por chamada, fora das pastas das ferramentas e das contas; desligada para todos os papéis por padrão.
- **Mitigação existente.** [Ensaio, confirmação, cópia antes de gravar, recusa de entrada de outro e retorno byte a byte](../crates/adapters/fs/README.md#compactação-de-saída); a política do núcleo recusa pasta restrita e deixa `git diff` fora; o [programa do hook](../crates/adapters/claude/README.md#hook-de-compactação-de-saída) a consulta a cada comando e, na dúvida, deixa o comando como está. O comando reescrito mantém o original como subcomando, para as regras de negar e de perguntar do usuário continuarem valendo; o hash do compactador é conferido a cada uso.
- **Plano B.** Desfazer pelo recibo ou restaurar a cópia `.antes-AAAA-MM-DD` à mão.
- **O que falta.** Conferir numa sessão real que as regras de negar e de perguntar valem para o comando reescrito, como a ferramenta documenta, e se `env` chega ao compactador; medir sessões reais antes e depois com o [registro da medição](../crates/adapters/fs/README.md#medição-do-tamanho-das-saídas) (o comando `record-sizes` o registra, desligado por padrão).

## Repositório e processo

### Instruções de agente sobrepostas ou ignoradas

- **Descrição.** Um agente de terminal não lê o `AGENTS.md`, ou um arquivo local o substitui sem ninguém perceber.
- **Impacto.** Regras deste repositório deixam de valer para quem altera o código.
- **Dono.** Mantenedor.
- **Teto.** Não se aplica.
- **Mitigação existente.** `CLAUDE.md` importa o `AGENTS.md`. O [`.gitignore`](../.gitignore) exclui os arquivos locais conhecidos, inclusive `AGENTS.override.md`.
- **Plano B.** Hooks e CI cobram as regras de commit independentemente do agente.
- **O que falta.** A exclusão do Git não impede que um arquivo local substitua as instruções na máquina. Veja em [tools.md](tools.md) a ordem de leitura e as limitações das sobreposições locais.

### Segredo ou dado pessoal no repositório público

- **Descrição.** Segredo, dado pessoal, nome de empregador ou caminho de máquina entra num commit, issue ou PR.
- **Impacto.** Exposição permanente (todo commit é público).
- **Dono.** Mantenedor e CI.
- **Teto.** Não se aplica.
- **Mitigação existente.** Job `secrets` (gitleaks, configuração em `.gitleaks.toml`) bloqueia no CI; job `terms` (termos proibidos) ligado no CI; `.gitignore` exclui `.env*`, chaves, bancos e logs; [ADR 0016](adr/0016-sanitized-public-issue-per-delivery.md) para issues.
- **Plano B.** Mover issues para rastreador privado (condição de reversão da ADR 0016).
- **O que falta.** O job `terms` depende da variável de repositório `TERMS_CHECK = on` e do segredo `FORBIDDEN_TERMS`, configurados fora do git; com a variável desligada, a conferência roda só localmente, antes do push.

### Dependência com licença incompatível

- **Descrição.** Uma dependência GPL, AGPL ou outra incompatível com distribuição fechada entra na árvore.
- **Impacto.** Impedimento de distribuir o produto.
- **Dono.** Mantenedor e CI.
- **Teto.** Lista permitida em [`deny.toml`](../deny.toml).
- **Mitigação existente (implementada e testada).** `cargo deny check` no job `rust` (nas duas árvores, com e sem a casca); `npm run licenses` no job `ui`; exceção MPL-2.0 por nome para a árvore do Tauri ([ADR 0018](adr/0018-mpl-2-0-exception-for-the-tauri-dependency-tree.md), aceita).
- **Plano B.** Retirar a casca ou trocar a biblioteca (condição de reversão da ADR 0018).
- **O que falta.** O arquivo de avisos de terceiros do pacote, previsto na ADR 0018, sai com o empacotamento.

### Cadeia de suprimento do CI e das dependências

- **Descrição.** Uma Action ou dependência comprometida executa código no CI ou no produto.
- **Impacto.** Segredo do CI exposto, binário adulterado.
- **Dono.** Mantenedor e CI.
- **Teto.** Não se aplica.
- **Mitigação existente.** Actions fixadas por SHA de commit em `.github/workflows/`; `Cargo.lock` e `package-lock.json` versionados e usados com `--locked` e `npm ci --ignore-scripts`; avisos de segurança pelo `cargo deny`; CodeQL e Scorecard semanais, só avisando ([ADR 0013](adr/0013-only-fast-checks-block.md), `.github/workflows/weekly.yml`).
- **Plano B.** Condição de reversão da ADR 0013 (a análise passa a bloquear).
- **O que falta.** Revisão de dependências por PR. O CI não tem esse job, e o `ci.yml` não traz mais o comentário que o previa; o gatilho que ele citava (existir `Cargo.lock` ou `package-lock.json`) já está cumprido. O limite para o job entrar no `ci-ok` está em [ci-timings.md](ci-timings.md).

### Código `unsafe`

- **Descrição.** Erro de memória em chamada direta ao sistema.
- **Impacto.** Falha ou brecha no host de terminais, no executor de arquivos, no cofre, nas pastas privadas, no lançador ou na casca.
- **Dono.** Os crates com exceção listados em [unsafe.md](unsafe.md).
- **Teto.** Orçamento por crate em [unsafe.md](unsafe.md).
- **Mitigação existente (implementada e testada).** `unsafe_code = "forbid"` no workspace; exceção só em um módulo Windows de cada crate, com cada bloco listado e comentado; o lint reprova a compilação fora deles.
- **Plano B.** Não há.
- **O que falta.** Manter as chamadas nativas dentro do orçamento documentado em [docs/unsafe.md](unsafe.md).

## Fila contínua

Riscos da fila de tarefas ([fila contínua no núcleo](../crates/core/README.md#fila-contínua), [fila no daemon](../crates/daemon/README.md#fila-de-tarefas)).

### Compatibilidade dos contratos da fila contínua

- **Descrição.** O título da tarefa aceita marca combinante que não segue uma letra ou um número. O apelido e a origem já são os tipos comuns em `queue.task_created:3` e `:4` e em `record.queue-task:2` e `:3`, e o título é o tipo comum em `queue.task_created:4` e `record.queue-task:3`.
- **Impacto.** Endurecer a regra do título exige versões novas da criação e do registro sem perder a leitura das existentes.
- **Dono.** Núcleo e contratos.
- **Teto.** Não se aplica.
- **Mitigação existente.** As versões anteriores repetem as mesmas regras, conferidas contra os tipos comuns por `contracts/tools/corpus.test.mjs`.
- **Plano B.** Exigir que marcas combinantes sigam letra ou número em uma versão futura do registro e da criação. Até lá, preservar a leitura das versões existentes.
- **Tarefas sem título.** Uma tarefa criada pelas versões 1 a 3 de `queue.task_created` não registrou título nem ferramenta, e o registro reconstruído (`record.queue-task:3`) traz `null` nos dois. Não há como recuperar esses valores do log; a interface mostra a ausência em vez de um valor inventado. O daemon grava só `queue.task_created:4`, que traz título e ferramenta, então não cria tarefa assim.

### Perda do contexto de admissão da fila

- **Descrição.** Um trecho legado anterior à primeira política gravada pode ter limites históricos desconhecidos.
- **Impacto.** O replay reconstrói as tarefas desse trecho, mas não valida os limites de admissão que não foram registrados.
- **Dono.** Núcleo e produtor da fila.
- **Teto.** O trecho legado da fila afetada. O teto de tentativas de cada tarefa continua verificável pelo seu evento de criação.
- **Mitigação existente.** Filas novas registram a política inicial no primeiro evento. O replay aplica os limites gravados em ordem, e o teste de reabertura cobre uma redução no arquivo de configuração.
- **Plano B.** Numa fila sem política gravada, o dono registra os limites a aplicar dali em diante (só pela biblioteca; o daemon não tem esse comando). Se a cadeia do log falhar, manter a fila parada e recuperar um backup íntegro.
- **O que falta.** O daemon já admite tarefas e, numa fila sem política gravada, usa a [política embutida](../crates/daemon/README.md#fila-de-tarefas). Faltam a gravação condicional de política pelo dono e a recusa de novas tarefas enquanto o replay devolver política ausente, conforme o [README do núcleo](../crates/core/README.md#fila-contínua).

### Stream da fila no teto de eventos

- **Descrição.** Ao atingir `queue_max_events` ([storage.toml](../defaults/storage.toml)), o `append` da fila recusa com `QueueFull` todo evento menos uma única `queue.stopped:1`: nenhuma ativação, admissão nem mudança de estado de tarefa entra, inclusive o fim de uma tarefa em `running`.
- **Impacto.** A fila para de andar; a tarefa em execução fica em `running` no log até o teto subir. O gasto continua limitado, porque `queued → running` também é recusado.
- **Dono.** Armazenamento e produtor da fila.
- **Teto.** `queue_max_events` (padrão 100000, até 10000000) por fila; a leitura nunca recusa pelo tamanho.
- **Mitigação existente.** Uma parada da fila ainda entra, então a partida registra a parada de uma fila cheia; o armazenamento recusa a segunda e qualquer outra versão. `QueueFull` é distinto de `Full` (disco cheio), e a mensagem de cada um diz o que fazer. Testes `a_lowered_cap_keeps_the_queue_history_readable` e `over_the_cap_only_one_replayable_stop_enters` em `crates/storage/src/queue_tests.rs`.
- **Plano B.** O dono sobe `queue_max_events` e reabre, ou cria outra fila. Ao subir `admission_limit`, manter `queue_max_events` acima de `admission_limit` x `attempt_limit` x cerca de 4 eventos por tentativa (padrão: 1000 x 2 x 4 = 8000, folga de cerca de 12x).
- **O que falta.** A interface já usa os comandos da fila, mas a API responde com erro interno quando a gravação esbarra no teto. Falta levar a mensagem específica de `QueueFull` ao dono.

### Memória da leitura do stream da fila

- **Descrição.** `read_queue` lê o stream inteiro da fila num único vetor antes do replay. As páginas de `read_page_limit` e `read_page_max_bytes` limitam cada leitura ao banco, não o total guardado em memória.
- **Impacto.** Uma fila grande ocupa memória proporcional ao seu histórico na partida do daemon; no extremo, a leitura falha por falta de memória e a fila não volta.
- **Dono.** Armazenamento e produtor da fila.
- **Teto.** `queue_max_events` x `max_event_bytes` ([storage.toml](../defaults/storage.toml)), mais a expansão dos eventos interpretados: no padrão, 100000 x 1 MiB (cerca de 98 GiB no pior caso teórico); no máximo aceito, 10000000 x 1 MiB. Com eventos de algumas centenas de bytes, a estimativa (ainda não medida) é de dezenas de MiB no padrão.
- **Mitigação existente.** Padrão de `queue_max_events` em 100000; eventos da fila pequenos por contrato; páginas da leitura limitadas.
- **Plano B.** Replay incremental, página a página, sem guardar o stream; ou instantâneo autenticado do estado do replay para ler só a cauda.
- **O que falta.** Medir a memória da leitura na partida com uma fila no teto padrão.

### Carimbo adiantado aceito no replay da fila

- **Descrição.** No replay, o relógio de cada criação é o próprio `ts` gravado, então `AheadOfClock` não dispara. Um produtor com a chave da cadeia HMAC, por erro ou de propósito, pode gravar uma criação com carimbo adiantado, e o replay a aceita. A admissão ao vivo recusaria essa criação. Com uma política gravada, o replay compara o `ts` de cada criação com o das criações anteriores da mesma fila e recusa a fila inteira (`Admission` com `BehindLastAdmission`) quando uma anterior fica mais de `clock_rewind_seconds` depois dele. A comparação usa segundos inteiros: a fração de cada carimbo é descartada antes de comparar, então uma anterior em `00:00:10.900Z` e uma posterior em `00:00:00Z` ficam a 10 segundos, não a 10,9. Antes da comparação, a última âncora gravada ajusta só as anteriores que ela cobre (`seq` até o da âncora) e que ainda estão mais de `clock_skew_seconds` adiante da criação comparada: essas contam no instante da âncora. Sem esse ajuste, vale o carimbo gravado: uma criação comum gravada depois da adiantada, sem âncora entre as duas, faz o replay recusar a fila na partida quando a adiantada fica mais de `clock_rewind_seconds` depois dela; dentro dessa tolerância, o replay a aceita e a adiantada conta na janela dela. No trecho sem política (`queue.created:1` antes do primeiro `queue.policy_changed:1`), o replay só confere que o carimbo é legível e que a origem não se repete; não compara os carimbos entre si.
- **Impacto.** A criação adiantada deixa de contar as admissões anteriores na própria janela e passa a ocupar a janela das seguintes. Se o adiantamento passar de `clock_rewind_seconds`, as admissões ao vivo seguintes são recusadas com `BehindLastAdmission`: a fila trava em vez de abrir.
- **Dono.** Produtor da fila.
- **Teto.** `admission_limit` da política gravada, que independe de horário, e o teto de tentativas de cada tarefa.
- **Mitigação existente (implementada e testada).** A admissão ao vivo recusa com `AheadOfClock` o `ts` mais de `clock_skew_seconds` adiante do `now` informado pelo produtor. A âncora do dono (`reanchor_admission_clock`) faz as criações cobertas que estão adiante do relógio contarem no instante da âncora. Ver o [README do núcleo](../crates/core/README.md#fila-contínua).
- **Plano B.** O dono reancora a fila pelo aparelho local para retomar a admissão (o canal remoto não reancora; hoje só pela biblioteca, sem comando no daemon). Se o histórico estiver adulterado, manter a fila parada e recuperar o stream do backup íntegro antes de repetir o replay.
- **O que falta.** O replay não compara os carimbos com o relógio real e, no trecho sem política, não compara os carimbos entre si. Na admissão ao vivo, uma criação anterior com carimbo adiante do novo pedido além de `clock_rewind_seconds` pode gerar `BehindLastAdmission`.
