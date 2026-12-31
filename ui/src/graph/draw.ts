import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'

type NodeKind = RecordGraphV1['nodes'][number]['kind']

export interface DrawPoint {
  x: number
  y: number
}

export interface GraphStyle {
  nodeColors: Record<NodeKind, string>
  edgeColor: string
  highlightColor: string
  /** World units, so nodes grow with the zoom. */
  nodeRadius: number
  /** Screen pixels, independent of the zoom. */
  edgeWidth: number
  highlightWidth: number
  /** Opacity of whatever is outside the highlighted neighborhood. */
  dimAlpha: number
}

export const DEFAULT_GRAPH_STYLE: GraphStyle = {
  nodeColors: {
    file: '#64748b',
    folder: '#b7791f',
    report: '#2563eb',
    decision: '#c026d3',
    memory: '#0d9488',
    task: '#16a34a',
    github: '#7c3aed',
    opaque: '#a8a29e',
  },
  edgeColor: '#94a3b8',
  highlightColor: '#ea580c',
  nodeRadius: 8,
  edgeWidth: 1,
  highlightWidth: 2,
  dimAlpha: 0.2,
}

export interface GraphScene {
  nodes: RecordGraphV1['nodes']
  edges: RecordGraphV1['edges']
  /** World position of each node, by node index. */
  positions: readonly DrawPoint[]
  /** World point at the top-left corner of the canvas, and the zoom. */
  viewport: { x: number; y: number; scale: number }
  /** Visible size in the context's own units (CSS pixels). */
  width: number
  height: number
  highlight?: { index: number; neighbors: ReadonlySet<number> } | null
  /** World radius by node index; missing entries use the style radius. */
  radii?: readonly number[]
}

interface Placed {
  x: number
  y: number
  r: number
}

/** Clears the canvas and paints the edges, then the nodes in index order. */
export function drawGraph(
  ctx: CanvasRenderingContext2D,
  scene: GraphScene,
  style: GraphStyle = DEFAULT_GRAPH_STYLE,
): void {
  const { nodes, edges, positions, viewport, width, height, radii } = scene
  ctx.clearRect(0, 0, width, height)
  if (!(viewport.scale > 0)) return

  const placed: (Placed | undefined)[] = nodes.map((_, index) => {
    const point = positions[index]
    if (!point) return undefined
    const x = (point.x - viewport.x) * viewport.scale
    const y = (point.y - viewport.y) * viewport.scale
    if (!Number.isFinite(x) || !Number.isFinite(y)) return undefined
    return { x, y, r: (radii?.[index] ?? style.nodeRadius) * viewport.scale }
  })

  const highlight = scene.highlight && nodes[scene.highlight.index] ? scene.highlight : null
  const baseAlpha = highlight ? style.dimAlpha : 1

  // True when the box, grown by the margin, overlaps the canvas.
  const visible = (left: number, top: number, right: number, bottom: number, margin: number) =>
    right >= -margin && left <= width + margin && bottom >= -margin && top <= height + margin

  const strokeEdges = (incident: boolean) => {
    const lineWidth = incident ? style.highlightWidth : style.edgeWidth
    ctx.globalAlpha = incident ? 1 : baseAlpha
    ctx.strokeStyle = incident ? style.highlightColor : style.edgeColor
    ctx.lineWidth = lineWidth
    ctx.beginPath()
    for (const edge of edges) {
      const touches =
        highlight !== null && (edge.from === highlight.index || edge.to === highlight.index)
      if (touches !== incident) continue
      const a = placed[edge.from]
      const b = placed[edge.to]
      if (!a || !b) continue
      const left = Math.min(a.x, b.x)
      const top = Math.min(a.y, b.y)
      if (!visible(left, top, Math.max(a.x, b.x), Math.max(a.y, b.y), lineWidth)) continue
      ctx.moveTo(a.x, a.y)
      ctx.lineTo(b.x, b.y)
    }
    ctx.stroke()
  }

  const onScreen = ({ x, y, r }: Placed, margin: number) =>
    visible(x - r, y - r, x + r, y + r, margin)

  const circle = ({ x, y, r }: Placed) => {
    ctx.beginPath()
    ctx.arc(x, y, r, 0, Math.PI * 2)
  }

  ctx.save()
  strokeEdges(false)
  if (highlight) strokeEdges(true)

  nodes.forEach((node, index) => {
    const at = placed[index]
    if (!at || !onScreen(at, 0)) return
    const lit = highlight?.index === index || highlight?.neighbors.has(index)
    ctx.globalAlpha = lit ? 1 : baseAlpha
    ctx.fillStyle = style.nodeColors[node.kind]
    circle(at)
    ctx.fill()
  })

  const focus = highlight ? placed[highlight.index] : undefined
  if (focus && onScreen(focus, style.highlightWidth)) {
    ctx.globalAlpha = 1
    ctx.strokeStyle = style.highlightColor
    ctx.lineWidth = style.highlightWidth
    circle(focus)
    ctx.stroke()
  }
  ctx.restore()
}
