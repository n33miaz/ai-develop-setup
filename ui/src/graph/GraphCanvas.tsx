import { useEffect, useRef } from 'react'
import type { RecordGraphV1 } from '../api/contracts'
import styles from './GraphPanel.module.css'
import { DEFAULT_GRAPH_STYLE, drawGraph, type GraphScene } from './draw'
import { highlightNeighborhood } from './highlight'
import { createSimulation, step } from './simulation'
import { DEFAULT_VIEWPORT, fitViewportToPoints, hitTestNode, type Point } from './viewport'

const DEFAULT_MIN_HIT_PX = 4

/**
 * Lays the graph out frame by frame, keeping all of it in view, until the simulation settles.
 * The node under the pointer and its direct neighbors stand out from the rest.
 */
export function GraphCanvas({
  doc,
  label,
  minHitPx = DEFAULT_MIN_HIT_PX,
}: {
  doc: RecordGraphV1
  label: string
  /** Smallest hover radius on screen, for graphs fitted so small that nodes are dots. */
  minHitPx?: number
}) {
  const ref = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    const canvas = ref.current
    const context = canvas?.getContext('2d')
    if (!canvas || !context) return
    let state = createSimulation(
      doc.nodes.length,
      doc.edges.map(({ from, to }) => ({ source: from, target: to })),
    )
    let pointer: Point | null = null
    let viewport = DEFAULT_VIEWPORT
    let highlight: NonNullable<GraphScene['highlight']> | null = null

    const hovered = () => {
      if (!pointer) return null
      const radius = Math.max(DEFAULT_GRAPH_STYLE.nodeRadius, minHitPx / viewport.scale)
      return hitTestNode(viewport, state.nodes, pointer, [], radius)
    }

    const paint = () => {
      const { clientWidth: width, clientHeight: height } = canvas
      // A closed panel has no size; opening it resizes the canvas and paints again.
      if (width === 0 || height === 0) return
      const ratio = window.devicePixelRatio || 1
      const pixelWidth = Math.round(width * ratio)
      const pixelHeight = Math.round(height * ratio)
      // Setting the size clears the canvas, so only do it when it changes.
      if (canvas.width !== pixelWidth) canvas.width = pixelWidth
      if (canvas.height !== pixelHeight) canvas.height = pixelHeight
      context.setTransform(ratio, 0, 0, ratio, 0, 0)
      viewport = fitViewportToPoints(state.nodes, width, height)
      // Nodes move under a resting pointer while the layout runs, so look again on every frame.
      const index = hovered()
      if (index !== (highlight?.index ?? null)) {
        highlight =
          index === null
            ? null
            : { index, neighbors: new Set(highlightNeighborhood(doc, index).nodes) }
      }
      drawGraph(context, {
        nodes: doc.nodes,
        edges: doc.edges,
        positions: state.nodes,
        viewport,
        width,
        height,
        highlight,
      })
    }

    const point = (next: Point | null) => {
      pointer = next
      if (hovered() !== (highlight?.index ?? null)) paint()
    }
    const move = ({ clientX, clientY }: PointerEvent) => {
      const { left, top } = canvas.getBoundingClientRect()
      point({ x: clientX - left, y: clientY - top })
    }
    const leave = () => {
      point(null)
    }
    canvas.addEventListener('pointermove', move)
    canvas.addEventListener('pointerleave', leave)

    let frame = 0
    const tick = () => {
      state = step(state)
      paint()
      if (!state.settled) frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(paint) : undefined
    observer?.observe(canvas)
    return () => {
      cancelAnimationFrame(frame)
      observer?.disconnect()
      canvas.removeEventListener('pointermove', move)
      canvas.removeEventListener('pointerleave', leave)
    }
  }, [doc, minHitPx])

  return <canvas ref={ref} className={styles.canvas} role="img" aria-label={label} />
}
