/* Gerado por tools/gen-ts.mjs a partir de schemas/event.worker.enrolled.v1.schema.json. Não edite à mão. */

/**
 * Trabalhador inscrito. O dono inscreveu, na máquina principal, um segundo computador com o papel de trabalhador. Registra a chave pública de assinatura e tudo o que o aparelho pode receber; o que não está aqui é negado.
 */
export type EventWorkerEnrolledV1 = EventEnvelopeV1 & {
  type: "urn:ads:event:worker.enrolled:1";
  stream: "worker/registry";
  data: {
    device_id: CommonIdV1;
    owner_id: CommonIdV1;
    via: "local_ui";
    /**
     * Chave pública Ed25519 do aparelho: 32 bytes em base64, na única forma canônica.
     */
    signing_key: string;
    /**
     * @minItems 1
     * @maxItems 64
     */
    queues: [CommonIdV1, ...CommonIdV1[]];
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
    /**
     * Concessões vivas ao mesmo tempo; null usa o valor da política da máquina principal.
     */
    max_leases: number | null;
  };
  actor: {
    kind?: "device";
    [k: string]: unknown;
  };
};
/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Instante em UTC. Instante em UTC no formato RFC 3339 com sufixo Z, com fração opcional de até 6 dígitos.
 */
export type CommonTimestampV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;
/**
 * Classe do dado. Classe de sensibilidade de um dado: public, internal, private ou secret. Segredo nunca sai da máquina.
 */
export type CommonDataClassV1 = "public" | "internal" | "private" | "secret";
/**
 * Apelido de pasta de trabalho. Nome cadastrado de uma pasta de trabalho, em vez do caminho: minúsculas, dígitos e . _ -, de 1 a 64 caracteres, sem '..', sem terminar em ponto e sem nome de dispositivo do Windows.
 */
export type CommonWorkdirAliasV1 = string;

/**
 * Envelope de evento. Envelope único de todo evento: fato gravado só-anexo, numerado por stream, com autor, causa e classe do dado. Cada tipo de evento estende este envelope e fixa type, stream e data.
 */
export interface EventEnvelopeV1 {
  id: CommonUlidV1;
  type: string;
  ts: CommonTimestampV1;
  stream: string;
  seq: number;
  actor: CommonActorV1;
  cause: CommonUlidV1 | null;
  data_class: CommonDataClassV1;
  data: {};
}
/**
 * Autor de um fato. Quem causou um evento ou uma decisão: um aparelho, um agente de IA ou o próprio daemon.
 */
export interface CommonActorV1 {
  kind: "device" | "agent" | "daemon";
  id: CommonIdV1;
}
