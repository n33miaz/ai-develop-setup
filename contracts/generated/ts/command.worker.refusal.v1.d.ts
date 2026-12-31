/* Gerado por tools/gen-ts.mjs a partir de schemas/command.worker.refusal.v1.schema.json. Não edite à mão. */

/**
 * Recusa remota do trabalhador. Código fechado e sem texto livre para a recusa remota de worker.claim:1 ou worker.result:1. Não contém identidade, fila, caminho nem conteúdo da tarefa.
 */
export type CommandWorkerRefusalV1 =
  | "role_disabled"
  | "unknown_worker"
  | "revoked_worker"
  | "queue_unavailable"
  | "conflict"
  | "lease_id_in_use"
  | "not_holder"
  | "lease_expired"
  | "lease_ended";
