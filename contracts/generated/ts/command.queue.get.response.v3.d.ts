/* Gerado por tools/gen-ts.mjs a partir de schemas/command.queue.get.response.v3.schema.json. Não edite à mão. */

/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV11 = string;
/**
 * Título de uma tarefa da fila. Rótulo curto da tarefa, de 1 a 120 caracteres, no alfabeto fixo do Unicode 16 (README, fila contínua): ao menos uma letra ou um número, sem espaço no início, no fim ou repetido e no máximo três marcas combinantes seguidas.
 */
export type CommonQueueTaskTitleV1 = string;
/**
 * Apelido de pasta de trabalho. Nome cadastrado de uma pasta de trabalho, em vez do caminho: minúsculas, dígitos e . _ -, de 1 a 64 caracteres, sem '..', sem terminar em ponto e sem nome de dispositivo do Windows.
 */
export type CommonWorkdirAliasV1 = string;
/**
 * Estado da tarefa da fila. Estados do ciclo de uma tarefa da fila contínua.
 */
export type CommonQueueTaskStateV1 = "queued" | "running" | "review" | "done" | "failed" | "cancelled";

/**
 * Resposta de queue.get. Resposta aceita de queue.get: estado da fila, política vigente registrada no histórico e tarefas da fila. A política é null se nunca foi registrada. Com uma tarefa em execução, traz também o id da sessão dela. A versão 3 acrescenta tasks e more_tasks.
 */
export interface CommandQueueGetResponseV3 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    queue_id: CommonIdV1;
    state: "stopped" | "enabled";
    policy: CommonQueuePolicyV1 | null;
    running_session_id?: CommonIdV11;
    /**
     * O núcleo desistiu de repetir um trabalho da fila que falhou; ausente nos demais casos. queue.start aceito tenta de novo, assim como o reinício do núcleo.
     */
    halted?: {
      /**
       * `dispatch`: a próxima tarefa não é entregue. `recovery`: as tarefas em running do reinício não foram conferidas e nada é entregue.
       */
      stage: "dispatch" | "recovery";
      /**
       * Código JSON-RPC do último erro.
       */
      code: number;
    };
    /**
     * Tarefas da fila até o limite do núcleo: a que está em running, depois as em queued na ordem de criação, depois as demais, da criada por último à mais antiga.
     *
     * @maxItems 1000
     */
    tasks: {
      id: CommonIdV1;
      /**
       * Texto da tarefa; null quando o evento de criação, anterior à :4, não o registrava.
       */
      title: CommonQueueTaskTitleV1 | null;
      workspace_alias: CommonWorkdirAliasV1;
      /**
       * Ferramenta da tarefa; null quando o evento de criação, anterior à :4, não a registrava.
       */
      tool: CommonIdV1 | null;
      state: CommonQueueTaskStateV1;
      /**
       * Motivo registrado da falha; só em failed, e ausente quando o histórico não o traz. `task_text_not_sent`: o texto da tarefa não chegou inteiro à sessão aberta para ela.
       */
      failure?: "task_text_not_sent";
    }[];
    /**
     * O limite do núcleo deixou tarefas fora de tasks.
     */
    more_tasks: boolean;
  };
}
/**
 * Limites da fila. Limites de admissão e prazo de confirmação da sessão pelo host.
 */
export interface CommonQueuePolicyV1 {
  attempt_limit: number;
  admission_limit: number;
  window_seconds: number;
  window_admissions: number;
  manual_window_admissions: number;
  bug_rule_window_admissions: number;
  clock_skew_seconds: number;
  clock_rewind_seconds: number;
  host_confirm_seconds: number;
}
