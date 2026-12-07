/* Gerado por tools/gen-ts.mjs a partir de schemas/command.organize.apply.response.v1.schema.json. Não edite à mão. */

/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;

/**
 * Resposta de organize.apply. Resposta JSON-RPC 2.0 aceita de organize.apply: o que foi movido, cada item com a cópia de segurança feita antes e conferido depois. Uma aplicação que parou no meio volta como command.response:2 com error e, em error.data, o mesmo resultado parcial (moved, failed, not_attempted).
 */
export interface CommandOrganizeApplyResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * @maxItems 10000
     */
    moved: {
      source: string;
      destination: string;
      backup: string;
    }[];
    failed: string | null;
    /**
     * @maxItems 10000
     */
    not_attempted: string[];
  };
}
