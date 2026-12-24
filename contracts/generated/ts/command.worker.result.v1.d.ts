/* Gerado por tools/gen-ts.mjs a partir de schemas/command.worker.result.v1.schema.json. Não edite à mão. */

/**
 * Entregar o resultado de uma concessão. O trabalhador encerra a concessão que recebeu, uma única vez. O commit entregue fica no ramo worker/<lease_id> do repositório que o apelido nomeia; head_commit é nulo quando a tarefa não mudou arquivo. O resultado é uma alegação do trabalhador: sucesso leva a tarefa a review, nunca a done, e nada é aplicado na máquina principal. Concessão vencida, encerrada, revogada ou de outro aparelho é recusada pelo núcleo. A resposta é command.response:2.
 */
export type CommandWorkerResultV1 = CommandRequestV1 & {
  method: "worker.result";
  params: {
    lease_id: CommonUlidV1;
    outcome:
      | {
          status: "succeeded";
          head_commit: string | null;
        }
      | {
          status: "failed";
          reason: "base_unavailable" | "tool_unavailable" | "tool_failed" | "worker_stopped";
        };
    _meta: unknown;
  };
} & {
  params?: {
    _meta?: {
      origin?: "remote";
      [k: string]: unknown;
    };
    [k: string]: unknown;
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
