import type { RecordGraphV1 } from './contracts'

type GraphNode = RecordGraphV1['nodes'][number]
type GraphKind = GraphNode['kind']

function nodeFamily(kind: GraphKind): string {
  switch (kind) {
    case 'file':
    case 'folder':
    case 'report':
    case 'decision':
    case 'opaque':
      return 'workspace'
    default:
      return kind
  }
}

export function validateGraphDocument(doc: RecordGraphV1): void {
  const seenIds = new Set<string>()

  for (const node of doc.nodes) {
    const familyId = `${nodeFamily(node.kind)}\0${node.id}`
    if (seenIds.has(familyId)) throw new Error('duplicate graph node id')
    seenIds.add(familyId)
  }

  for (const edge of doc.edges) {
    if (
      !Number.isInteger(edge.from) ||
      edge.from < 0 ||
      edge.from >= doc.nodes.length ||
      !Number.isInteger(edge.to) ||
      edge.to < 0 ||
      edge.to >= doc.nodes.length
    ) {
      throw new Error('invalid graph edge index')
    }
    if (edge.kind === 'contains' && doc.nodes[edge.from]?.kind === 'opaque') {
      throw new Error('opaque graph node cannot contain children')
    }
  }
}

export function filterGraphByKinds(
  doc: RecordGraphV1,
  kinds: ReadonlySet<GraphKind>,
): RecordGraphV1 {
  const indices = new Map<number, number>()
  const nodes: RecordGraphV1['nodes'] = []

  doc.nodes.forEach((node, oldIndex) => {
    if (kinds.has(node.kind)) {
      indices.set(oldIndex, nodes.length)
      nodes.push(node)
    }
  })

  const edges: RecordGraphV1['edges'] = []
  for (const edge of doc.edges) {
    const from = indices.get(edge.from)
    const to = indices.get(edge.to)
    if (from !== undefined && to !== undefined) edges.push({ ...edge, from, to })
  }

  return { ...doc, nodes, edges }
}
