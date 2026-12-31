import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'

type GraphEdge = RecordGraphV1['edges'][number]

export interface GraphAdjacency {
  incoming: GraphEdge[][]
  outgoing: GraphEdge[][]
  neighborsOf(index: number): Set<number>
}

export function buildAdjacency(doc: RecordGraphV1): GraphAdjacency {
  const incoming = doc.nodes.map(() => [] as GraphEdge[])
  const outgoing = doc.nodes.map(() => [] as GraphEdge[])

  for (const edge of doc.edges) {
    if (!Number.isInteger(edge.from) || !Number.isInteger(edge.to)) continue
    if (
      edge.from < 0 ||
      edge.from >= doc.nodes.length ||
      edge.to < 0 ||
      edge.to >= doc.nodes.length
    )
      continue
    outgoing[edge.from]?.push(edge)
    incoming[edge.to]?.push(edge)
  }

  return {
    incoming,
    outgoing,
    neighborsOf(index) {
      const neighbors = new Set<number>()
      if (!Number.isInteger(index) || index < 0 || index >= doc.nodes.length) return neighbors
      for (const edge of incoming[index] ?? []) neighbors.add(edge.from)
      for (const edge of outgoing[index] ?? []) neighbors.add(edge.to)
      return neighbors
    },
  }
}

export function searchGraphNodes(doc: RecordGraphV1, query: string): number[] {
  const normalized = query.trim().toLowerCase()
  if (!normalized) return doc.nodes.map((_, index) => index)

  return doc.nodes.flatMap((node, index) => {
    const fields = [node.id, node.kind, node.source_path]
    return fields.some((value) => value?.toLowerCase().includes(normalized)) ? [index] : []
  })
}

function dateBoundary(value: string | undefined): number | undefined {
  if (value === undefined) return undefined
  const milliseconds = Date.parse(value)
  return Number.isFinite(milliseconds) ? Math.floor(milliseconds / 1000) : undefined
}

export function filterGraphByDateRange(
  doc: RecordGraphV1,
  opts: { from?: string; to?: string },
): RecordGraphV1 {
  const from = dateBoundary(opts.from)
  const to = dateBoundary(opts.to)
  const remap = new Map<number, number>()
  const nodes: RecordGraphV1['nodes'] = []

  doc.nodes.forEach((node, index) => {
    // Undated nodes are excluded whenever a date range is active.
    if (node.date === undefined) return
    if (from !== undefined && node.date < from) return
    if (to !== undefined && node.date > to) return
    remap.set(index, nodes.length)
    nodes.push(node)
  })

  const edges: RecordGraphV1['edges'] = []
  for (const edge of doc.edges) {
    const fromIndex = remap.get(edge.from)
    const toIndex = remap.get(edge.to)
    if (fromIndex !== undefined && toIndex !== undefined)
      edges.push({ ...edge, from: fromIndex, to: toIndex })
  }
  return { ...doc, nodes, edges }
}

export function collectTimelineBounds(doc: RecordGraphV1): { min: string; max: string } | null {
  const dates = doc.nodes.flatMap((node) => (node.date === undefined ? [] : [node.date]))
  if (dates.length === 0) return null
  const min = Math.min(...dates)
  const max = Math.max(...dates)
  return { min: new Date(min * 1000).toISOString(), max: new Date(max * 1000).toISOString() }
}
