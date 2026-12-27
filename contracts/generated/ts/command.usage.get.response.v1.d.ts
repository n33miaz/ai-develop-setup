/* Gerado por tools/gen-ts.mjs a partir de schemas/command.usage.get.response.v1.schema.json. Não edite à mão. */

/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;

/**
 * Resposta de usage.get. Resposta JSON-RPC 2.0 aceita de usage.get: por ferramenta, os perfis com os metadados de status permitidos (nunca a pasta de configuração nem credencial) e a última janela de cota observada, mais o estado do guarda de gasto mensal em micro-dólares. Sem fontes ligadas, tools é vazio e budget é null. A recusa volta como command.response:2 com error.
 */
export interface CommandUsageGetResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * Uma entrada por harness, sem repetição; em cada uma, um perfil por account_alias. O JSON Schema não expressa unicidade por campo: o núcleo recusa a resposta com chave repetida.
     */
    tools: {
      harness: CommonIdV1;
      profiles: {
        account_alias: CommonIdV1;
        /**
         * true só com login observado. false sem auth_method, provider e plan_type quer dizer que o login não foi observado, e não que a conta está desconectada.
         */
        logged_in: boolean;
        auth_method?: CommonIdV1;
        provider?: CommonIdV1;
        plan_type?: CommonIdV1;
        /**
         * Janela de cota da última observação do perfil; null quando nunca observada.
         */
        quota: {
          five_hour_pct: number | null;
          weekly_pct: number | null;
        } | null;
      }[];
    }[];
    /**
     * Estado do guarda de gasto no mês corrente; null quando o núcleo não tem guarda ligado.
     */
    budget: {
      month: string;
      enabled: boolean;
      monthly_cap_micro_usd: number | null;
      /**
       * Total liquidado no mês; pode passar do teto, porque a liquidação soma o custo real sem limitá-lo ao teto. O valor máximo quer dizer esse total ou mais.
       */
      spent_micro_usd: number;
    } | null;
  };
}
