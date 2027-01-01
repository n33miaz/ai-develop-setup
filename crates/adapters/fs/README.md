# ads-adapter-fs

Executa no sistema de arquivos, dentro de uma cerca, as ações que o portão do núcleo licenciou.

Fora do executor do portão, só duas escritas são aceitas: o bloco gerenciado do arquivo de instruções de cada ferramenta de IA, em [Bloco de instruções](#bloco-de-instruções), onde cada movimento ou remoção pede a decisão do portão de quem chama; e a aplicação de um plano de organização de pasta do núcleo, em [Organização de pasta](#organização-de-pasta), onde cada movimento vem do consentimento por item que o registro carrega.

O [portão](../../core/README.md#portão-de-ações-destrutivas-srcgate) decide com texto e não toca o disco. Este crate é onde o texto encontra o disco: é o único do workspace que move ou apaga arquivos do usuário, e só faz isso com a licença de execução do portão na mão.

O daemon compõe este executor em biblioteca. A [licença da composição local](../../core/README.md#pré-requisitos-de-execução-da-composição-local) acrescenta as provas de aprovação exigidas pelo daemon. O que ele garante, e contra quem, está em [Modelo de ameaça](#modelo-de-ameaça); o que ele não garante está em [Deliberadamente fora](#deliberadamente-fora).

| Arquivo | O que faz |
|---|---|
| `sys/` | As chamadas do sistema, sempre por identificador aberto: abrir um filho por um nome só, relativo a uma pasta aberta, sem seguir link; identidade, tipo, tamanho e montagem lidos do que foi aberto; criar, mover sem substituir, apagar e, onde o sistema permite, segurar uma pasta no lugar; só para o bloco de instruções, criar um arquivo privado do usuário e abrir um arquivo existente para relê-lo e regravá-lo. É o único lugar com chamada do sistema e, no Windows, com `unsafe`. |
| `fence.rs` | A cerca, aberta uma vez a partir da raiz do volume, e a resolução: cada caminho vira uma lista de nomes abaixo dela, abertos um a um. |
| `survey.rs` | Os fatos reais de um alvo (itens, bytes, repositório) e o inventário: qual objeto, com que tamanho, está sob cada nome da árvore. Só leitura. |
| `prepare.rs` | Tudo que é conferido antes da primeira alteração. O ensaio é isto e nada mais. |
| `disk.rs` | O único lugar que altera o disco: operações de uma entrada só, cada uma alcançada de novo a partir da cerca e feita sobre o que está aberto. |
| `manifest.rs` | O manifesto e o desenho de uma leva de quarentena. |
| `journal.rs` | O traço do diário: a ordem com o log e o uso único da licença. |
| `executor.rs` | A entrada: `execute`, `rehearse` e `measure`. |
| `reason.rs`, `report.rs` | Os motivos de recusa com os códigos de `action.failed`, e o relatório. |
| `limits.rs` | Parâmetros; os padrões ficam só em [`defaults/fs-executor.toml`](../../../defaults/fs-executor.toml). |
| `instructions.rs` | O bloco gerenciado dos arquivos de instruções: `plan` e `apply`, fora do executor do portão, com decisão do portão de quem chama para mover ou apagar. Padrões em [`defaults/fs-instructions.toml`](../../../defaults/fs-instructions.toml). |
| `compaction.rs` | A opção de compactação de saída num arquivo de configurações de agente: `plan_enable`, `plan_undo` e `apply`, com a cópia e a gravação de `instructions.rs`. |
| `settings_key.rs` | Uma chave do mesmo arquivo de configurações, como a da linha de status: `plan_key`, aplicado pelo `apply` de `compaction.rs`. |
| `organize.rs` | A aplicação de um plano de organização do núcleo na pasta que ele nomeia: relê a pasta, exige que a listagem de agora planeje o mesmo registro, copia cada item consentido para o seu local de cópia antes de movê-lo e confere o resultado; nunca apaga nem substitui. |

## Entrada

```
Executor::new(cerca, política)            // resolve o caminho e abre a cerca nome a nome; recusa raiz de unidade, `/`, caminho de rede, link que aparece no caminho depois da resolução e sistema sem suporte
executor.execute(licença, action.started, diário) -> Completed | Failure { motivo, etapa, relatório }
executor.execute_recorded(início_confirmado) -> Completed | Failure { motivo, etapa, relatório }
completed.record(&mut portão_com_diário, ação, meta) -> (gravação do resultado, relatório)
executor.rehearse(&licença) -> relatório  // ensaio: todas as conferências, nenhuma alteração
executor.measure(raiz de trabalho, alvo)  // fatos reais, para o plano nascer com dado e não com palpite
```

- `execute` consome a licença (`ExecutionPermit`), que só `Action::authorize` constrói, e **não a devolve**. `Completed` guarda a licença gasta fora do alcance de quem chamou; `Completed::close(ação, meta)` a entrega direto ao portão em memória (`Command::Executed`) e devolve a ação fechada, o evento `action.executed` e o relatório; `Completed::record(portão, ação, meta)` faz o mesmo pelo `JournalGate` e devolve o resultado da gravação e o relatório. Nenhum método de `Completed` devolve a licença nem o comando que a carrega: aceita ou recusada pelo portão, ela não volta (testes `compile_fail` na documentação de `Completed`). Na falha, `motivo.error_code()` vai em `Command::Fail`.
- **Início gravado.** `execute_recorded` recebe um `StartedExecution`, que só `JournalGate::authorize` constrói, e só depois de `GateJournal::append` devolver `Ok` para o `action.started`. O tipo prova essa ordem, não a durabilidade: a durabilidade é a que a implementação de `GateJournal` entregar. No workspace, só o `EventLog` ancorado cumpre o contrato (commit no SQLite e âncora atualizada antes do `Ok`, ver [diário do portão](../../storage/README.md#diário-do-portão)); o daemon usa esse. Um `GateJournal` que não grave nada também produz um `StartedExecution`. O caminho de `execute` com um `Journal` qualquer continua aberto, e a garantia dele é a do diário que o chamador fornecer.
- **Ordem com o log e uso único.** Nada é lido nem alterado antes de o diário (`Journal::consume`) registrar que a licença daquele `action.started` foi gasta. O evento tem de ser o da licença (mesma ação, mesmo hash, mesma aprovação). O contrato do traço: devolver `Ok` no máximo uma vez por ação, para sempre, com registro durável, atômico, compartilhado entre executores e que sobrevive a reinício. Este crate não traz nenhum diário: o de memória mora só nos testes (`tests/common`). Como segunda barreira, cada `Executor` lembra as ações de que já recebeu licença e recusa a segunda (`E_FS_PERMIT_REUSED`), mesmo com outro diário; essa memória acaba com o processo.
- **A política é a de quem constrói o executor**, não a do plano: o plano da licença é julgado de novo com ela antes de qualquer coisa.
- **Sistemas.** Linux e Windows de 64 bits. Em outro sistema `Executor::new` recusa (`UnsupportedSystem`); Windows de 32 bits não compila. Nada é simulado por caminho.

## Identificadores abertos, não caminhos

Um caminho é resolvido de novo pelo sistema a cada chamada. Conferir um caminho e depois usá-lo deixa uma janela: quem troca uma pasta por um link nesse intervalo redireciona a operação. Por isso só um caminho é entregue ao sistema, o da raiz do volume (`/`, `C:\`): o executor e o [bloco de instruções](#bloco-de-instruções) chegam às pastas nome a nome a partir dela. No executor:

- **A cerca é aberta nome a nome a partir da raiz do volume**, cada nome relativo à pasta aberta antes, sem seguir link. A resolução do caminho pedido (`canonicalize`) só diz quais nomes percorrer; não prova nada. Se um nome no caminho virou link depois dela, a cerca não abre (`NotPlain`). O texto publicado da cerca é a lista de nomes que foi percorrida.
- **Cerca pedida através de link é aceita.** A resolução troca o link pelos nomes reais antes da travessia, e o texto publicado é esse caminho real, não o pedido: os planos têm de escrever os caminhos com ele (outra grafia é `E_FS_OUTSIDE_FENCE`). Quem escolhe a cerca é quem constrói o executor, e o que ele recebe é a pasta real que o texto nomeia; recusar seria só recusar quem chega por um atalho. O que é recusado é o link que aparece no caminho **depois** da resolução.
- **Texto e identificador durante a construção.** No Windows cada pasta do caminho é segurada no lugar assim que é aberta, e procurada de novo sob o nome na pasta de cima, segurada: até a travessia acabar, nenhuma pode ser renomeada nem movida, e o texto nomeia a pasta aberta. Nos dois sistemas os nomes são percorridos uma segunda vez a partir da raiz do volume, e cada um tem de ser o objeto da primeira travessia (`NotPlain` se não). No Linux, onde nada segura, isso vê uma pasta do caminho deslocada durante a travessia e não devolvida antes da segunda; uma pasta deslocada e devolvida entre as duas não é vista. Depois da construção as pastas acima da cerca são soltas: quem troca a própria cerca depois disso está fora do modelo (ver [Modelo de ameaça](#modelo-de-ameaça)).
- Todo o resto é aberto por **um nome só**, relativo à pasta aberta antes (`openat` com `O_NOFOLLOW` no Linux; `NtCreateFile` com pasta raiz e `FILE_OPEN_REPARSE_POINT` no Windows). Um link é aberto como link, nunca seguido. Nome com separador, `.`, `..` ou fluxo alternativo (`:`) não é nome.
- O que vale é a **identidade** do que foi aberto (no Linux, dispositivo e inode com o instante de criação, quando o `statx` o informa; no Windows, volume e identificador de arquivo de 128 bits), lida do próprio identificador. A grafia do caminho só serve para chegar lá. Até onde essa identidade separa um objeto recriado do que ele substituiu depende do sistema de arquivos: ver [Identidade por sistema de arquivos](#identidade-por-sistema-de-arquivos).
- Criar, mover e apagar são feitos **sobre o que está aberto**: criação relativa à pasta aberta do destino; mover e apagar pelo identificador da própria entrada no Windows (`NtSetInformationFile`), e movimento por nome dentro da pasta aberta no Linux (`renameat2`), com conferência de identidade na chegada.

**Um identificador fixa o objeto, não o lugar.** Uma pasta aberta continua podendo ser renomeada ou movida por outro processo, e as operações relativas a ela vão junto. No Windows o executor a segura: abre a pasta sem conceder a outros o direito de apagar, e enquanto esse identificador existe o sistema recusa renomear ou mover a pasta e as pastas acima dela. No Linux não existe como segurar. Essa diferença decide onde o executor apaga de verdade (ver [Apagar de verdade](#apagar-de-verdade)).

No Windows, o portão do daemon guarda a identidade da raiz de trabalho e só mantém o identificador aberto durante a inspeção, o ensaio ou a execução. A cada abertura, o caminho antigo precisa levar à mesma pasta em um volume com identidade estável. Uma raiz movida ou substituída é recusada com `E_FS_MISSING` ou `E_FS_CHANGED`, respectivamente. Um volume que não permite conferir a identidade da raiz reaberta é recusado com `E_FS_IDENTITY_UNSTABLE`.

## O que é conferido antes da primeira alteração

1. O plano, julgado de novo pela política confiável, não pode sair negado, nem como um apagar que a política manda para a quarentena, nem exigindo uma aprovação que a licença não traz.
2. A raiz de trabalho tem de estar dentro da cerca (ou ser ela) e ser uma pasta de verdade. Cada alvo tem de estar estritamente dentro da raiz de trabalho. A comparação com a cerca é letra por letra: outra caixa de um nome da cerca pode ser outra pasta.
3. **Resolução.** Cada nome é aberto a partir da cerca. Link simbólico, junção ou qualquer ponto de reanálise no meio do caminho é recusa; no último nome é "o alvo é um link", e o que ele aponta nunca é olhado. No Windows o nome tem de ser exatamente o que a pasta lista: outra caixa ou o nome curto (8.3) é recusa, então o texto que o portão julgou é a entrada que será aberta, também em pasta sensível a maiúsculas.
4. **Volume e montagem.** Entrada em outro volume é recusa. No Linux, entrada em outra montagem também, inclusive montagem do mesmo dispositivo (bind mount): a identificação de montagem e a marca de raiz de montagem vêm do `statx`; kernel ou sistema de arquivos que não informa as duas recusa tudo. No Windows, volume montado em pasta é ponto de reanálise: visto como link, nunca atravessado. Acima da cerca, no caminho da raiz do volume até ela, montagem é permitida.
5. **Fatos e inventário.** O executor percorre a árvore de cada alvo por identificadores abertos (sem seguir link; um link conta um), conta itens e bytes com soma verificada (estouro é recusa) e registra o inventário: a identidade, o tipo e, para arquivo, o tamanho de cada entrada. O plano é julgado mais uma vez com os fatos reais. Veredito mais duro que o declarado é recusa; com aprovação, mais itens ou mais bytes do que a estimativa aprovada também.
6. **Repositórios.** A inspeção usa os identificadores da cerca e a mesma árvore que a execução confere. Inclui cada raiz de repositório ou worktree encontrada como alvo com `repo_root = true`. Um curinga também inspeciona as entradas que pode alcançar e inclui um alvo concreto se alcançar `.git`. A política nega pelos códigos `repository_root` e `repository_metadata`. O executor confere esses fatos de novo antes de alterar o disco. A comparação de `.git` ignora caixa.
7. **Onde cada alvo cai de verdade.** O veredito julga a pasta que recebe os alvos; o executor julga o lugar final de cada um: estritamente dentro da raiz de trabalho, fora de pasta protegida pela política e, no disco, pela mesma abertura sem link. Na **restauração**, o lugar de cada item do manifesto é julgado **pelo próprio portão** (um plano de mover só aquele item para a pasta de origem, classificado com a política confiável): valem as regras de entrada de um mover, inclusive `destination_entry_reserved` (a entrada criada não pode ser a raiz de trabalho, uma raiz permitida ou a quarentena, nem conter uma delas). Isso é feito para todos os itens antes de olhar o disco de qualquer um; a regra não é copiada aqui.
8. **Tamanho do manifesto.** O manifesto da leva é montado e medido antes de qualquer alteração; maior que `max_manifest_bytes` é recusa (`E_FS_MANIFEST_TOO_LARGE`).
9. **Apagar de verdade** só passa onde o parâmetro `definitive_delete` permite (ver abaixo).
10. **Identidade estável.** Apagar de verdade e restaurar só passam num volume cuja identidade separa um objeto recriado do que ele substituiu; FAT, exFAT, compartilhamento de rede e todo sistema de arquivos que o executor não sabe classificar são recusa (`E_FS_IDENTITY_UNSTABLE`), no ensaio e na execução. A quarentena continua disponível. A [recuperação manual](#restauração) usa os itens preservados na leva. Ver [Identidade por sistema de arquivos](#identidade-por-sistema-de-arquivos).
11. **Efeitos aprovados.** Quando a execução traz o registro de efeitos concretos que a aprovação cobriu (`Executor::execute_approved`), o que estas conferências acharam (cada passo, cada entrada com identidade e tamanho e, na restauração, o resumo do manifesto) tem de ser esse registro, igual; qualquer diferença é recusa (`E_FS_EFFECTS_CHANGED`). O que é comparado é o nome, o tipo, a identidade do objeto no volume e, de arquivo, o tamanho: entrada nova ou que sumiu, objeto preexistente movido ou ligado para o nome aprovado, link ou junção trocados e, onde a identidade é estável, objeto apagado e recriado com o mesmo nome e tamanho. Conteúdo reescrito no mesmo objeto, com o mesmo tamanho, e datas não entram. Ver [Efeitos concretos](#efeitos-concretos).
12. Alvos sobrepostos, curinga, sobrescrever, limpar não rastreados, mover que não seja para a quarentena nem restauração, e alvo que é a pasta privada do executor ou a contém: recusa. Ver [o que não é executado](#o-que-não-é-executado).

Qualquer recusa aqui acontece com o disco intacto (`Failure.stage == Checks`).

## Efeitos concretos

`Executor::rehearse_effects` faz todas as conferências acima para um plano, como se a aprovação que ele pede já existisse, sem mudar nada, e devolve o registro `record.action-effects:1` (`Effects`): cada passo do relatório com o alvo, o efeito, o lugar na quarentena e o inventário do objeto (nomes abaixo do alvo, tipo, tamanho de arquivo e identidade `<volume>:<arquivo>`) e, na restauração, o SHA-256 dos bytes do manifesto lido. Um item do manifesto que não está na quarentena entra sem entradas, então ele reaparecer também é diferença. As pastas que a execução cria antes do primeiro alvo não entram: outra ação pode criá-las no meio, sem mudar o que é movido ou apagado. A inspeção dos alvos respeita `max_plan_entries`, e registro maior que `max_effects_bytes` é recusa (`E_FS_EFFECTS_TOO_LARGE`), sem registro nenhum.

O daemon grava esse registro depois do plano e o compromete na aprovação; `Executor::execute_approved` (e `execute_with_effects`, com um `Journal`) recebe o registro aprovado, refaz o ensaio depois de consumir a licença e, antes da primeira alteração, recusa com `E_FS_EFFECTS_CHANGED` se não achar o mesmo. A comparação é estrutural, campo a campo. O registro é medido e resumido na forma canônica (`Effects::to_bytes`): JSON compacto, sem espaços, com as chaves de cada objeto em ordem de bytes.

## Identidade por sistema de arquivos

O executor descobre uma vez, ao abrir a cerca, o sistema de arquivos dela (no Windows, `NtQueryVolumeInformationFile`: nome do sistema, abertura por identificador e marca de dispositivo remoto; no Linux, `fstatfs` e se o `statx` informa o instante de criação). Toda entrada admitida está nesse volume e nessa montagem (item 4). A garantia de "outro objeto sob o mesmo nome é outra identidade" é esta:

| Volume | Objeto preexistente movido ou ligado para o nome | Objeto apagado e recriado sob o nome | Apagar de verdade e restaurar |
|---|---|---|---|
| Windows, NTFS local | detectado | detectado: o identificador traz o número de sequência do registro da MFT, que sobe quando o registro é reaproveitado | permitidos |
| Windows, ReFS local (Dev Drive) | detectado | detectado: o identificador de 128 bits não é reaproveitado | permitidos |
| Linux, ext2/3/4, xfs, btrfs, tmpfs, f2fs ou zfs, com instante de criação no `statx` | detectado | detectado se o inode ou o instante de criação mudar | restauração permitida, exclusão definitiva recusada |
| FAT, exFAT (os dois sistemas) | não garantido: no Windows o identificador vem da posição da entrada na pasta, e um nome recriado ou renomeado para a entrada liberada herda o identificador; no Linux o número de inode do vfat e do exfat também não é guardado no disco | não garantido | recusados (`E_FS_IDENTITY_UNSTABLE`) |
| Compartilhamento de rede ou sistema de arquivos remoto | não garantido | não garantido | recusados |
| Qualquer outro, inclusive Linux sem instante de criação, overlay, FUSE, 9p (`/mnt/c` do WSL), ntfs3, ou volume que não respondeu | não garantido | não garantido | recusados |

No Windows, a classificação usa o nome informado pelo sistema de arquivos. Um sistema de arquivos em modo usuário pode se apresentar como NTFS.

O que continua sem detecção mesmo onde a identidade é estável:

- **Linux:** um objeto recriado no mesmo inode e no mesmo tique do relógio do núcleo que carimbou o objeto aprovado (o instante de criação tem a resolução do relógio grosso do núcleo, de alguns milissegundos). Se o inode for reutilizado dentro desse mesmo tique, o instante de criação pode ser igual e a troca passa despercebida, mesmo sem recuo do relógio ou privilégio de administrador. O tempo de mudança de metadados (`ctime`) e a contagem de links (`nlink`) não entram: o próprio executor muda os dois (renomear muda o `ctime` no ext4; esvaziar uma pasta muda o `nlink` dela), e a conferência depois de cada movimento passaria a falhar. O número de geração do inode (`FS_IOC_GETVERSION`) não é lido: pede `ioctl` num descritor que o executor abre sem acesso (`O_PATH`).
- **NTFS:** em tese, um registro da MFT que dê a volta nos 65 536 valores da sequência. Só troca o objeto aprovado por um objeto recém-criado, o que equivale a conteúdo reescrito no mesmo objeto, que já fica fora.
- **Nos dois:** conteúdo reescrito no mesmo objeto com o mesmo tamanho, e datas (item 11).

Nos volumes marcados "recusados", a troca pode passar despercebida. Com uma cerca mantida aberta, o executor permite a quarentena e recusa, ainda no ensaio, a restauração e a exclusão definitiva, inclusive a purga. Os itens podem ser [copiados manualmente](#restauração).

## Alterações

Só `disk.rs` altera o disco: criar pasta (falha se existe), criar arquivo novo (falha se existe), mover e remover uma entrada. Não há exclusão nem criação recursiva da biblioteca. Cada operação alcança a entrada de novo a partir da cerca e confere: estritamente abaixo do piso (a raiz de trabalho; na purga, a pasta de quarentena; e a pasta de espera da própria execução), nenhum link no caminho e, na entrada, **o mesmo objeto do inventário, com o mesmo tamanho**.

- **Só o que foi aprovado.** Um arquivo trocado por outro com o mesmo nome é recusa (objeto apagado e recriado, só onde a identidade é estável: ver [Identidade por sistema de arquivos](#identidade-por-sistema-de-arquivos)), e um arquivo que cresceu ou encolheu mantendo a identidade (escrito direto ou por outro hardlink) também (`E_FS_CHANGED`). Antes de mover uma árvore, e de novo antes de esvaziá-la, ela inteira é comparada com o inventário: nomes, identidades e tamanhos. O tamanho é conferido uma última vez na hora de remover cada entrada pelo identificador da entrada no Windows.
- **Mover nunca substitui.** No executor, a recusa de destino existente é do próprio sistema, na mesma chamada que move (`RENAME_NOREPLACE`; no Windows, renomear sem substituição). Sistema de arquivos sem essa primitiva recusa o movimento.
- **Um movimento feito é dito como feito.** Depois de o sistema aceitar o movimento, o que chegou é conferido (no Linux, por nome; no Windows o identificador movido já é a prova) e as duas pastas são sincronizadas de qualquer jeito. Se a conferência falha, o passo sai "não verificado" (`E_FS_MOVE_UNVERIFIED`): o alvo saiu do lugar e o relatório não promete onde ele está.
- **Durabilidade.** Depois de cada criação, movimento e remoção, a pasta envolvida é sincronizada (as duas, no movimento). Um passo só conta como feito depois disso; se a alteração foi feita e a sincronização falhou, sai como não confirmado (`E_FS_UNCONFIRMED`), nunca como feito.
- **O que foi criado é dito como criado.** Criar uma pasta é uma chamada só (`mkdirat`; no Windows, `NtCreateFile` com criação exclusiva) e nada é aberto depois dela: o sucesso dessa chamada é "criado". O manifesto é gravado em três passos: criar (exclusivo), escrever, sincronizar. Qualquer falha depois da criação, da pasta ou do arquivo, deixa a entrada no disco, e o relatório diz isso ("não confirmado": existe, incompleto ou sem confirmação), nunca "não criado". Em toda saída depois da criação a pasta onde a entrada está é sincronizada mesmo assim, e o detalhe diz se essa confirmação também falhou. Nenhum alvo foi movido nesse ponto.

A sonda (`Probe`, que precisa ser `Send` para o executor caber na composição compartilhada do daemon) é avisada de cada alteração: antes de qualquer abertura (`before`), depois da última conferência com os identificadores abertos (`opened`) e, nas alterações de mais de uma chamada, depois de uma chamada que já mudou o disco (`midway`: pasta ou arquivo criado, arquivo escrito, movimento feito). É por ela que os testes param a execução em qualquer passo e mexem no disco em volta de uma conferência.

### Quarentena

Mover para dentro de `<raiz de trabalho>/<quarantine_dir>` é quarentena. O destino vem do plano (`.../<16 hexadecimais>`); o executor cria dentro dele a pasta da ação, de forma exclusiva:

```
<destino>/<action_id>/manifest.json
<destino>/<action_id>/items/<caminho do alvo abaixo da raiz de trabalho>
```

- A pasta `<action_id>` é criada com falha se existir: dois pedidos iguais ficam em pastas separadas, e a repetição da mesma ação é recusada sem tocar em nada, mesmo por um executor e um diário que a esqueceram.
- A estrutura abaixo de `items` é a do alvo abaixo da raiz de trabalho: `a/build` e `b/build` não colidem.
- O manifesto lista a leva inteira: caminho original de cada item, `plan_hash`, `action_id` e o instante de `action.started`. É gravado e sincronizado, como arquivo e na pasta da leva, antes do primeiro movimento. O que está de fato na quarentena é o que existe em `items`.
- Um `action_id` que não serve de nome de pasta (com `:`, terminado em ponto, nome de dispositivo) é recusado.

### Restauração

Em volumes com identidade estável, restaurar exige licença: `fs.move` de **uma** pasta de leva para a raiz de trabalho. Cada item do manifesto que ainda está em `items` volta ao lugar de origem; as pastas de origem que sumiram são recriadas uma a uma. O lugar de cada item é julgado pelo portão (item 7 acima). Lugar de origem ocupado recusa a restauração inteira antes do primeiro movimento, e o que aparecer no lugar depois dessa conferência não é substituído. Item que não está mais na quarentena aparece no relatório como ausente. Sem nenhum item presente, recusa.

O manifesto é lido pela pasta aberta da leva, do arquivo que foi aberto: link não é seguido, tem de ser arquivo regular e a leitura para em `max_manifest_bytes`. Lido do disco é dado, não instrução: versão, identificadores e cada nome são validados; o caminho original tem de ser exatamente a raiz de trabalho mais o lugar do item em `items`; a ação do manifesto tem de ser a da pasta.

Em volumes sem identidade estável, consulte o caminho original de cada item no [manifesto da leva](#quarentena). Localize o item em `<destino>/<action_id>/items/<caminho relativo à raiz de trabalho>`, confira seu conteúdo e copie-o para a origem se ela estiver livre. Se o caminho já estiver ocupado, copie para outro local sem sobrescrever. Preserve a cópia na leva até conferir o que foi recuperado.

### Apagar de verdade

Só existe em dois casos: esvaziar a quarentena (todos os alvos dentro dela, a regra `quarantine_purge` disparada e a aprovação presente na licença) e política com `quarantine_enabled = false`. Fora disso, um `fs.delete` ou `fs.delete_recursive` que chegue sem ter sido reescrito é recusado. `fs.delete` aceita arquivo, link ou pasta vazia.

Apagar age sobre um nome dentro de uma pasta aberta. Se outro processo tira essa pasta de dentro da cerca entre a última conferência e a chamada, a exclusão vai junto. O parâmetro `definitive_delete` diz onde o executor apaga:

| Valor | O que faz |
|---|---|
| `"contained"` (padrão) | Só apaga onde o sistema segura a pasta no lugar: **Windows**. No **Linux todo apagar definitivo é recusado** (`E_FS_DELETE_UNCONTAINED`): árvore, entrada única e purga. Lá o executor só faz quarentena e restauração, e **não esvazia a quarentena**. |
| `"isolated"` | Valor aceito para compatibilidade. Exige a mesma contenção de `contained`, inclusive para uma purga já aprovada. |
| `"refuse"` | Nunca apaga de verdade. |

No Linux, uma pasta com modo `0700` continua acessível a outros processos do mesmo usuário. O executor preserva os itens na quarentena. Uma licença de exclusão definitiva é recusada ainda no ensaio, mesmo com `quarantine_enabled = false`.

Como uma árvore é apagada no Windows:

1. A árvore **não é esvaziada onde está**. É movida inteira, sem substituir nada (o mesmo movimento conferido de qualquer mover), para a pasta de espera da execução: `<raiz de trabalho>/<private_dir>/<action_id>/<n>`. A pasta `<action_id>` é criada de forma exclusiva. Os caminhos que outros processos conhecem deixam de alcançar a árvore nesse movimento.
2. Lá a árvore é comparada de novo com o inventário (nomes, identidades, tamanhos).
3. Cada pasta é aberta por identificador e, no Windows, **segurada no lugar**: ela e todas as pastas acima dela até a cerca ficam abertas sem o direito de apagar concedido a outros, então nenhuma pode ser renomeada, movida ou removida enquanto é esvaziada. Cada entrada é reivindicada pelo próprio identificador (identidade e tamanho conferidos), também sem conceder a outros o direito de apagar: da reivindicação até a remoção o sistema recusa renomeá-la ou movê-la, por qualquer nome dela. Depois disso ela é procurada de novo sob o nome, na pasta segurada, com a mesma identidade, e só então removida. Uma pasta é solta antes de ser reivindicada (as duas aberturas não convivem); quem a tirar do lugar nesse intervalo faz a reivindicação, pelo nome na pasta de cima segurada, não achar o objeto aprovado. Link é removido como link, nunca atravessado.
4. Cada pasta que perdeu entradas é sincronizada antes de ser deixada, também quando a remoção para no meio. O relatório distingue entradas vistas sair (`removed`) de entradas cuja pasta foi confirmada depois (`confirmed`).
5. No fim a pasta `<action_id>` é removida como qualquer entrada: a pasta onde ela está segurada no lugar (Windows), ela reivindicada sem conceder a outros o direito de apagar, procurada de novo sob o nome e conferida contra a identidade lida no identificador que a própria criação exclusiva devolveu, antes de qualquer outra coisa rodar: só o objeto criado pela execução é removido, nunca uma pasta posta no lugar dele depois. Se algo falha antes da remoção, ela fica e o relatório continua dizendo "criado", o que é verdade, e a execução termina com sucesso. Se a remoção foi feita e a sincronização da pasta de cima falhou, a execução falha (`E_FS_UNCONFIRMED`, etapa `Clearing`) com todos os passos feitos e a pasta marcada "removida no fim, sem confirmação".

Uma entrada única (arquivo, link, pasta vazia) é removida onde está, com a pasta dela segurada no lugar e ela mesma reivindicada do mesmo jeito (no Windows). Reivindicar falha se outro processo já tem a entrada aberta com o direito de apagar.

### Limites no Linux

No Linux a recusa de todo apagar definitivo (`E_FS_DELETE_UNCONTAINED`) vem antes de qualquer alteração — antes, inclusive, de criar a pasta privada. Três limites:

1. **Apagar interrompido não é terminado por nova ação.** No Windows, uma ação nova de apagar com o caminho das sobras como alvo termina o serviço (ver [Falha no meio e recuperação](#falha-no-meio-e-recuperação)). No Linux essa ação não existe: é recusada como todo apagar, e as sobras continuam onde estão.
2. **Sobras em `<private_dir>` (`.ads/tmp` no padrão) ficam sem limpeza.** O executor não remove nada da pasta no Linux: toda remoção pertence a um apagar definitivo, e a pasta `<action_id>` de uma execução só é removida ao fim dela onde a criação devolve a identidade do objeto criado (Windows). Nenhuma outra parte do produto lê ou limpa essa pasta.
3. **Estes testes só rodam no Windows** (`#[cfg(windows)]`): os de apagar de verdade, que o Linux recusa, e os de nomes, junção, grafia de caminho de rede ou de dispositivo e lista de acesso que só lá existem.
   - `tests/sys.rs`: `another_spelling_of_a_name_is_an_alias_not_the_entry`, `removal_takes_one_entry_and_a_link_goes_as_a_link`;
   - `tests/fence.rs`: `a_junction_on_the_way_to_the_target_is_refused`;
   - `tests/contain.rs`: `a_file_that_grew_in_quarantine_is_not_purged`, `a_tree_is_removed_in_its_holding_folder_and_every_folder_is_confirmed`, `a_tree_removal_that_stops_confirms_the_folders_it_changed`, `a_folder_being_emptied_stays_where_it_is`, `what_a_stopped_delete_left_is_removed_by_another_action`;
   - `tests/effects.rs`: `a_volume_that_cannot_be_classified_refuses_the_purge_before_the_disk`;
   - `tests/execute.rs`: `a_target_that_is_a_link_goes_away_alone`, `a_link_inside_a_deleted_tree_is_removed_and_never_entered`, `a_link_swapped_in_before_a_delete_is_caught_by_the_last_check`, `with_the_quarantine_off_a_tree_is_deleted_entry_by_entry`, `a_plain_delete_takes_a_file_or_an_empty_folder_only`, `a_recursive_delete_that_fails_in_the_middle_says_how_far_it_went`;
   - `tests/review_races.rs`: `a_link_swapped_in_after_the_last_check_cannot_redirect_a_delete`, `the_work_root_swapped_after_the_last_check_cannot_redirect_a_delete`, `the_fence_swapped_after_the_last_check_cannot_redirect_a_delete`;
   - `tests/review_approved.rs`: `an_entry_added_while_a_tree_is_being_deleted_survives`;
   - `tests/review_names.rs`: `another_case_of_a_name_is_refused`, `in_a_case_sensitive_folder_only_the_named_entry_goes`;
   - `tests/settle.rs`: `an_entry_claimed_to_be_removed_cannot_be_taken_out_of_the_fence`, `a_tree_not_verified_in_its_holding_folder_is_not_reported_as_held`, `a_holding_folder_swapped_right_after_it_was_made_is_not_removed`;
   - `tests/instructions_links.rs`: `a_registered_folder_that_is_a_junction_is_refused`;
   - `tests/instructions_targets.rs`: `one_folder_reached_through_a_mapped_drive_is_refused`, `network_and_device_paths_are_refused`;
   - `tests/instructions_footprint.rs`: `the_copy_takes_no_access_from_the_folder_and_the_file_keeps_its_own`.

### Falha no meio e recuperação

O executor para na primeira falha: não desfaz e não continua. `Failure.stage` diz até onde foi, e o relatório traz primeiro a infraestrutura (`staging`: cada pasta e o manifesto, com "pendente", "já existia", "criado", "removido no fim", "removido no fim, sem confirmação", "falhou" ou "não confirmado") e depois um passo por alvo. `Report::untouched()` responde se alguma coisa mudou no disco.

| Estado do passo | O que quer dizer |
|---|---|
| `Pending` | não tocado |
| `Done` | feito, com as pastas envolvidas confirmadas |
| `Absent` | listado no manifesto, não estava na quarentena |
| `Failed` | parou antes de mudar o alvo: ele está onde estava, inteiro |
| `Held` | um apagar definitivo parou depois de mover o alvo para a pasta de espera (`held` do passo) e conferir que ele chegou lá: o que sobrou dele está lá; `removed` e `confirmed` contam o que saiu |
| `Unconfirmed` | a alteração foi feita e o sistema não confirmou que está no disco |
| `Unverified` | o sistema fez o movimento e a conferência depois dele falhou: o alvo saiu do lugar; onde está não é prometido. Vale também para o movimento à pasta de espera: `held` é então só o lugar tentado |

| Etapa | O que mudou no disco |
|---|---|
| `Checks` | nada |
| `Staging` | nenhum alvo; as pastas e o manifesto que o relatório marca como criados ou não confirmados existem |
| `Steps` | o que os estados dos passos dizem |
| `Clearing` | todos os passos feitos; a pasta de espera da execução foi removida e a remoção não foi confirmada no disco |

O que uma nova execução encontra depois de uma interrupção:

- **A mesma ação nunca roda de novo**: o diário recusa, e a pasta da ação (na quarentena ou na pasta privada) já existe.
- **Quarentena que parou antes de o manifesto estar gravado e sincronizado**: nenhum alvo saiu do lugar. A pasta da leva fica, sem itens, com ou sem um manifesto incompleto; uma restauração dela é recusada (`E_FS_MANIFEST_INVALID` ou `E_FS_NOTHING_TO_RESTORE`) e pode ser removida por purga onde ela é permitida.
- **Quarentena que parou depois**: cada alvo está inteiro em exatamente um lugar, o de origem ou `items`. Em volumes com identidade estável, a restauração devolve os itens presentes, marca os demais como ausentes e pode ser repetida até terminar. Nos demais volumes, use a recuperação manual.
- **Restauração interrompida**: retomada por outra restauração da mesma leva.
- **Apagar definitivo interrompido**: com o passo `Held`, o que sobrou da árvore está em `<private_dir>/<action_id>/<n>`, e o relatório diz o caminho. Com o passo `Unverified`, a árvore foi mandada para esse caminho e a chegada não foi conferida: é o primeiro lugar a olhar, não um lugar prometido. Não volta sozinho para o lugar de origem. Uma ação nova de apagar com esse caminho como alvo termina o serviço; a pasta privada em si, ou uma pasta que a contém, nunca é alvo.

Os testes param a execução em cada chamada da sonda e conferem esse estado. Queda de energia de verdade não é simulada: o que se garante é a ordem das sincronizações.

O evento `action.failed` leva só o código (é o contrato); o relatório é devolvido a quem chamou.

## Modelo de ameaça

O que é garantido, por tipo de adversário. "Dentro da cerca" quer dizer: nenhuma entrada fora da pasta aberta como cerca é criada, movida, lida ou apagada pelo executor. Tudo que depende de identidade ("mesmas identidades", "outro objeto com o mesmo nome") vale com o alcance da [tabela por sistema de arquivos](#identidade-por-sistema-de-arquivos): num volume sem identidade estável só a quarentena roda, e lá um objeto apagado e recriado sob o mesmo nome, ou renomeado para a entrada liberada (FAT/exFAT), pode passar despercebido e ir para a quarentena no lugar do aprovado. A recuperação nesse volume é [manual](#restauração).

**(a) Agente descuidado, sem concorrência** (o plano está errado, mal escrito ou desatualizado; ninguém mexe no disco durante a execução). Garantido nos dois sistemas:

- nada fora da cerca nem fora da raiz de trabalho é tocado, qualquer que seja o texto do plano: link, junção, `..`, outra caixa, nome curto, outro volume e outra montagem são recusa;
- só é movido ou apagado o que foi levantado: mesmas entradas, mesmas identidades, mesmos tamanhos; mais itens ou bytes do que o aprovado é recusa;
- nada é sobrescrito: toda criação é exclusiva e todo movimento recusa destino existente;
- repositório (no alvo ou abaixo dele) não é apagado nem posto em quarentena sem a política dizer; a restauração não cria nem cobre pasta reservada;
- uma execução que para diz exatamente o que mudou, e a recuperação de itens em quarentena segue as condições da [restauração](#restauração).

**(b) Processo concorrente não hostil** (outra ferramenta, um editor, uma compilação, usando caminhos, sem intenção de enganar). Além do item (a):

- trocas feitas antes da última conferência são vistas e viram recusa (entrada nova, entrada que sumiu, outro objeto com o mesmo nome, arquivo que mudou de tamanho, link no caminho);
- trocas feitas depois da última conferência, **no Windows**, não redirecionam a operação: mover e apagar agem no identificador aberto da própria entrada, então acontecem no objeto aberto ou falham;
- **no Linux**, `renameat2` age sobre o nome dentro da pasta aberta, não sobre um objeto aberto. Uma ferramenta comum que troca a entrada sob o nome entre a comparação de identidade e a chamada (renomeia o arquivo antigo e publica outro com o mesmo nome, como faz uma compilação) faz o movimento levar a entrada nova. O que se garante é a **detecção depois**: a conferência da chegada, pelo nome no destino, não acha o objeto aprovado e o passo sai "não verificado" (`E_FS_MOVE_UNVERIFIED`). A consequência é recuperável: a outra entrada foi para a quarentena (com [recuperação](#restauração) conforme o volume) ou, numa restauração, voltou para a raiz de trabalho. O conteúdo permanece recuperável.
- um destino que aparece no último instante não é substituído;
- uma árvore a apagar é tirada do alcance dos caminhos (movida para a pasta de espera) antes da primeira remoção, e comparada de novo lá.

Não garantido em (b): o que outro processo escreve num arquivo entre a última conferência de tamanho e a chamada vai junto (para a quarentena, com [recuperação](#restauração) conforme o volume; ou é apagado, onde o executor apaga); entradas criadas dentro de uma árvore entre a comparação e o movimento vão junto com ela.

**(c) Processo hostil, do mesmo usuário, com permissão de escrita dentro da cerca**, agindo durante a execução:

- **Windows.** Não consegue redirecionar um apagar: as pastas em uso por uma remoção ficam seguradas no lugar, da cerca até a pasta que está sendo esvaziada (o sistema recusa movê-las; testado entre duas entradas e com uma entrada aberta), e cada entrada é removida pelo próprio identificador, com identidade e tamanho conferidos nele, aberto sem conceder a outros o direito de apagar: a própria entrada, arquivo ou pasta vazia, não pode ser renomeada para fora entre a reivindicação e a remoção (testado: o sistema recusa com violação de compartilhamento). Não consegue fazer um movimento sobrescrever. **Consegue**, numa quarentena, numa restauração ou no movimento de uma árvore para a pasta de espera, mover a pasta de destino entre a abertura e a chamada: o item então cai onde essa pasta estiver (não é destruído; no caso da pasta de espera, a remoção não começa, porque o caminho até ela é refeito a partir da cerca). **Consegue** também renomear a própria entrada de origem entre a reivindicação e o movimento (a reivindicação de um movimento, ao contrário da de uma remoção, deixa a outros o direito de renomear): o movimento pelo identificador a leva de onde ela estiver, inclusive de fora da cerca, para o destino. Nada é apagado nem sobrescrito por esse caminho. **Consegue** fazer a execução falhar (segurando arquivos abertos, ocupando nomes).
- **Linux.** Um descritor fixa o objeto, não o lugar, e nada segura uma pasta. O executor recusa a exclusão definitiva em todas as configurações antes de alterar o disco. Numa quarentena ou restauração o adversário **consegue** mover a pasta de origem ou de destino entre a abertura e a chamada, fazendo o item sair de ou cair em outro lugar, inclusive fora da cerca, e **consegue** trocar a entrada sob o nome entre a comparação de identidade e a chamada, fazendo outra entrada da mesma pasta ser movida (o passo sai "não verificado" quando a conferência da chegada percebe). Nada é apagado nem sobrescrito por esses caminhos.
- **Nos dois.** Não é adversário coberto quem pode trocar a própria cerca, ou uma pasta acima dela, antes de o executor ser construído ou depois (no Linux, também durante a construção, nos limites descritos em [Identificadores abertos](#identificadores-abertos-não-caminhos)), quem controla a política confiável ou o diário, nem quem tem privilégio de administrador.

## Deliberadamente fora

- **Escritor concorrente entre a última conferência e a chamada.** O tamanho de cada arquivo é conferido no levantamento, antes do movimento, de novo na pasta de espera e no identificador de cada entrada ao removê-la. O que for escrito depois dessa última leitura e antes da chamada não é visto. Fechar isso pede bloquear o arquivo contra escrita, que o executor não faz.
- **Entradas criadas numa árvore entre a comparação com o inventário e o movimento.** Vão junto com a árvore (para a quarentena ou para a pasta de espera, onde a segunda comparação as recusa antes de qualquer remoção).
- **Contenção de quarentena e restauração contra processo hostil** (item (c)): a pasta de origem ou de destino, e no Windows a própria entrada movida, podem ser movidas entre a abertura e a chamada. No Windows daria para segurá-las e reivindicar a entrada sem conceder o direito de apagar, como no apagar; não foi feito nesta entrega.
- **Apagar definitivo no Linux sob concorrência hostil.** Não há primitiva que segure uma pasta no lugar; o executor recusa. Consequência: no Linux o executor não esvazia a quarentena.
- **Volume FAT, exFAT ou de rede real.** A recusa é testada pela função de decisão com respostas sintéticas do sistema e pela execução com o volume tratado como não classificado (`Executor::with_unclassified_volume`, que só deixa mais estrito); formatar ou montar um volume desses pede privilégio. Também não foi conferido se `FileDispositionInformationEx` com semântica POSIX é aceito em FAT/exFAT: com a recusa acima, essa chamada não é alcançada lá.
- **Montagem real.** A recusa de montagem é testada pela função de decisão com respostas sintéticas do sistema; a coleta pelo `statx` só é exercitada no caso "mesma montagem". Montar de verdade pede privilégio.
- **Corte de energia real.** Garante-se a ordem das sincronizações (`fsync` de pasta no Linux, `FlushFileBuffers` no Windows), testada pela sequência de chamadas; nenhum teste corta a energia.
- **Letra de unidade remapeada no Windows** (`subst`, mapeamento por usuário): a raiz do volume é aberta pelo caminho `\\?\C:\`, e quem pode remapear a letra muda o que ela é.
- **Windows de 32 bits** (não compila) e **outros sistemas** (recusam).
- **Caminhos acima de 260 caracteres e arquivo em uso por outro processo** não têm teste. No Windows, mover uma pasta falha com acesso negado enquanto outro processo (antivírus, indexador) tem um arquivo aberto dentro dela, e segurar uma pasta falha se outro processo a tem aberta para apagar ou renomear; o executor para e relata, sem tentar de novo. Isso vale também para cada pasta do caminho da raiz do volume até a cerca durante `Executor::new`, que então falha (`Unresolved`).
- **Purga de leva com repositório**: recusada (o `.git` fica abaixo do primeiro nível da leva). Falta definir como se esvazia.
- **Custo.** Cada entrada de uma árvore é aberta várias vezes (levantamento, comparações, alteração), cada pasta apagada recebe uma sincronização, e no Windows conferir a grafia de um nome lista a pasta onde ele está, inclusive cada pasta da raiz do volume até a cerca na construção.
- **Raiz de trabalho.** A cerca é a fronteira confiável; a raiz de trabalho continua vindo do plano (limitada pela cerca).

## Códigos de `action.failed`

Um código nunca muda de sentido; motivo novo ganha código novo.

| Código | Quando |
|---|---|
| `E_FS_STARTED_MISMATCH` | o evento entregue não é o `action.started` da licença |
| `E_FS_JOURNAL_REFUSED` | o diário não registrou o consumo da licença |
| `E_FS_PERMIT_REUSED` | este executor já recebeu uma licença da mesma ação |
| `E_FS_PATH_STYLE` | caminho no estilo de outro sistema |
| `E_FS_OUTSIDE_FENCE` | caminho fora da cerca |
| `E_FS_OUTSIDE_WORK_ROOT` | alvo, destino ou entrada que não está estritamente dentro da raiz de trabalho |
| `E_FS_LINK_IN_PATH` | link simbólico, junção ou ponto de reanálise no caminho |
| `E_FS_NOT_PHYSICAL` | o nome não é o que a pasta lista (outra caixa, nome curto) ou não é um nome |
| `E_FS_OTHER_VOLUME` | o caminho entra em outro volume |
| `E_FS_MOUNT_POINT` | o caminho entra em outra montagem, ou o sistema não informa a montagem |
| `E_FS_MISSING` | o alvo, ou uma pasta no caminho, não existe |
| `E_FS_NOT_A_DIRECTORY` | algo que não é pasta onde tinha de haver uma |
| `E_FS_SPECIAL_FILE` | dispositivo, soquete ou pipe |
| `E_FS_UNSUPPORTED` | operação, ou forma dela, que este adaptador não executa |
| `E_FS_OVERLAPPING_TARGETS` | um alvo dentro de outro |
| `E_FS_POLICY_DENIES` | a política confiável nega o plano da licença, ou o lugar real de um item |
| `E_FS_APPROVAL_MISSING` | a política confiável exige aprovação e a licença não traz |
| `E_FS_QUARANTINE_BYPASSED` | apagar de verdade o que a política manda para a quarentena |
| `E_FS_FACTS_CONTRADICT_PLAN` | o disco contradiz o declarado de um jeito que muda o veredito |
| `E_FS_FACTS_CLASSIFICATION_BUDGET` | os repositórios encontrados no disco fazem o plano exceder o orçamento de classificação antes da primeira alteração |
| `E_FS_NESTED_REPOSITORY` | defesa em profundidade contra repositório aninhado. A reclassificação normalmente recusa antes com `E_FS_FACTS_CONTRADICT_PLAN` e a regra `repository_root` |
| `E_FS_OVERFLOW` | uma contagem de itens ou de bytes não cabe em 64 bits |
| `E_FS_ACTION_ID_UNUSABLE` | o `action_id` não serve de nome de pasta |
| `E_FS_DESTINATION_TAKEN` | a pasta da ação (na quarentena ou na pasta privada), ou um lugar dentro dela, já existe |
| `E_FS_NOT_EMPTY` | `fs.delete` de pasta com conteúdo |
| `E_FS_MANIFEST_INVALID` | manifesto ausente, que não é arquivo, grande demais, malformado ou que não casa com a pasta |
| `E_FS_MANIFEST_TOO_LARGE` | o manifesto da leva passaria do limite que o executor lê de volta |
| `E_FS_RESTORE_PLACE_TAKEN` | o lugar de origem de um item está ocupado |
| `E_FS_NOTHING_TO_RESTORE` | nenhum item do manifesto está na quarentena |
| `E_FS_CHANGED` | a entrada não é o objeto aprovado, tem outro tamanho, ou a árvore dela tem algo a mais ou a menos |
| `E_FS_MOVE_UNVERIFIED` | o sistema fez o movimento e a conferência depois dele falhou |
| `E_FS_DELETE_UNCONTAINED` | apagar definitivo onde o sistema não segura a pasta no lugar, ou com `definitive_delete = "refuse"` |
| `E_FS_DISPLACED` | uma pasta que estava sendo esvaziada não está mais onde o executor a pôs |
| `E_FS_UNCONFIRMED` | a alteração foi feita, mas o sistema não confirmou que está no disco |
| `E_FS_TOO_DEEP` | árvore ou caminho inspecionado no planejamento mais fundo que `max_depth` |
| `E_FS_PLAN_ENTRY_LIMIT` | inspeção do plano excede `max_plan_entries` ao examinar alvos e listar nomes, inclusive os que um curinga não seleciona |
| `E_FS_EFFECTS_CHANGED` | o que as conferências acharam não é o registro de efeitos aprovado: entrada nova ou removida, outro objeto sob o mesmo nome (identidade, com o alcance da [tabela por sistema de arquivos](#identidade-por-sistema-de-arquivos)), outro tamanho de arquivo, manifesto mudado |
| `E_FS_EFFECTS_TOO_LARGE` | o registro de efeitos de um ensaio passaria de `max_effects_bytes` |
| `E_FS_IDENTITY_UNSTABLE` | apagar de verdade ou restaurar num volume cuja identidade não separa um objeto recriado do que ele substituiu: FAT, exFAT, rede ou sistema de arquivos não classificado |
| `E_FS_IO` | o sistema operacional recusou a operação |

## O que não é executado

Recusado inteiro, por falta de definição (o caminho mais restritivo): alvo com curinga; `fs.overwrite`; `fs.clean_untracked`; `fs.move` para destino que não seja a quarentena nem uma restauração; alvo em raiz permitida fora da raiz de trabalho; alvo que contém um repositório abaixo do primeiro nível; alvo que é a pasta privada do executor ou a contém; apagar definitivo no Linux; apagar definitivo e restauração em volume sem identidade estável; no Windows, caminho escrito em caixa diferente da que está no disco; sistema que não seja Linux nem Windows de 64 bits.

## Bloco de instruções

`instructions::Targets` grava o bloco entre `<!-- ads:begin instructions vN -->` e `<!-- ads:end -->` no arquivo global de instruções de uma ferramenta, nas condições da [ADR 0031](../../../docs/adr/0031-managed-instructions-block-exception.md). Recebe o texto já renderizado, uma string por alvo; quem renderiza e de onde vem a lista de alvos fica fora deste crate.

```
Targets::new(vec![(Tool::Claude, "<pasta>/CLAUDE.md")], Settings::defaults())
targets.plan(arquivo, texto_renderizado) -> Plan { change, before, diff, block_bytes, max_block_bytes }   // nada é gravado
targets.apply(&plan, "AAAA-MM-DD", |passo: Step| -> Decision) -> Applied { change, backup }
                                       // ou Err(Unconfirmed { change, backup, cause }) se falhar depois de gravar
```

- **Alvos fechados.** Só os caminhos absolutos da lista, comparados exatamente. O nome do arquivo tem de ser, letra por letra, o da ferramenta: `CLAUDE.md` (Claude Code), `AGENTS.md` (Codex) e `GEMINI.md` (Antigravity), fixos no código. Caminho com `..`, de rede ou de dispositivo (`\\servidor\...`, `\\?\`, `\\.\`), nome curto 8.3, variável ou de outro sistema é recusado (`BadPath`), pela mesma normalização de texto do portão. Duas grafias que o sistema trata como o mesmo arquivo (no Windows, a caixa das letras ASCII) são um alvo repetido (`DuplicateTarget`). Cada pasta tem um alvo só, como pede a ADR: um segundo alvo na mesma pasta é recusado (`SharedFolder`), comparando as pastas exatamente e, no Windows, também com a caixa das letras ASCII dobrada (outras equivalências do sistema, como letras não ASCII, não são dobradas), para o produto não criar outro arquivo nem cópias na pasta de uma ferramenta. O registro compara só texto; a mesma pasta por dois caminhos que o texto não iguala (bind mount no Linux, letra de unidade mapeada no Windows) é recusada em `plan` e `apply`, com o mesmo `SharedFolder`, pela identidade das pastas abertas, antes de ler o arquivo e de pedir decisão. Se a pasta de outro alvo não puder ser aberta ou identificada (sem acesso, link ou junção no caminho, nome em outra caixa no Windows), não há prova de que é outra pasta e a operação é recusada (`UnknownFolder`) até o registro ser corrigido; uma pasta que não existe não é a mesma e não impede os outros alvos. Duas montagens que o sistema apresenta como volumes diferentes, como um compartilhamento de rede montado duas vezes, têm identidades diferentes e não são reconhecidas. A pasta de um alvo dentro da de outro também é recusada (`NestedTarget`): no Windows, chegar à de dentro listaria a de fora. Pelo mesmo motivo, um alvo cuja pasta fique abaixo de uma pasta de ferramenta (`.claude`, `.codex` ou `.gemini`, em qualquer caixa, fixas no código) é recusado no registro, antes de qualquer acesso ao disco (`InsideToolFolder`): só o arquivo direto dessa pasta é aceito, então um perfil em `~/.codex/perfis/p` ou o `~/.gemini/config/GEMINI.md` não podem ser alvos. Esse arquivo direto tem de ser o da própria ferramenta: um `AGENTS.md` em `~/.claude`, mesmo sozinho na lista, é recusado (`OtherToolFolder`). Lista vazia recusa tudo.
- **Só o arquivo.** A pasta é aberta como a cerca: a partir da raiz do volume, nome a nome, cada um relativo à pasta aberta antes. Link ou junção em qualquer pasta do caminho, algo que não seja pasta ou, no Windows, nome em caixa diferente da que está no disco: recusa (`BadFolder`). No Windows cada pasta do caminho fica segurada no lugar enquanto a pasta registrada está aberta; nos dois sistemas os nomes são percorridos uma segunda vez e cada um tem de ser o objeto da primeira. A pasta registrada nunca é listada nem criada (no Windows as de cima são listadas, para conferir a grafia). As pastas dos outros alvos são abertas do mesmo jeito, só para ler a identidade. Dentro dela só o arquivo de instruções e as cópias são abertos ou criados, por nome relativo à pasta aberta, nunca por caminho; nada é movido nem apagado, e nenhum outro arquivo é criado, nem temporário.
- **Arquivo comum.** Link, junção, ponto de reanálise, algo que não seja arquivo comum, arquivo com mais de um vínculo físico, arquivo maior que `max_file_bytes` ou que não seja UTF-8: recusa. A conferência é feita no identificador aberto, o mesmo que é lido, e refeita nele depois de cada decisão do portão, antes da cópia e antes da gravação.
- **Marcadores.** Sem marcador, o bloco é acrescentado ao fim; com um par, só o trecho entre eles muda e o resto fica byte a byte; arquivo ausente é criado só com o bloco. Uma marca de ordem de bytes (BOM UTF-8) no começo do arquivo não conta como parte da primeira linha e é mantida na gravação; em outro lugar, antes de um marcador, ele é recusado como no meio de uma linha. Marcador sem par, repetido, fora de ordem, no meio de uma linha ou de versão mais nova que a do texto renderizado: nada é gravado. O texto renderizado também precisa ser um bloco só.
- **Ensaio.** `plan` lê o arquivo e devolve a mudança (`Create`, `Append`, `Replace`, `Unchanged`), o SHA-256 do que leu e o diff só do bloco: o texto fora dele nunca entra no plano, e o `Debug` do plano não mostra conteúdo.
- **Decisão do portão.** Gravar só acontece com `Decision::Allowed` de quem chama, pedida a cada passo (`Step`): `Write { into }` depois de conferir a pasta e o arquivo e antes de gravar qualquer coisa, inclusive a cópia; e `Backup { of, into }`, com o nome exato da cópia, antes de criá-la. `RequiresApproval` e `Denied` recusam com `NotAuthorized`; a confirmação sobre a lista de alvos (ADR 0031, item 6) é resolvida por quem chama antes de responder `Allowed`. Sem permissão para gravar, nada muda; sem permissão para a cópia, ela não é criada e nada mais é gravado.
- **Aplicar.** `apply` recusa um plano cujo texto novo passe do `max_file_bytes` do próprio `Targets` (`TooLarge`), reabre o arquivo e confere que ele é o mesmo objeto lido no ensaio (identidade) e tem o mesmo SHA-256; se o arquivo mudou, foi trocado por outro com os mesmos bytes ou apareceu depois de um ensaio que o via ausente, nada é gravado nem pedido ao portão. Depois da decisão do portão, o arquivo é conferido de novo antes da cópia. Um plano `Unchanged` abre só para leitura (arquivo somente leitura passa) e não pede decisão nem grava; para mudar, abre para leitura e escrita, sem outro escritor no Windows. Antes de mudar um arquivo existente, cria de forma exclusiva a cópia no primeiro nome livre `<arquivo>.antes-AAAA-MM-DD` (depois `-2`, `-3`, até `max_backups`), grava e sincroniza; se a cópia falha, nada é gravado no arquivo, e uma cópia que falha no meio fica com o nome, porque cópias nunca são apagadas. Depois confere o arquivo de novo, grava, sincroniza e relê para conferir. Uma falha depois que o arquivo foi criado ou começou a ser regravado (na gravação, na sincronização, na releitura ou na conferência do que foi relido) não é "nada gravado": sai como `Unconfirmed { change, backup, cause }`, o equivalente do `E_FS_UNCONFIRMED` do executor, com a mudança feita, o caminho exato da cópia do texto anterior (`None` quando o arquivo foi criado) e o erro de origem; o arquivo pode já ter o texto novo ou parte dele, e restaurar é copiar de volta essa cópia, não a última `-N` do dia. Os demais erros de `apply` vêm de antes da gravação, com o arquivo intacto. Aplicar de novo o mesmo texto não muda nada, não cria cópia e não pede decisão. Nada é apagado.
- **Permissões.** No Linux a cópia e o arquivo criado nascem com modo `0600`, na própria criação, e o modo é reposto pelo descritor da criação, para a umask não tirar a leitura do dono. No Windows nascem com o usuário do processo como dono e uma lista de acesso protegida só com ele, sem herdar nada da pasta. Um arquivo existente é regravado no lugar e mantém dono, modo, lista de acesso e fluxos alternativos. `utc_day` dá a data UTC para o nome da cópia.
- **Gravação.** O texto novo é gravado no próprio arquivo, pelo identificador aberto e conferido: do início, depois o tamanho é cortado ao do texto novo, e o arquivo é sincronizado. No Windows esse identificador não deixa outro escritor abrir o arquivo do ensaio até o fim da gravação. Antes de gravar, o arquivo é relido e o nome tem de ser ainda o objeto lido: no Linux, um editor que salva por troca atômica deixa o descritor aberto no objeto antigo, e é a identidade do nome que acusa a troca. Arquivo ausente é criado de forma exclusiva, o que recusa um arquivo que apareceu depois do ensaio. Uma queda no meio da gravação pode deixar um pedaço: o arquivo existente volta pela cópia; um arquivo criado pela metade fica com marcador sem par e é recusado (`BadMarkers`) até ser corrigido à mão. `Targets::with_probe` recebe um `Probe`, avisado por `midway` com `Mutation::WriteFile` e `Midway::Written` logo depois da gravação, antes da sincronização da pasta e da releitura: é por ele que os testes fazem `apply` falhar ou mudam o arquivo nesse ponto. No fim, o nome relido tem de ser ainda o objeto gravado, com o texto do plano.
- **Janela residual.** No Linux, sem trava obrigatória, uma edição feita no lugar entre a conferência final e a gravação é sobrescrita sem aviso, e a cópia do dia não a contém; uma troca atômica do editor nesse intervalo fica no nome, e a releitura acusa (`Unconfirmed`). No Windows o identificador aberto sem outro escritor fecha essa janela. Gatilho, limite e plano B em [riscos](../../../docs/risks.md#bloco-de-instruções-na-pasta-da-ferramenta).

| Chave | Padrão | Uso |
|---|---|---|
| `max_file_bytes` | 1048576 | Maior arquivo lido ou gravado. |
| `max_backups` | 99 | Cópias do mesmo dia antes de recusar. |
| `max_diff_cells` | 1000000 | Tamanho máximo da tabela do diff do bloco; acima dele o diff lista o bloco velho como removido e o novo como acrescentado. |
| `max_block_bytes` | 8192 | Maior bloco gerenciado, do marcador de abertura ao de fechamento. Acima dele `plan` e `apply` recusam com `BlockTooLarge { bytes, cap }` e nada é gravado. |

Uma camada do usuário em `Settings::from_toml_str` sobrepõe as chaves; zero e chave desconhecida são recusados.

## Compactação de saída

`compaction::AgentSettings` liga e desfaz, num arquivo JSON de configurações de agente (chaves `hooks` e `env`), a opção que a [política do núcleo](../../core/README.md#compactação-de-saída-de-comandos) permitir. Quem a chama é o [comando](#comando-que-liga-e-desfaz) abaixo; nenhum compactador é distribuído ou instalado.

```
AgentSettings::new(Settings::defaults(), pastas_de_conta)
settings.plan_enable(política, pedido, hook) -> Plan { change, added, reformats }   // nada é gravado
settings.apply(&plan, "AAAA-MM-DD", |passo: Step| -> Decision) -> Option<Receipt>   // None: nada a mudar
settings.plan_undo(&receipt) -> Plan                                                // aplicado pelo mesmo apply
```

- **Arquivo.** Caminho absoluto dado por quem chama, de um arquivo que já existe; nunca é criado nem apagado. Um arquivo com nome de login (`.claude.json`, `.credentials.json`, `auth.json` ou `oauth_creds.json`) é recusado (`LoginFile`). Um caminho com nome que começa com `.claude`, `.codex`, `.copilot`, `.gemini` ou `.qwen`, ou dentro de uma pasta de conta informada, é recusado (`ToolFolder`). Os nomes são os de [`cli_login`](../../core/src/cli_login.rs), comparados sem diferenciar maiúsculas, antes de qualquer acesso ao disco: a [ADR 0031](../../../docs/adr/0031-managed-instructions-block-exception.md) não libera as configurações dessas pastas. O uso previsto é um arquivo do próprio produto, passado à ferramenta na abertura da sessão. As pastas de conta são comparadas por texto.
- **O que entra.** Um grupo em `hooks.PreToolUse` para `Bash`, com as regras `if` dos comandos permitidos (uma só, `git *`, para os de git, que aceitam opções antes do subcomando), e em `env` as variáveis que desligam a telemetria do compactador, exigidas enquanto `proxy_telemetry = false`. `added` mostra exatamente isso. Um grupo anterior do próprio produto (mesmo programa e argumentos, só com o que o produto grava, para qualquer lista de comandos) é substituído; `removed` mostra o que sai.
- **Entrada de outro.** Outro grupo que possa valer para `Bash` (sem `matcher`, `*`, expressão regular ou lista com `Bash`), variável já definida com outro valor (no Windows, o nome é comparado sem diferenciar maiúsculas) ou `disableAllHooks: true`: recusa (`Foreign`), sem gravar. O programa do hook precisa ser um caminho absoluto do próprio sistema (`BadProgram`).
- **Confirmação e cópia.** Como no [bloco de instruções](#bloco-de-instruções): `Decision::Allowed` para gravar e para copiar, cópia `<arquivo>.antes-AAAA-MM-DD` antes de gravar, recusa se o arquivo mudou desde o ensaio e releitura no fim. Valem `max_file_bytes` e `max_backups` da tabela acima; `plan_enable` e `apply` recusam (`TooLarge`) um texto novo acima de `max_file_bytes`, sem gravar nem pedir ao portão. Também recusam (`BadPath`) um arquivo cujo caminho de cópia passaria do limite de um caminho, porque não haveria como desfazer.
- **Formatação.** Ligar regrava o JSON com chaves em ordem alfabética e recuo padrão; `reformats` avisa quando isso muda o resto do arquivo. Os valores não mudam.
- **Desfazer.** Devolve byte a byte a cópia registrada no `Receipt`, que quem chama guarda. É recusado se o arquivo foi editado depois (`Changed`) ou se a cópia não é a registrada (`BadBackup`); nesses casos, restaure a cópia à mão. Não consulta a política: desligar é sempre permitido. Por isso o recibo de um desfazer é recusado (`UndoReceipt`): para ligar de novo, use `plan_enable`, que consulta a política.
- **Limite.** A regra `if` olha só o começo do comando, e a ferramenta executa o hook quando não consegue separar a linha. Por isso o programa do hook precisa consultar `decide` a cada comando: é ele que barra `git log -p`, `git status && git diff` e argumento em pasta restrita. Esse programa é o [`ads-compaction-hook`](../claude/README.md#hook-de-compactação-de-saída). Quem roda o compactador é o shell da ferramenta, não o hook: ainda não está verificado se `env` chega a ele.

### Uma chave só

`AgentSettings::plan_key(arquivo, edição)` ensaia o acréscimo ou a retirada de uma chave, e o mesmo `apply` grava, com as regras de arquivo, confirmação e cópia acima. A `edição` é uma função de texto para texto: as de `settings_key` e `settings_key_toml` do núcleo, ou o `enable` e o `disable` da linha de status de um adaptador. Nada chama `plan_key` ainda.

- **Só um trecho.** A edição tem de acrescentar ou retirar um único trecho contínuo; outra é recusada (`NotOneStretch`). O resto do arquivo fica byte a byte como estava. `added` ou `removed` mostra só esse trecho.
- **Valor de outro.** A recusa da edição volta em `Key` (`ForeignValue`, por exemplo), sem gravar.
- **Desfazer.** Pela edição que retira a chave: vale mesmo que o resto do arquivo tenha mudado depois, e também faz cópia. Quem chama guarda o valor gravado. `plan_undo`, com o recibo, só serve enquanto o arquivo não mudou.
- **Pastas das ferramentas.** Continuam recusadas: gravar nelas depende da [ADR 0041](../../../docs/adr/0041-status-line-settings-writes.md), que segue proposta.

### Comando que liga e desfaz

`ads-compaction-setting` liga a opção para as sessões de um papel, registra a [medição do tamanho das saídas](#medição-do-tamanho-das-saídas) e desfaz qualquer das duas pelo recibo.

```
ads-compaction-setting enable --role R --policy F --instructions F --settings F --receipt F --scan F
                              --hook P --compactor P --work-folder D... [--account-folder D]...
                              [--telemetry-off NOME=VALOR]... [--confirm CÓDIGO]
ads-compaction-setting record-sizes --role R --policy F --instructions F --settings F --receipt F
                              --recorder P --size-log F.sizes --work-folder D... [--account-folder D]...
                              [--confirm CÓDIGO]
ads-compaction-setting undo   --receipt F [--account-folder D]... [--confirm CÓDIGO]
```

- Todos os caminhos são absolutos. Sem `--confirm` é um ensaio: mostra o que muda e o código que confirma exatamente essa mudança; nada é gravado. O código de `enable` deixa de valer se o arquivo de configurações mudar; o de `undo` vale só para o arquivo e a cópia mostrados.
- `enable` recusa antes do ensaio: registro de varredura ausente ou reprovado pela [política](../../core/README.md#compactação-de-saída-de-comandos) (o hash é calculado sobre o arquivo de `--compactor`), papel que não optou (`enabled_roles` vem vazia) e pasta restrita de `--instructions`, comparada por texto e com os links resolvidos (numa pasta que ainda não existe, os links da parte que existe; se não der para resolver, recusa). `--hook` e `--compactor` têm de ser programas que rodam, pelo mesmo critério do hook.
- Os arquivos lidos (`--policy`, `--instructions`, `--scan`, `--receipt`) e o recibo criado seguem as recusas do arquivo de configurações: nunca um arquivo de login nem dentro de pasta de ferramenta ou de conta, e sem link no caminho. `--hook` e `--compactor` podem ser links, mas o destino passa pelas mesmas recusas antes de ser lido.
- `--receipt` tem de ser um arquivo novo, criado antes da gravação; é o que `undo` usa. Se a gravação falhar, o arquivo reservado fica (nada o apaga); se o recibo não puder ser salvo depois de ligar, a mensagem diz qual cópia copiar sobre qual arquivo. A cópia `.antes-AAAA-MM-DD` leva o dia em UTC.
- As regras de permissão do usuário não são lidas nem copiadas: o hook mantém o comando original dentro do reescrito, e as de negar e de perguntar continuam valendo ([permissão](../claude/README.md#hook-de-compactação-de-saída)). As de permitir não cobrem o compactador. O hash é conferido ao ligar e, pelo hook, a cada comando.

#### Medição do tamanho das saídas

Desligada por padrão: só `record-sizes` a registra, e `enable` nunca. Ela grava, no mesmo arquivo de `--settings`, o [`ads-output-size record`](../claude/README.md#tamanho-das-saídas) (`--recorder`) em `hooks.PostToolUse` e `hooks.PostToolUseFailure`, só para `Bash`, a única ferramenta cuja saída a compactação muda. Não exige compactação ligada, varredura nem compactador.

- Valem as regras de `enable`: o papel tem de estar em `enabled_roles`, pasta restrita é recusada (também para o `--size-log`, por texto e com os links resolvidos), e ensaio, confirmação, cópia, recibo e `undo` são os mesmos. O `--size-log` é um caminho absoluto `.sizes`, fora de pasta de ferramenta ou de conta, numa pasta que existe; se já existir, tem de ser um arquivo comum, e não pode ser o `--receipt` nem o `--settings`. O hook guarda o caminho com os links resolvidos, e `record-sizes` não exige comando na lista de compactação.
- Repetir com outro `--size-log` substitui o registro anterior do mesmo programa. Os outros hooks ficam.
- Cada recibo desfaz só a última gravação do arquivo, então desfaça na ordem inversa. Para comparar: `record-sizes` com o arquivo de antes, rode as sessões, `undo`, `enable`, e `record-sizes` com o arquivo de depois.

O registro de `--scan` é um TOML preenchido por quem fez a varredura:

```toml
binary_sha256 = "<64 dígitos hex>"     # do binário construído do commit varrido ou publicado para ele
source_commit = "<id completo>"
binary_origin = "built_from_source"    # ou "published_checksum"
reported = 1                           # itens que a varredura apontou; 0 é aprovação
reads_session_stores = false
[[accepted]]                           # um por item apontado
item = "..."
reason = "..."
```

## Organização de pasta

`organize::Organizer` executa no disco o plano que [`ads_core::organize`](../../core/README.md#organização-de-pasta) faz para uma pasta escolhida ([ADR 0029](../../../docs/adr/0029-installer-v0-1-0.md), item 5). Nenhuma licença de execução do portão entra aqui: a autorização é o consentimento por item que o registro `record.organize-plan:1` carrega, e a política do portão continua julgando o plano de forma pura, pela cerca do planejador, antes e durante a aplicação.

```
Organizer::new(pasta escolhida)            // abre a cerca nome a nome, como a do executor
organizer.list(teto) -> Vec<Entry> | Stop   // a listagem do ensaio, a mesma da aplicação
organizer.read(nome, teto em bytes) -> bytes | Stop // só arquivo regular com um único nome, sem seguir link
organizer.apply(registro, política, cerca) -> Outcome | ApplyFailure { stop, outcome }
```

- **A listagem do ensaio é a da aplicação.** `list` abre a cerca e lista o primeiro nível pelos mesmos identificadores abertos e com a mesma classificação que a aplicação usa, sem seguir link e sem alterar nada; lê no máximo `teto` + 1 nomes, para o planejador recusar a pasta acima do teto sem ler o resto.

- **O ensaio não toca em nada.** Um registro ainda em ensaio, ou sem nenhum item consentido, devolve um `Outcome` vazio sem nenhum acesso ao disco: quem decide é o `executable` do núcleo, que é puro.
- **A listagem de agora tem de planejar o mesmo registro.** Com itens consentidos, a aplicação abre a cerca — que tem de ser exatamente a pasta que o `root` do registro nomeia — e lista as entradas do primeiro nível por identificadores abertos, sem seguir link. Essa listagem é planejada de novo, com a mesma política: os movimentos (qualquer que seja o consentimento) e os itens pulados têm de ser os do registro. Entrada nova, entrada que sumiu, arquivo que virou link ou pasta, pasta que virou repositório ou que agora lista uma credencial de CLI: `E_FS_CHANGED`, com o disco intacto.
- **Conferência antes da primeira alteração.** A pasta de cópias deste plano (`<backup_dir>/<id do plano>`) e o destino de cada item consentido têm de estar livres, e nada no caminho até eles pode ser arquivo ou link (`E_FS_NOT_A_DIRECTORY`, `E_FS_LINK_IN_PATH`). Nenhuma criação substitui nada.
- **Por item: cópia primeiro, movimento depois.** A pasta de cópias do plano é criada de forma exclusiva — uma segunda execução do mesmo plano é recusa — e cada item consentido é copiado byte a byte para `<backup_dir>/<id do plano>/<nome>` (criação exclusiva, cópia confirmada no disco) antes de ser movido para `<categoria>/<nome>` pelo movimento que nunca substitui. Depois do movimento, a conferência: o destino tem de guardar o mesmo objeto (identidade), e a cópia tem de ser um arquivo regular do mesmo tamanho.
- **Falha no meio.** A execução para na primeira falha, sem desfazer e sem continuar: `ApplyFailure.outcome` diz o que foi movido (cada item com o seu destino e a sua cópia), qual item falhou e quais não foram tentados. Nenhum item se perde: cada um está onde estava ou onde o plano disse, e os já movidos têm a cópia de segurança no disco.
- **Fronteiras.** São as da cerca do executor: abertura por um nome relativo à pasta aberta, link nunca seguido nem movido (o planejador já os exclui, e a relistagem recusa os que apareceram depois), mesmo volume e mesma montagem, arquivo especial recusado (`E_FS_SPECIAL_FILE`), e nenhuma entrada criada, movida ou tocada fora da pasta escolhida.

## Leitura para o grafo

`WorkspaceTree` é a porta de leitura da [varredura do grafo](../../core/src/graph/scan.rs): resolve a pasta dada, abre-a nome a nome e entrega só metadados (nome, tipo, data de alteração, tamanho) e o texto de um arquivo até o limite pedido. Nada é gravado. Link, junção, ponto de nova análise (inclui arquivo de nuvem ainda não baixado) e outro ponto de montagem aparecem só pelo nome e não são abertos; no Windows, um arquivo com vários nomes (vínculo físico) é um arquivo comum. O que é secreto ou fora do escopo é decidido pela varredura, não aqui. Os tetos vêm de `defaults/graph-scan.toml`. Ainda não há comando que a chame.

## Testes

Todo teste que toca o disco está em `tests/` e trabalha numa pasta própria sob `CARGO_TARGET_TMPDIR` (`<tmp>/ads-fs/<teste>-<pid>-<nanos>-<n>/{fence,outside}`), criada por ele e nunca removida. A cerca é `fence`; `outside` é a irmã para onde os links e as trocas apontam, com uma sentinela que tem de sobreviver. A "pasta do usuário" é o texto `<fence>/fake-home`. A junção do Windows é criada com `mklink /J`; onde o sistema recusa criar link simbólico ou pasta sensível a maiúsculas, o teste avisa `SKIPPED` e sai.

Os testes Linux verificam que um arquivo substituído durante o movimento fica recuperável e que uma purga com `definitive_delete = "isolated"` preserva a leva. Os que só rodam no Windows estão listados em [Limites no Linux](#limites-no-linux).

| Arquivo | O que prova |
|---|---|
| `tests/effects.rs` | efeitos aprovados: entrada a mais, item a mais no manifesto, objeto preexistente movido para o nome, link trocado, arquivo apagado e recriado com o mesmo tamanho (no Linux, cenário com reaproveitamento imediato de inode, ignorado por padrão), e volume não classificado recusando purga e restauração e ainda fazendo quarentena |
| `tests/sys.rs` | a camada de sistema sozinha: abrir sem seguir link, identidade, grafia, leitura limitada; criar sem seguir um link pendente posto no nome, mover sem substituir e apagar pelo que está aberto; uma pasta segurada não sai do lugar (Windows) e uma só aberta sai (os dois) |
| `tests/instructions.rs` | bloco de instruções em pastas temporárias: texto fora dos marcadores intacto, ensaio sem gravação (nomes, bytes e datas iguais), recusa de caminho fora dos alvos e de nome diferente do documentado, recusa de pasta abaixo de uma pasta de ferramenta (`.claude`, `.codex`, `.gemini`) sem listar nada, recusa da mesma pasta por dois caminhos (letra mapeada no Windows; bind mount no Linux, pulado com aviso onde o sistema nega um espaço de montagem próprio) e de alvo ao lado de outro com pasta não identificada, pasta ausente de outro alvo aceita, idempotência, arquivo ausente criado só com o bloco, pasta nunca criada, marcadores inválidos, arquivo mudado depois do ensaio, cópia que não sobrescreve, vínculo físico, link e junção, nada gravado sem decisão `Allowed` (criar e substituir), gravação pedida ao portão em cada aplicação que muda o arquivo, arquivo que aparece enquanto o portão decide mantido, vínculo físico criado enquanto o portão decide a gravação ou a cópia recusado antes de gravar, link pendente posto no nome enquanto o portão decide não seguido ao criar o arquivo nem a cópia, aplicação interrompida no meio sem deixar outro arquivo na pasta, arquivos sentinela na pasta da ferramenta (fechados ao processo durante a aplicação) intactos e nenhum nome novo além do arquivo e das cópias em criar, acrescentar, substituir, plano sem mudança, arquivo mudado e portão recusado, falha ou arquivo mudado depois da gravação devolvidos como `Unconfirmed` com o caminho da cópia (substituir e criar), criação recusada antes de gravar ou pedir decisão quando o alvo já existe, plano sem mudança aplicado a arquivo somente leitura, recusa de `..`, de caminho de rede ou de dispositivo (Windows) e de alvo repetido em outra caixa (Windows), link ou junção acima da pasta registrada, também posto depois do ensaio; no Windows, lista de acesso do arquivo regravado igual à de antes e cópia sem o que a pasta concede; no Linux, troca atômica do arquivo antes da gravação, modo `0600` do arquivo criado e modo mantido do arquivo regravado |
| `tests/graph_tree.rs` | a leitura para o grafo: limite da listagem e do arquivo, link de pasta só nomeado, varredura de uma pasta com segredo e pasta opaca |
| `tests/fence.rs` | a cerca, só com conferências (`rehearse`, `measure`): nenhuma alteração |
| `tests/execute.rs` | quarentena, restauração, apagar, falha no meio, ordem com o log |
| `tests/review_races.rs` | troca depois da última conferência e destino que aparece no último instante |
| `tests/review_approved.rs` | entrada não aprovada e licença usada duas vezes |
| `tests/review_refusals.rs` | recusa antes de qualquer alteração: repositório aninhado, limites do planejamento, raiz de trabalho forjada |
| `tests/review_manifest.rs` | manifesto que não seria lido de volta ou que é um link |
| `tests/review_crashes.rs` | parada em cada passo e falha relatada como é |
| `tests/review_names.rs` | nomes fora do ASCII e longos, arquivo somente leitura, outra caixa |
| `tests/contain.rs` | contenção: cerca aberta nome a nome, arquivo que cresceu, movimento não verificado, manifesto parado depois de criado, árvore apagada na pasta de espera com cada pasta sincronizada, pasta em esvaziamento que não sai do lugar, padrão por sistema, restauração sobre pasta reservada |
| `tests/settle.rs` | o que fica decidido no objeto aberto: cerca cujo caminho se mexe durante a travessia, entrada reivindicada para remoção que não sai da cerca, movimento à pasta de espera não verificado, remoção protegida e relatada da pasta de espera, pasta ou manifesto parado depois de criado com a pasta de cima confirmada, pasta de espera trocada logo depois de criada, identificadores devolvidos depois de uma falha |
| `tests/organize.rs` | o plano de organização aplicado: ensaio e plano sem consentimento não tocam em nada, consentimento parcial com cópia de segurança por item, destino existente recusado antes de qualquer alteração, item trocado por link e entrada nova depois do plano, categoria de destino que é link, link deixado onde está, movimento e cópia parados no meio com o relatório do que foi movido e do que não foi tentado, pasta que não é a raiz do registro, segunda execução do mesmo plano |
