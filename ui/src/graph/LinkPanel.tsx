import { useId, useMemo } from 'react'
import type { RecordGraphV1 } from '../api/contracts'
import { useT } from '../i18n'
import { buildAdjacency } from './query'

type GraphEdge = RecordGraphV1['edges'][number]
type EdgeKind = GraphEdge['kind']

export interface LinkPanelLabels {
  incoming: string
  outgoing: string
  empty: string
  edgeKinds: Record<EdgeKind, string>
}

export interface LinkPanelProps {
  doc: RecordGraphV1
  selected: number | null
  onSelect: (index: number) => void
  onOpen?: (sourcePath: string) => void
  labels: LinkPanelLabels
}

interface SectionProps {
  title: string
  edges: readonly GraphEdge[]
  end: 'from' | 'to'
  doc: RecordGraphV1
  onSelect: (index: number) => void
  labels: LinkPanelLabels
}

function nodeName(node: RecordGraphV1['nodes'][number]): string {
  return node.source_path ?? node.id
}

function Section({ title, edges, end, doc, onSelect, labels }: SectionProps) {
  const id = useId()
  const groups = new Map<EdgeKind, GraphEdge[]>()
  for (const edge of edges) {
    const group = groups.get(edge.kind)
    if (group) group.push(edge)
    else groups.set(edge.kind, [edge])
  }
  // The label table gives the group order, so it does not depend on the scan order.
  const kinds = (Object.keys(labels.edgeKinds) as EdgeKind[]).filter((kind) => groups.has(kind))

  return (
    <section aria-labelledby={id}>
      <h3 id={id}>{title}</h3>
      {kinds.length === 0 ? <p>{labels.empty}</p> : null}
      {kinds.map((kind) => (
        <div key={kind}>
          <h4>{labels.edgeKinds[kind]}</h4>
          <ul aria-label={labels.edgeKinds[kind]}>
            {groups.get(kind)?.map((edge, position) => {
              const index = edge[end]
              const node = doc.nodes[index]
              return node ? (
                <li key={position}>
                  <button
                    type="button"
                    onClick={() => {
                      onSelect(index)
                    }}
                  >
                    {nodeName(node)}
                  </button>
                </li>
              ) : null
            })}
          </ul>
        </div>
      ))}
    </section>
  )
}

export function LinkPanel({ doc, selected, onSelect, onOpen, labels }: LinkPanelProps) {
  const id = useId()
  const t = useT()
  const adjacency = useMemo(() => buildAdjacency(doc), [doc])
  const node = selected === null ? undefined : doc.nodes[selected]
  if (selected === null || !node) return null
  const shared = { doc, onSelect, labels }
  const sourcePath = node.source_path

  return (
    <aside aria-labelledby={id}>
      <h2 id={id}>{nodeName(node)}</h2>
      {onOpen && sourcePath !== undefined ? (
        <button
          type="button"
          onClick={() => {
            onOpen(sourcePath)
          }}
        >
          {t('graph.open')}
        </button>
      ) : null}
      <Section
        {...shared}
        title={labels.incoming}
        edges={adjacency.incoming[selected] ?? []}
        end="from"
      />
      <Section
        {...shared}
        title={labels.outgoing}
        edges={adjacency.outgoing[selected] ?? []}
        end="to"
      />
    </aside>
  )
}
