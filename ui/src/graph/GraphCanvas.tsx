import { useEffect, useRef } from 'react'
import type { RecordGraphV1 } from '../api/contracts'
import styles from './GraphPanel.module.css'
import { drawGraph } from './draw'
import { createSimulation, step } from './simulation'
import { fitViewportToPoints } from './viewport'

/** Lays the graph out frame by frame, keeping all of it in view, until the simulation settles. */
export function GraphCanvas({ doc, label }: { doc: RecordGraphV1; label: string }) {
  const ref = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    const canvas = ref.current
    const context = canvas?.getContext('2d')
    if (!canvas || !context) return
    let state = createSimulation(
      doc.nodes.length,
      doc.edges.map(({ from, to }) => ({ source: from, target: to })),
    )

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
      drawGraph(context, {
        nodes: doc.nodes,
        edges: doc.edges,
        positions: state.nodes,
        viewport: fitViewportToPoints(state.nodes, width, height),
        width,
        height,
      })
    }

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
    }
  }, [doc])

  return <canvas ref={ref} className={styles.canvas} role="img" aria-label={label} />
}
