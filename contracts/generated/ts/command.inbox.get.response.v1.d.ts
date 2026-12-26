/* Gerado por tools/gen-ts.mjs a partir de schemas/command.inbox.get.response.v1.schema.json. Não edite à mão. */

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
 * Resposta de inbox.get. Resposta JSON-RPC 2.0 aceita de inbox.get: o registro de contagens que o gravador da caixa deixou, ou null quando ele falta, não pode ser lido, foge do contrato ou é antigo demais. A recusa volta como command.response:2 com error.
 */
export interface CommandInboxGetResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * null quando não há contagem que valha mostrar.
     */
    counts: RecordInboxCountsV1 | null;
  };
}
/**
 * Contagens da caixa de entrada do dono. Quantos itens abertos a caixa de entrada tem, por urgência e por idade, na data local de quem contou. Só números e nomes de prioridade: o texto, o id e as datas dos itens nunca entram. O gravador da caixa escreve este arquivo e o núcleo só o lê. As contagens de by_priority mais other_priority somam open, e as de by_age também; overdue e due_soon contam itens que já estão numa prioridade.
 */
export interface RecordInboxCountsV1 {
  version: 1;
  counted_at: CommonTimestampV1;
  /**
   * Total de itens abertos.
   */
  open: number;
  /**
   * Uma entrada por prioridade configurada, na ordem de exibição, inclusive as zeradas.
   *
   * @maxItems 64
   */
  by_priority: {
    priority: CommonIdV1;
    count: number;
  }[];
  /**
   * Itens com prioridade que saiu da configuração.
   */
  other_priority: number;
  /**
   * Itens com prazo antes da data da contagem.
   */
  overdue: number;
  /**
   * Itens que vencem em até due_soon_days dias, contando o dia da contagem.
   */
  due_soon: number;
  due_soon_days: number;
  by_age: {
    /**
     * Criados no dia da contagem.
     */
    today: number;
    /**
     * Criados há no máximo recent_days dias, sem o dia da contagem.
     */
    recent: number;
    /**
     * Criados há mais de recent_days dias.
     */
    older: number;
    /**
     * Sem data de criação válida.
     */
    undated: number;
  };
  recent_days: number;
}
