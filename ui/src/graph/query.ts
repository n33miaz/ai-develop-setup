import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'

type GraphNode = RecordGraphV1['nodes'][number]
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

/** Drops the other nodes and their edges, and renumbers what is left. */
function keepNodes(doc: RecordGraphV1, keep: (node: GraphNode) => boolean): RecordGraphV1 {
  const remap = new Map<number, number>()
  const nodes: RecordGraphV1['nodes'] = []

  doc.nodes.forEach((node, index) => {
    if (!keep(node)) return
    remap.set(index, nodes.length)
    nodes.push(node)
  })

  const edges: RecordGraphV1['edges'] = []
  for (const edge of doc.edges) {
    const from = remap.get(edge.from)
    const to = remap.get(edge.to)
    if (from !== undefined && to !== undefined) edges.push({ ...edge, from, to })
  }
  return { ...doc, nodes, edges }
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
  // Undated nodes are excluded whenever a date range is active.
  return keepNodes(
    doc,
    ({ date }) =>
      date !== undefined &&
      (from === undefined || date >= from) &&
      (to === undefined || date <= to),
  )
}

/** The top-level folder a workspace node is in; other sources and root files have none. */
function projectOf({ kind, source_path }: GraphNode): string | undefined {
  // Memory paths are not relative to the workspace, so their folders are not projects.
  if (kind === 'memory' || source_path === undefined) return undefined
  const slash = source_path.indexOf('/')
  if (slash >= 0) return source_path.slice(0, slash)
  return kind === 'folder' || kind === 'opaque' ? source_path : undefined
}

export function collectGraphProjects(doc: RecordGraphV1): string[] {
  const projects = new Set(doc.nodes.flatMap((node) => projectOf(node) ?? []))
  return [...projects].sort()
}

export function filterGraphByProjects(
  doc: RecordGraphV1,
  projects: ReadonlySet<string>,
): RecordGraphV1 {
  return keepNodes(doc, (node) => {
    const project = projectOf(node)
    return project !== undefined && projects.has(project)
  })
}

export function collectTimelineBounds(doc: RecordGraphV1): { min: string; max: string } | null {
  const dates = doc.nodes.flatMap((node) => (node.date === undefined ? [] : [node.date]))
  if (dates.length === 0) return null
  const min = Math.min(...dates)
  const max = Math.max(...dates)
  return { min: new Date(min * 1000).toISOString(), max: new Date(max * 1000).toISOString() }
}
