/* Gerado por tools/gen-ts.mjs a partir de schemas/record.first-run-status.v1.schema.json. Não edite à mão. */

/**
 * Instante em UTC. Instante em UTC no formato RFC 3339 com sufixo Z, com fração opcional de até 6 dígitos.
 */
export type CommonTimestampV1 = string;
/**
 * Estado observado, ausência da ferramenta ou falha da consulta de status.
 */
export type ToolStatus =
  | {
      harness: CommonIdV1;
      state: "observed";
      exit_code: ExitCode;
      logged_in: boolean;
      auth_method?: CommonIdV1;
      provider?: CommonIdV1;
      plan_type?: CommonIdV1;
      config_directory?: CommonAbspathV2;
    }
  | {
      harness: CommonIdV1;
      state: "unavailable";
    }
  | {
      harness: CommonIdV1;
      state: "failed";
      error_code: ErrorCode;
      exit_code: ExitCode | null;
    };
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;
/**
 * Código de saída de 32 bits com ou sem sinal informado pelo sistema operacional.
 */
export type ExitCode = number;
/**
 * Caminho absoluto normalizado. Caminho absoluto literal, já normalizado, no estilo Windows (unidade em maiúscula e barra invertida) ou POSIX (barra normal): um separador só, sem separador no fim (salvo a raiz), sem componente '.' ou '..', sem variável ($ ou %), sem til no começo de componente, sem curinga e sem caminho de rede. A versão 2 recusa também, no estilo Windows, o que é apelido de outro caminho: componente que é nome de dispositivo (CON, PRN, AUX, NUL, COM0 a COM9, LPT0 a LPT9 e os mesmos com ¹, ² ou ³, com qualquer extensão) e nome curto 8.3 (til seguido de dígitos até o fim do nome ou até um ponto).
 */
export type CommonAbspathV2 = string;
/**
 * Código estável da falha da consulta de status, sem texto livre nem saída do processo.
 */
export type ErrorCode = string;

/**
 * Status das ferramentas no primeiro uso. Resultado da consulta de status das ferramentas adaptadas no primeiro uso. Reaproveita os metadados não secretos permitidos por C1 quando o status é observado, registra a ausência de ferramenta sem saída nem caminho e registra falha de consulta só por código de erro estável e código de saída, nunca com saída bruta, credencial ou identificador de conta.
 */
export interface RecordFirstRunStatusV1 {
  version: 1;
  checked_at: CommonTimestampV1;
  /**
   * @maxItems 64
   */
  tools: ToolStatus[];
}
