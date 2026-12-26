/* Gerado por tools/gen-ts.mjs a partir de schemas/record.inbox-counts.v1.schema.json. Não edite à mão. */

/**
 * Instante em UTC. Instante em UTC no formato RFC 3339 com sufixo Z, com fração opcional de até 6 dígitos.
 */
export type CommonTimestampV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;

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
