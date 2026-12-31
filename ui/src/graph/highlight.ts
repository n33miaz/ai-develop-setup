import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'

export interface GraphHighlight {
  /** Node indices, ascending: the hovered node and its direct neighbors. */
  nodes: number[]
  /** Indices into `doc.edges`, ascending: the edges that touch the hovered node. */
  edges: number[]
}

/** What to emphasize while a node is hovered; empty when `hovered` points at no node. */
export function highlightNeighborhood(doc: RecordGraphV1, hovered: number | null): GraphHighlight {
  const isNode = (index: number) =>
    Number.isInteger(index) && index >= 0 && index < doc.nodes.length
  if (hovered === null || !isNode(hovered)) return { nodes: [], edges: [] }

  const nodes = new Set([hovered])
  const edges: number[] = []
  doc.edges.forEach(({ from, to }, index) => {
    if (from !== hovered && to !== hovered) return
    // An edge with a missing endpoint cannot be drawn.
    if (!isNode(from) || !isNode(to)) return
    nodes.add(from).add(to)
    edges.push(index)
  })

  return { nodes: [...nodes].sort((a, b) => a - b), edges }
}
