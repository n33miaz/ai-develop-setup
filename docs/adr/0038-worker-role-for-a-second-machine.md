# 0038. Worker role for a second machine

Status: proposta. Complementa a [ADR 0023](0023-remote-session-encryption.md) com um papel de aparelho sem passkey e a [ADR 0037](0037-queue-task-execution.md) com a execução fora da máquina principal.

## Contexto

Quem tem dois computadores só usa um deles para as tarefas da fila. O segundo pode executar tarefas com as próprias ferramentas e contas, mas isso é uma permissão nova: até aqui, um aparelho remoto só observa e conduz sessões, ou para a fila. Esta ADR fixa o contrato entre as duas máquinas. O que já existe está em [Consequências](#consequências); nenhum processo inscreve um trabalhador nem concede tarefa ainda. Faltam o relé publicado, a ligação do transporte no daemon, o pareamento e o cliente do trabalhador, e nenhuma tarefa roda fora da máquina principal.

"Principal" é a máquina que guarda a fila e o log. "Trabalhador" é a segunda máquina, do mesmo dono.

## Decisão

### 1. Contrato

O trabalhador puxa; o principal nunca abre conexão nem executa nada nele. São dois comandos, sobre o envelope `command.request:1`:

| Contrato | Papel |
|---|---|
| `urn:ads:command:worker.claim:1` | Pede no máximo uma tarefa de uma fila, dizendo os apelidos e as ferramentas que atende. |
| `urn:ads:command:worker.claim.response:1` | Traz uma concessão com prazo, ou `null`. |
| `urn:ads:command:worker.result:1` | Encerra a concessão com sucesso ou falha. A resposta é `command.response:2`. |

A inscrição e a revogação não são comandos entre as máquinas: são fatos que o principal grava no próprio log, `urn:ads:event:worker.enrolled:1` e `urn:ads:event:worker.revoked:1`. O Schema só aceita neles o canal `local_ui` e um aparelho como autor.

### 2. Autenticação

- O trabalhador é inscrito pelo pareamento da ADR 0023 (código de uso único, confirmação do dono no principal, canal híbrido). O dono escolhe o papel `worker` nessa confirmação, e ele é fixo: mudar de papel exige revogar e inscrever de novo, com outra chave.
- Todo pedido é assinado pela chave do aparelho, com `nonce`, `counter` e `expires_at`. O Schema recusa `origin: "local"` nos dois comandos, e a API local continua recusando origem remota (ADR 0020).
- A identidade é o `device_id` cuja assinatura conferiu. Não existe campo de identidade nos parâmetros.
- **Sem passkey.** O trabalhador funciona sem ninguém à frente, então a passkey da ADR 0023 não se aplica a este papel. A compensação é a autorização mínima do item 3. Os outros papéis continuam exigindo a passkey.
- A chave privada nasce no trabalhador e fica no cofre do sistema dele.

### 3. Autorização

- Negado por padrão: o papel `worker` aceita só `worker.claim` e `worker.result`. Não lê eventos, não lista tarefas, não abre sessão, não adiciona tarefa, não muda política e não responde aprovação.
- A inscrição, guardada no principal, liga o aparelho a um dono e lista as filas, os apelidos e as ferramentas permitidos. O que o pedido declara só reduz essa lista. A fila tem de ser do mesmo dono.
- Fila desconhecida, de outro dono ou fora da inscrição recebem a mesma recusa, para o trabalhador não descobrir o que existe.
- O núcleo escolhe a tarefa. O trabalhador só lê a tarefa concedida: texto, apelido, ferramenta e commit de partida.
- Só há concessão com a fila ligada, a tarefa em `queued`, tentativa disponível e ferramenta registrada.
- **Limite por executor.** A regra de uma tarefa em `running` por vez na fila vale para o executor do principal e conta só as tarefas locais. Concessão viva não o impede de iniciar a próxima, e tarefa local em `running` não impede uma concessão; as concessões contam só no limite do trabalhador (item 6). Assim as duas máquinas dividem a mesma fila. Quem precisa das tarefas de uma fila uma após a outra não a inclui na inscrição.
- **Registro.** O stream `worker/registry`, um só por principal e para todos os donos, guarda inscrições e revogações. O `seq` dele impede que duas gravações simultâneas inscrevam o mesmo aparelho ou a mesma chave. O autor é um aparelho do dono, nunca um trabalhador. Um aparelho de onde o dono já age não vira trabalhador.
- **Revogação definitiva.** O identificador e a chave de um aparelho revogado não voltam a ser inscritos, nem por outro dono. O log é só-anexo, então a chave pública dele continua lá, cifrada como todo `data`. Para este papel, o "apaga a chave pública" da ADR 0023 significa que o núcleo deixa de entregá-la para conferir assinatura.
- Revogar o aparelho encerra na hora as concessões dele e recusa o pedido seguinte.

### 4. Concessão, repetição e queda

- **Uma concessão viva por tarefa.** A escolha da tarefa, a passagem para `running` (que consome a tentativa) e a gravação da concessão são uma só operação no log, antes da resposta.
- **`lease_id` é a trava.** Cada tentativa tem um ULID novo. Só o aparelho que o recebeu pode encerrá-lo, uma vez e dentro do prazo.
- **Prazo.** `lease_seconds` vai de 60 a 14400. O principal conta da gravação da concessão. O trabalhador conta do envio do primeiro pedido com aquela chave, num relógio monotônico que inclui o tempo suspenso; por isso para antes do principal, sem depender de relógios iguais. Ao vencer, ele encerra os processos da tarefa.
- **Sem renovação na versão 1.** Tarefa que não cabe no prazo falha. Renovar é um comando a mais, com as próprias regras de repetição, e só entra se a medição mostrar falta.

| Situação | Resultado |
|---|---|
| Quadro ou pedido assinado reenviado por terceiro | Recusado por `nonce`, `counter` ou `expires_at`. O contador é persistido antes de executar. |
| Resposta da concessão perdida | O trabalhador repete com a mesma `idempotency_key` e assinatura nova. Recebe a mesma concessão, `replayed: true`, sem gastar tentativa nem estender o prazo. |
| Mesma chave com parâmetros diferentes | `CONFLICT`. |
| Chave de uma concessão já vencida ou encerrada | Recusada; nunca reabre a concessão nem cria outra. |
| Resposta do resultado perdida | A mesma chave responde `replayed: true`. Chave nova para concessão encerrada recebe `CONFLICT`. |
| Trabalhador cai ou perde a rede | O prazo vence, a tarefa vai para `failed` e, com tentativa disponível, pode voltar a `queued`. |
| Resultado chega depois do prazo | Recusado, mesmo que ninguém tenha pegado a tarefa. O ramo fica no repositório para o dono examinar. |
| Trabalhador reinicia | Perdeu a contagem do prazo: não retoma. Informa `worker_stopped` ou deixa vencer. |
| Principal reinicia | As concessões e as chaves são reconstruídas do log; nenhuma depende de cache em memória. A fila volta parada e não concede, mas aceita o resultado de uma concessão viva. O prazo do host (`host_confirm_seconds`) não vale para tarefa em trabalhador. |

O que se garante é **no máximo um resultado aceito por tentativa**, e não que um trabalhador defeituoso ou comprometido pare de executar no prazo. Por isso o efeito da tarefa tem de ficar no ramo dela.

### 5. Isolamento

- **Credenciais.** Nenhuma atravessa. O trabalhador usa as próprias contas das ferramentas e o próprio acesso ao repositório. A concessão é um objeto fechado, sem campo para caminho, ambiente ou credencial.
- **Repositório.** Cada máquina associa o apelido ao seu clone. O trabalhador usa uma árvore de trabalho nova por concessão, a partir do `base_commit` exato. Se não o encontrar no remoto, responde `base_unavailable`; não usa outro.
- **Entrega.** O trabalhador envia o ramo `worker/<lease_id>` ao remoto do repositório. O nome deriva da concessão e não vem no resultado, para ele não apontar outro ramo. `head_commit` é o commit exato. Se nada mudou, é `null` e o trabalhador não envia ramo.
- **No principal.** Com um commit em `head_commit`, o núcleo busca esse ramo numa referência separada, confere que a ponta é o `head_commit` e que ele descende do `base_commit`. Se não conferir, a tarefa falha. Com `null`, não busca nem confere ramo: registra que não há mudança a entregar e ignora um ramo com esse nome, se existir. Nos dois casos, não faz checkout, junção nem executa o conteúdo.
- **Aceite.** Sucesso leva a `review`. Só o dono leva a `done`. O resultado é alegação de quem executou, não prova.
- **Processos.** No trabalhador, tudo roda como usuário comum, com o ambiente filtrado por `child-env`. O texto da tarefa é dado; as permissões vêm da configuração local dele.

### 6. Parâmetros

| Parâmetro | Onde | Padrão proposto |
|---|---|---|
| Papel de trabalhador ligado | principal | desligado |
| Duração da concessão | principal | 3600 s (60 a 14400) |
| Concessões simultâneas por trabalhador | principal, na inscrição | 1 |
| Intervalo entre pedidos sem tarefa | trabalhador | 30 s |
| Limites por recurso, como builds simultâneos | trabalhador | os da própria máquina |

As chaves entram em `defaults/` com a implementação. Assinatura, papel único por chave, trava por `lease_id` e a passagem por `review` não são parâmetros.

## Alternativas descartadas

- **Principal envia a tarefa.** Exigiria um serviço escutando no trabalhador e daria ao principal execução remota nele.
- **Patch dentro do resultado.** O relé limita o texto cifrado a 64 KiB por padrão; um patch comum não caberia sem um contrato de transferência em partes. Fica para depois, se o ramo no remoto não servir.
- **Prazo como instante absoluto.** Dependeria de relógios iguais nas duas máquinas.
- **Reusar um aparelho com passkey.** Daria a uma máquina sem ninguém à frente as permissões de quem conduz sessões.

## Riscos

| Risco | Teto | Plano B |
|---|---|---|
| Trabalhador comprometido lê o texto das tarefas e entrega código malicioso | Só as tarefas concedidas a ele; nada chega a `done` sem o dono | Revogar o aparelho e descartar os ramos `worker/*` |
| Ramo em repositório público expõe trabalho não revisado | Os apelidos permitidos na inscrição | Não permitir o apelido para trabalhadores |
| Trabalhador ignora o prazo e continua gastando a própria cota | O resultado tardio é recusado | Revogar o aparelho e parar a máquina |
| Tarefa com efeito fora do repositório executa de novo numa tentativa nova | `attempt_limit` da fila | Não permitir a ferramenta ou o apelido para trabalhadores |

## Consequências

Cada item abaixo é uma entrega própria. O que já existe está dito no item:

1. Inscrição com papel, filas, apelidos e ferramentas, e revogação, no principal. **Em parte:** há os dois eventos, as regras (`ads_core::worker_enrollment`) e a gravação no log ancorado (`EventLog::read_workers`). Faltam o pareamento, o comando local e a tela que os gravam.
2. Eventos da concessão e do vencimento, e versão nova da mudança de estado com os motivos correspondentes. `queue.task_state_changed:2` não os exprime.
3. Códigos de recusa do canal remoto. **Feito:** `urn:ads:command:worker.refusal:1`. O catálogo da API local não serve, porque ela recusa origem remota.
4. Serialização canônica do comando para a assinatura, em aberto na ADR 0023.
5. Separação entre tarefa local e concedida, antes de haver concessão: sem ela, o código supõe que toda tarefa em `running` tem sessão no principal. **Em parte:** `next_dispatchable_task` já ignora as concedidas no limite do executor, e `recover_running` não as confere no host depois de um reinício, que não as conhece e as levaria a `failed`. Falta a resposta de `queue.get`: `running_session_id` só com a sessão da tarefa local, e uma versão nova que liste as concessões vivas.
6. Atendimento dos dois comandos no núcleo e o cliente do trabalhador. **Em parte:** o núcleo decide o pedido, o resultado e a conferência do ramo (`ads_core::worker`), sem quem o chame. Faltam a ligação no daemon e o cliente.
7. Teste de ponta a ponta com duas máquinas: tarefa local e concessão ao mesmo tempo na mesma fila, `queue.get` e reinício do principal com concessão viva, queda no meio da tarefa, resposta perdida, resultado tardio, revogação e dois donos isolados.

O Schema confere a forma. Assinatura, contador, dono, prazo e estado da concessão dependem de dados de fora do documento e são testes das entregas acima.

## Condição de reversão

Os contratos são aditivos e nenhum processo os produz ainda: aposentá-los agora não invalida evento gravado. Rever o desenho se a medição mostrar que mais de 5% das concessões vencem com o trabalhador ainda ativo (falta renovação) ou se o ramo no remoto não servir a repositórios em uso (falta transferência de patch).
