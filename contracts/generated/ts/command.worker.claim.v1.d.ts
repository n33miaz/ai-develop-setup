/* Gerado por tools/gen-ts.mjs a partir de schemas/command.worker.claim.v1.schema.json. Não edite à mão. */

/**
 * Pedir uma tarefa como trabalhador. Um segundo computador do mesmo dono, inscrito com o papel de trabalhador, pede no máximo uma tarefa de uma fila. Só vale com origem remota: a identidade é o aparelho que assinou, nunca um campo do pedido. Apelidos e ferramentas dizem o que o trabalhador consegue atender e só reduzem o que a inscrição já permite. A repetição da mesma chave de idempotência devolve a mesma concessão. A resposta é worker.claim.response:1.
 */
export type CommandWorkerClaimV1 = CommandRequestV1 & {
  method: "worker.claim";
  params: {
    queue_id: CommonIdV1;
    /**
     * @minItems 1
     * @maxItems 64
     */
    workspace_aliases: [CommonWorkdirAliasV1, ...CommonWorkdirAliasV1[]];
    /**
     * @minItems 1
     * @maxItems 16
     */
    tools:
      | [CommonIdV1]
      | [CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1]
      | [CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1, CommonIdV1]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ]
      | [
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1,
          CommonIdV1
        ];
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
