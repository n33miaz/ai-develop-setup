/* Gerado por tools/gen-ts.mjs a partir de schemas/command.worker.claim.response.v1.schema.json. Não edite à mão. */

/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Título de uma tarefa da fila. Rótulo curto da tarefa, de 1 a 120 caracteres, no alfabeto fixo do Unicode 16 (README, fila contínua): ao menos uma letra ou um número, sem espaço no início, no fim ou repetido e no máximo três marcas combinantes seguidas.
 */
export type CommonQueueTaskTitleV1 = string;
/**
 * Apelido de pasta de trabalho. Nome cadastrado de uma pasta de trabalho, em vez do caminho: minúsculas, dígitos e . _ -, de 1 a 64 caracteres, sem '..', sem terminar em ponto e sem nome de dispositivo do Windows.
 */
export type CommonWorkdirAliasV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;

/**
 * Resposta de worker.claim. Resposta aceita de worker.claim. lease é nulo quando não há tarefa que o trabalhador possa atender. A concessão leva só o necessário para uma tentativa: o texto da tarefa, o apelido, a ferramenta e o commit de partida, sem caminho nem credencial. lease_seconds conta do envio do primeiro pedido com aquela chave de idempotência, no relógio monotônico do trabalhador; a repetição (replayed) não renova o prazo.
 */
export interface CommandWorkerClaimResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    replayed: boolean;
    lease: {
      lease_id: CommonUlidV1;
      title: CommonQueueTaskTitleV1;
      workspace_alias: CommonWorkdirAliasV1;
      tool: CommonIdV1;
      base_commit: string;
      lease_seconds: number;
    } | null;
  };
}
