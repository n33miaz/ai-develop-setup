import { useEffect, useRef } from 'react'
import type { RecordGraphV1 } from '../api/contracts'
import styles from './GraphPanel.module.css'
import { DEFAULT_GRAPH_STYLE, drawGraph, type GraphScene } from './draw'
import { highlightNeighborhood } from './highlight'
import { createSimulation, step } from './simulation'
import {
  DEFAULT_VIEWPORT,
  DEFAULT_ZOOM_SPEED,
  fitViewportToPoints,
  hitTestNode,
  panViewport,
  wheelZoomFactor,
  zoomViewportAt,
  type GraphViewport,
  type Point,
} from './viewport'

const DEFAULT_MIN_HIT_PX = 4

/**
 * Lays the graph out frame by frame until the simulation settles. All of it stays in view until
 * the wheel zooms in or a drag pans; zooming back out to the whole graph resumes that.
 * The node under the pointer and its direct neighbors stand out from the rest.
 */
export function GraphCanvas({
  doc,
  label,
  minHitPx = DEFAULT_MIN_HIT_PX,
  zoomSpeed = DEFAULT_ZOOM_SPEED,
}: {
  doc: RecordGraphV1
  label: string
  /** Smallest hover radius on screen, for graphs fitted so small that nodes are dots. */
  minHitPx?: number
  /** Scale change per wheel pixel, as a natural exponent. */
  zoomSpeed?: number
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
    // Where the user zoomed or panned to; null keeps the whole graph in view.
    let camera: GraphViewport | null = null
    let drag: { id: number; from: Point } | null = null
    let frame = 0
    let highlight: NonNullable<GraphScene['highlight']> | null = null

    const hovered = () => {
      if (!pointer) return null
      const radius = Math.max(DEFAULT_GRAPH_STYLE.nodeRadius, minHitPx / viewport.scale)
      return hitTestNode(viewport, state.nodes, pointer, [], radius)
    }

    const fit = () => fitViewportToPoints(state.nodes, canvas.clientWidth, canvas.clientHeight)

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
      viewport = camera ?? fit()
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

    // Several input events can arrive per frame; a running layout repaints on its own.
    const repaint = () => {
      if (frame !== 0) return
      frame = requestAnimationFrame(() => {
        frame = 0
        paint()
      })
    }

    const point = (next: Point | null) => {
      pointer = next
      if (hovered() !== (highlight?.index ?? null)) paint()
    }
    const locate = ({ clientX, clientY }: MouseEvent): Point => {
      const { left, top } = canvas.getBoundingClientRect()
      return { x: clientX - left, y: clientY - top }
    }
    const move = (event: PointerEvent) => {
      const at = locate(event)
      if (!drag) {
        point(at)
        return
      }
      if (event.pointerId !== drag.id) return
      camera = panViewport(camera ?? viewport, at.x - drag.from.x, at.y - drag.from.y)
      drag.from = at
      pointer = at
      repaint()
    }
    const press = (event: PointerEvent) => {
      // A touch drag keeps scrolling the page.
      if (event.button !== 0 || event.pointerType === 'touch') return
      if (drag && drag.id !== event.pointerId) return
      canvas.setPointerCapture(event.pointerId)
      drag = { id: event.pointerId, from: locate(event) }
    }
    const release = (event: PointerEvent) => {
      if (event.pointerId === drag?.id) drag = null
    }
    const wheel = (event: WheelEvent) => {
      if (event.deltaY === 0) return
      const factor = wheelZoomFactor(event, zoomSpeed)
      const from = camera ?? viewport
      const next = zoomViewportAt(from, factor, locate(event))
      const whole = factor < 1 && next.scale <= fit().scale
      const target = whole ? null : next === from ? camera : next
      // With nothing to zoom, at either end, the wheel scrolls the page, except with Ctrl, which
      // would make the browser zoom it.
      if (target !== camera || event.ctrlKey) event.preventDefault()
      if (target === camera) return
      camera = target
      // The next event can arrive before the repaint and must start from this view.
      viewport = camera ?? fit()
      repaint()
    }
    const leave = () => {
      point(null)
    }
    canvas.addEventListener('pointermove', move)
    canvas.addEventListener('pointerleave', leave)
    canvas.addEventListener('pointerdown', press)
    canvas.addEventListener('pointerup', release)
    canvas.addEventListener('pointercancel', release)
    canvas.addEventListener('wheel', wheel, { passive: false })

    const tick = () => {
      frame = 0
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
      canvas.removeEventListener('pointerdown', press)
      canvas.removeEventListener('pointerup', release)
      canvas.removeEventListener('pointercancel', release)
      canvas.removeEventListener('wheel', wheel)
    }
  }, [doc, minHitPx, zoomSpeed])

  return <canvas ref={ref} className={styles.canvas} role="img" aria-label={label} />
}
