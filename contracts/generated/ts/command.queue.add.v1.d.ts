/* Gerado por tools/gen-ts.mjs a partir de schemas/command.queue.add.v1.schema.json. Não edite à mão. */

/**
 * Adicionar tarefa à fila. O dono pede, pela interface local, uma tarefa manual para a fila: o texto (o título que o registro da tarefa mostra), o apelido da pasta de trabalho e a ferramenta. A chave de idempotência do pedido é a origem manual da tarefa, e o núcleo gera o id da tarefa. A adição vale com a fila parada ou ligada, grava queue.task_created:4 no log de auditoria sob os limites e janelas da política da fila e não abre sessão. A resposta é command.response:2; o fato fica no evento.
 */
export type CommandQueueAddV1 = CommandRequestV1 & {
  method: "queue.add";
  params: {
    queue_id: CommonIdV1;
    title: CommonQueueTaskTitleV1;
    workspace_alias: CommonWorkdirAliasV1;
    tool: CommonIdV1;
    _meta: unknown;
  };
};
/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;
/**
 * Instante em UTC. Instante em UTC no formato RFC 3339 com sufixo Z, com fração opcional de até 6 dígitos.
 */
export type CommonTimestampV1 = string;
/**
 * Título de uma tarefa da fila. Rótulo curto da tarefa, de 1 a 120 caracteres, no alfabeto fixo do Unicode 16 (README, fila contínua): ao menos uma letra ou um número, sem espaço no início, no fim ou repetido e no máximo três marcas combinantes seguidas.
 */
export type CommonQueueTaskTitleV1 = string;
/**
 * Apelido de pasta de trabalho. Nome cadastrado de uma pasta de trabalho, em vez do caminho: minúsculas, dígitos e . _ -, de 1 a 64 caracteres, sem '..', sem terminar em ponto e sem nome de dispositivo do Windows.
 */
export type CommonWorkdirAliasV1 = string;

/**
 * Envelope de comando. Comando JSON-RPC 2.0 enviado ao núcleo. Comando é pedido, não fato; a chave de idempotência evita executar duas vezes, e a origem remota exige assinatura do aparelho, nonce, contador e validade.
 */
export interface CommandRequestV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  method: string;
  params: {
    _meta: {
      idempotency_key: CommonUlidV1;
      origin: "local" | "remote";
      remote?: {
        device_id: CommonIdV1;
        signature: string;
        nonce: string;
        counter: number;
        expires_at: CommonTimestampV1;
      };
    };
    [k: string]: unknown;
  };
}
