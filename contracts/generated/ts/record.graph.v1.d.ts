/* Gerado por tools/gen-ts.mjs a partir de schemas/record.graph.v1.schema.json. Não edite à mão. */

/**
 * Caminho, identificador de tarefa ou owner/repository#number, sem caractere de controle. Único só dentro da família do tipo do nó.
 */
export type NodeId = string;
/**
 * Caminho relativo com barra normal, sem raiz, sem segmento vazio, sem dois-pontos, sem caractere de controle e sem segmento terminado em ponto ou espaço (o que exclui '.' e '..').
 */
export type SourcePath = string;
/**
 * Posição do nó em nodes, a partir de 0.
 */
export type NodeIndex = number;
export type Count = number;

/**
 * Grafo do espaço de trabalho. Nós e arestas entre arquivos do espaço de trabalho, páginas de memória, tarefas e referências do GitHub, com a contagem do que ficou de fora. Espelha o tipo Graph do núcleo. O id de um nó é único só dentro da sua família de tipos: a do espaço de trabalho (file, folder, report, decision e opaque juntos), a memory, a task e a github; o mesmo id pode aparecer em famílias diferentes. As arestas apontam para os nós pelo índice em nodes. O Schema não confere a unicidade do id na família nem se o índice existe: quem produz garante e quem lê confere.
 */
export interface RecordGraphV1 {
  version: 1;
  /**
   * @maxItems 20000
   */
  nodes: {
    /**
     * Tipo do nó. opaque é uma pasta fora do escopo: sem filhos, data nem tamanho.
     */
    kind: "file" | "folder" | "report" | "decision" | "memory" | "task" | "github" | "opaque";
    id: NodeId;
    source_path?: SourcePath;
    /**
     * Segundos desde a época Unix.
     */
    date?: number;
    size?: number;
  }[];
  /**
   * @maxItems 100000
   */
  edges: {
    from: NodeIndex;
    to: NodeIndex;
    /**
     * contains liga uma pasta ao que está nela; os demais são o tipo da referência.
     */
    kind: "contains" | "link" | "path" | "name" | "mentions" | "github" | "task";
  }[];
  /**
   * O que ficou de fora, para distinguir um grafo parcial de um completo.
   */
  omitted: {
    invalid_entries: Count;
    duplicate_entries: Count;
    hidden_entries: Count;
    entries_over_node_limit: Count;
    references_over_entry_limit: Count;
    unresolved_references: Count;
    references_over_node_limit: Count;
    edges_over_limit: Count;
  };
}
