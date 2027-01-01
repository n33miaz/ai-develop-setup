import { describe, expect, it } from 'vitest'
import { DEFAULT_GRAPH_STYLE, drawGraph, type GraphScene } from './draw'

interface Painted {
  op: 'fill' | 'stroke'
  color: string
  alpha: number
  width: number
  path: number[][]
}

function recorder() {
  const painted: Painted[] = []
  const cleared: number[][] = []
  let path: number[][] = []
  const state = { fillStyle: '', strokeStyle: '', globalAlpha: 1, lineWidth: 1 }
  const paint = (op: Painted['op']) => {
    const color = op === 'fill' ? state.fillStyle : state.strokeStyle
    painted.push({ op, color, alpha: state.globalAlpha, width: state.lineWidth, path })
  }
  const ctx = Object.assign(state, {
    clearRect: (...args: number[]) => {
      cleared.push(args)
    },
    save: () => undefined,
    restore: () => undefined,
    beginPath: () => {
      path = []
    },
    moveTo: (x: number, y: number) => {
      path.push([x, y])
    },
    lineTo: (x: number, y: number) => {
      path.push([x, y])
    },
    arc: (x: number, y: number, r: number) => {
      path.push([x, y, r])
    },
    fill: () => {
      paint('fill')
    },
    stroke: () => {
      paint('stroke')
    },
  }) as unknown as CanvasRenderingContext2D
  const fills = () => painted.filter((item) => item.op === 'fill')
  const lines = () => painted.filter((item) => item.op === 'stroke')
  return { ctx, cleared, fills, lines }
}

function scene(overrides: Partial<GraphScene> = {}): GraphScene {
  return {
    nodes: [
      { kind: 'report', id: 'a', source_path: 'a' },
      { kind: 'task', id: 'b' },
      { kind: 'memory', id: 'c', source_path: 'c' },
    ],
    edges: [
      { kind: 'link', from: 0, to: 1 },
      { kind: 'link', from: 1, to: 2 },
    ],
    positions: [
      { x: 10, y: 10 },
      { x: 50, y: 10 },
      { x: 90, y: 10 },
    ],
    viewport: { x: 0, y: 0, scale: 1 },
    width: 200,
    height: 100,
    ...overrides,
  }
}

const colors = DEFAULT_GRAPH_STYLE.nodeColors

describe('drawGraph', () => {
  it('clears the canvas, then colors each node by its kind', () => {
    const out = recorder()
    drawGraph(out.ctx, scene())
    expect(out.cleared).toEqual([[0, 0, 200, 100]])
    expect(out.fills().map((item) => item.color)).toEqual([
      colors.report,
      colors.task,
      colors.memory,
    ])
    expect(out.fills().every((item) => item.alpha === 1)).toBe(true)
    expect(out.lines()).toHaveLength(1)
    expect(out.lines()[0]?.path).toEqual([
      [10, 10],
      [50, 10],
      [50, 10],
      [90, 10],
    ])
  })

  it('applies pan and zoom to positions and radii', () => {
    const out = recorder()
    drawGraph(out.ctx, scene({ viewport: { x: 5, y: 5, scale: 2 }, radii: [3] }))
    expect(out.fills().map((item) => item.path[0])).toEqual([
      [10, 10, 6],
      [90, 10, 16],
      [170, 10, 16],
    ])
  })

  it('highlights a node with its neighbors and dims the rest', () => {
    const out = recorder()
    drawGraph(out.ctx, scene({ highlight: { index: 0, neighbors: new Set([1]) } }))
    const { dimAlpha, highlightColor, edgeColor } = DEFAULT_GRAPH_STYLE
    expect(out.fills().map((item) => item.alpha)).toEqual([1, 1, dimAlpha])
    const [dimmed, incident, ring] = out.lines()
    expect(dimmed).toMatchObject({ color: edgeColor, alpha: dimAlpha })
    expect(dimmed?.path).toEqual([
      [50, 10],
      [90, 10],
    ])
    expect(incident).toMatchObject({ color: highlightColor, alpha: 1 })
    expect(incident?.path).toEqual([
      [10, 10],
      [50, 10],
    ])
    expect(ring).toMatchObject({ color: highlightColor, path: [[10, 10, 8]] })
  })

  it('ignores a highlight that points at no node', () => {
    const out = recorder()
    drawGraph(out.ctx, scene({ highlight: { index: 9, neighbors: new Set() } }))
    expect(out.fills().every((item) => item.alpha === 1)).toBe(true)
    expect(out.lines()).toHaveLength(1)
  })

  it('skips what is outside the canvas but keeps edges that cross it', () => {
    const out = recorder()
    const positions = [
      { x: -500, y: 50 },
      { x: 500, y: 50 },
      { x: 900, y: 50 },
    ]
    drawGraph(out.ctx, scene({ positions }))
    expect(out.fills()).toHaveLength(0)
    expect(out.lines()[0]?.path).toEqual([
      [-500, 50],
      [500, 50],
    ])
  })

  it('keeps a node that only partly overlaps the canvas', () => {
    const out = recorder()
    const positions = [
      { x: -8, y: 50 },
      { x: 208, y: 50 },
      { x: 100, y: 109 },
    ]
    drawGraph(out.ctx, scene({ positions, edges: [] }))
    expect(out.fills().map((item) => item.color)).toEqual([colors.report, colors.task])
  })

  it('skips missing or non-finite positions and dangling edges', () => {
    const out = recorder()
    drawGraph(
      out.ctx,
      scene({
        positions: [
          { x: 10, y: 10 },
          { x: NaN, y: 10 },
        ],
        edges: [
          { kind: 'link', from: 0, to: 1 },
          { kind: 'link', from: 0, to: 7 },
        ],
      }),
    )
    expect(out.fills()).toHaveLength(1)
    expect(out.lines()[0]?.path).toEqual([])
  })

  it('only clears when the zoom is not positive', () => {
    const out = recorder()
    drawGraph(out.ctx, scene({ viewport: { x: 0, y: 0, scale: 0 } }))
    expect(out.cleared).toHaveLength(1)
    expect(out.fills()).toHaveLength(0)
    expect(out.lines()).toHaveLength(0)
  })

  it('takes colors and sizes from the given style', () => {
    const out = recorder()
    const nodeColors = { ...colors, report: 'red' }
    drawGraph(out.ctx, scene(), { ...DEFAULT_GRAPH_STYLE, nodeColors, nodeRadius: 4 })
    expect(out.fills()[0]).toMatchObject({ color: 'red', path: [[10, 10, 4]] })
  })
})
