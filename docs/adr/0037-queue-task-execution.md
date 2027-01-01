# 0037. Queue task execution

Status: aceita em 01/01/2027. Estende a [ADR 0020](0020-local-api-authentication.md) com o comando de adicionar tarefa e fixa como a fila passa a abrir sessões. Implementada, com uma diferença no item 2: o id da sessão é `queue:<id do evento>`, do evento que leva a tarefa a `running`, e não `<id da tarefa>-<tentativa>` ([fila de tarefas](../../crates/daemon/README.md#fila-de-tarefas)).

## Contexto

O daemon serve `queue.create`, `queue.get`, `queue.start` e `queue.stop`, e o núcleo já tem em funções puras a política da fila (limites, janelas, relógio ancorado, replay). Falta um comando para o dono pôr uma tarefa na fila e algo que a execute. O contrato `queue.task_created:4` já registra título, apelido da pasta e ferramenta; o host de terminal e o lançador de ferramentas já abrem sessões para `session.open`.

## Decisão

1. **`queue.add`**. Parâmetros: `queue_id`, `title` (o texto da tarefa, no tipo `queue-task-title:1`, até 120 caracteres), `workspace_alias` e `tool`. Não há campo para dono, aparelho ou caminho: o dono e o aparelho vêm do daemon, e a pasta é sempre um apelido do cadastro do usuário.
   - Mesmas conferências dos outros comandos de fila: só depois de `auth.hello`; origem remota recebe `REMOTE_ORIGIN_REFUSED`; fila de outro id recebe `QUEUE_NOT_FOUND`; fila não criada recebe `QUEUE_NOT_CREATED`.
   - Grava `queue.task_created:4` no stream `queue/<id>` do log ancorado, com origem manual, ator `device`, `cause` igual ao id do comando e `ts` do relógio do núcleo. Não há versão nova de evento nem de código de erro.
   - A admissão é `admit_manual_task`, do núcleo: reconstrói o stream (recusa um log que não lê), usa a política em vigor (a embutida em `defaults/queue.toml` para uma fila criada antes de haver política gravada) e aplica teto de tentativas, limite total, janela manual, relógio e âncora. O `ts` conferido é o `ts` gravado e o `seq` é o seguinte ao último; o armazenamento recusa um `seq` velho.
   - Vale com a fila parada ou ligada. Adicionar não abre sessão e não exige a fila ligada.
   - Idempotência como em `queue.create`: a chave de idempotência do pedido é a origem manual (`request_id`) da tarefa. Repetir o pedido com a chave ainda na cache responde `replayed: true`. Depois de a cache esquecer a chave ou de o daemon reiniciar, o stream guarda a origem: o mesmo conteúdo responde `replayed: true` sem gravar, e conteúdo diferente recebe `CONFLICT`.
   - Recusas da política usam os códigos que já existem: origem repetida com título, apelido ou ferramenta diferentes, `CONFLICT`; limite total, janela ou relógio, `CAPACITY_EXCEEDED`; log ilegível ou falha de gravação, `INTERNAL_ERROR`.
2. **Executor**. Com a fila ligada, decide a próxima tarefa `queued` pelas mesmas funções puras do núcleo e abre a sessão pelo host (`PtyClient`) e pelo lançador de ferramentas já existentes, a partir do apelido e da ferramenta da tarefa. Antes de abrir, grava `queue.task_state_changed` para `running` com a tentativa contada; ao fim, `review` ou `failed`. Nada roda com a fila parada: a mudança para `running` já é recusada pelo núcleo e pelo replay com a fila parada. Apelido ou ferramenta que o lançador não conhece falha a tarefa em vez de abrir uma sessão. Os limites e janelas valem os gravados no stream, não os do arquivo.
   - O id da sessão é `<id da tarefa>-<tentativa>`: o log já o determina, sem evento novo, e `queue.get` o mostra em `running_session_id`. No reinício, o daemon confere essa sessão no host e decide a tarefa por `restore_running_task`; a sessão viva é retomada e nada mais é despachado enquanto o host não responde ou o prazo `host_confirm_seconds` não passa, nem enquanto ele ainda cria o terminal dessa sessão.
   - Host sem vaga não falha a tarefa: ela segue em `running` com a mesma tentativa, e a sessão abre quando houver vaga e a fila estiver ligada.
   - Aberta a sessão, o daemon digita nela o título da tarefa, uma única vez e nunca de novo depois de reiniciar. Caracteres de controle e quebras de linha viram espaço. O Enter fica com o dono por padrão (`queue_text_submit = false` em `defaults/daemon.toml`), porque na partida a ferramenta pode pedir confiança ou login. Texto que não chega leva a tarefa a `failed` com `failure: task_text_not_sent`.
3. **Lista de tarefas**. `queue.get` devolve também as tarefas reconstruídas do stream (id, título, apelido, ferramenta, estado e motivo da falha, quando houver), sem comando novo e com as mesmas conferências. A lista vai até `task_list_limit` de `defaults/queue.toml` (padrão 100, no máximo 1000): primeiro a que está em `running`, depois as em `queued`, na ordem de criação, depois as demais, da mais nova à mais antiga. No corte, as encerradas (`done`, `failed`, `cancelled`) saem antes de qualquer tarefa em `running`, `queued` ou `review`; `more_tasks` diz se alguma ficou de fora. Esse limite não entra na política gravada, porque só molda a consulta.

Escolhas novas do executor (concorrência, espera entre tentativas) entram como chaves de `defaults/queue.toml` com padrão. `queue.add` não criou escolha nova: tudo que decide vem da política gravada.

## Consequências

- O texto longo de prompt não cabe no título. Quando o executor precisar dele, será um evento novo, em outra ADR.
- A ferramenta e o apelido só são conferidos contra o cadastro na execução, não na adição.
- Uma fila legada sem política gravada passa a admitir com os limites embutidos; `queue.get` continua devolvendo `policy: null`.

## Reversão

`queue.add` é aditivo: remover o comando não invalida nenhum evento, porque `queue.task_created:4` já é legível. O executor pode ser desligado sem apagar o stream.
