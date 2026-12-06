/* Gerado por tools/gen-ts.mjs a partir de schemas/command.organize.apply.v1.schema.json. Não edite à mão. */

/**
 * Aplicar a organização de uma pasta. O dono consente, item a item e pelo nome de origem, os movimentos do plano de organização que viu. O núcleo descarta qualquer consentimento que o plano traga, confere que a pasta é a mesma do plano e que não mudou desde o ensaio, e só então copia cada item consentido para a cópia de segurança, move e confere. Lista de consentidos vazia é recusada. Não entra na cache de idempotência: repetir o pedido depois de aplicado é recusado porque a pasta mudou. A resposta aceita é command.organize.apply.response:1; a recusa volta como command.response:2 com error.
 */
export type CommandOrganizeApplyV1 = CommandRequestV1 & {
  method: "organize.apply";
  params: {
    root: CommonAbspathV2;
    plan: RecordOrganizePlanV1;
    /**
     * @minItems 1
     * @maxItems 10000
     */
    consented: [string, ...string[]];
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
 * Caminho absoluto normalizado. Caminho absoluto literal, já normalizado, no estilo Windows (unidade em maiúscula e barra invertida) ou POSIX (barra normal): um separador só, sem separador no fim (salvo a raiz), sem componente '.' ou '..', sem variável ($ ou %), sem til no começo de componente, sem curinga e sem caminho de rede. A versão 2 recusa também, no estilo Windows, o que é apelido de outro caminho: componente que é nome de dispositivo (CON, PRN, AUX, NUL, COM0 a COM9, LPT0 a LPT9 e os mesmos com ¹, ² ou ³, com qualquer extensão) e nome curto 8.3 (til seguido de dígitos até o fim do nome ou até um ponto).
 */
export type CommonAbspathV2 = string;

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
/**
 * Plano de organização de uma pasta. Proposta de mover os arquivos de uma pasta escolhida para subpastas por categoria. Cada movimento traz a origem, o destino, o local da cópia de segurança e o consentimento daquele item. Todos os caminhos são relativos à pasta escolhida (root); nenhum sai dela. Com dry_run verdadeiro nenhum item pode estar consentido, e só um plano com dry_run falso e itens consentidos é executável. Os itens recusados no planejamento ficam em skipped, com o motivo.
 */
export interface RecordOrganizePlanV1 {
  version: 1;
  plan_id: CommonUlidV1;
  created_at: CommonTimestampV1;
  root: CommonAbspathV2;
  dry_run: boolean;
  /**
   * @maxItems 10000
   */
  moves: {
    /**
     * Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
     */
    source: string;
    /**
     * Caminho relativo à pasta escolhida, com barra normal, sem raiz, sem segmento vazio, em que cada segmento obedece às regras de um nome só (entry_name).
     */
    destination: string;
    /**
     * Caminho relativo à pasta escolhida, com barra normal, sem raiz, sem segmento vazio, em que cada segmento obedece às regras de um nome só (entry_name).
     */
    backup: string;
    /**
     * Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
     */
    category: string;
    consent: boolean;
  }[];
  /**
   * @maxItems 10000
   */
  skipped: {
    /**
     * Nome de um item listado e recusado, que nunca vira caminho: sem separador, sem dois-pontos, sem caractere de controle, e diferente de '.' e '..'.
     */
    name: string;
    reason: "directory" | "symlink" | "special" | "hidden" | "unsafe_name" | "name_conflict";
  }[];
}
