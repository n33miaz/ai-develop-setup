/* Gerado por tools/gen-ts.mjs a partir de schemas/command.organize.plan.response.v1.schema.json. Não edite à mão. */

/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Instante em UTC. Instante em UTC no formato RFC 3339 com sufixo Z, com fração opcional de até 6 dígitos.
 */
export type CommonTimestampV1 = string;
/**
 * Caminho absoluto normalizado. Caminho absoluto literal, já normalizado, no estilo Windows (unidade em maiúscula e barra invertida) ou POSIX (barra normal): um separador só, sem separador no fim (salvo a raiz), sem componente '.' ou '..', sem variável ($ ou %), sem til no começo de componente, sem curinga e sem caminho de rede. A versão 2 recusa também, no estilo Windows, o que é apelido de outro caminho: componente que é nome de dispositivo (CON, PRN, AUX, NUL, COM0 a COM9, LPT0 a LPT9 e os mesmos com ¹, ² ou ³, com qualquer extensão) e nome curto 8.3 (til seguido de dígitos até o fim do nome ou até um ponto).
 */
export type CommonAbspathV2 = string;

/**
 * Resposta de organize.plan. Resposta JSON-RPC 2.0 aceita de organize.plan: o plano em ensaio (dry_run verdadeiro, nenhum item consentido). A recusa volta como command.response:2 com error.
 */
export interface CommandOrganizePlanResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: RecordOrganizePlanV1;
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
