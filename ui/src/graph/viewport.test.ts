import { expect, it, describe } from 'vitest'
import {
  worldToScreen,
  screenToWorld,
  panViewport,
  zoomViewportAt,
  wheelZoomFactor,
  fitViewportToPoints,
  hitTestNode,
  type GraphViewport,
  type Point,
  type ViewportLimits,
  DEFAULT_LIMITS,
  DEFAULT_VIEWPORT,
} from './viewport'

describe('worldToScreen / screenToWorld round-trip', () => {
  it('converts world to screen and back exactly', () => {
    const viewport: GraphViewport = { x: 100, y: 50, scale: 2.5 }
    const point: Point = { x: 10, y: 20 }

    const screen = worldToScreen(viewport, point)
    const back = screenToWorld(viewport, screen)

    expect(back.x).toBeCloseTo(point.x)
    expect(back.y).toBeCloseTo(point.y)
  })

  it('works with scale < 1', () => {
    const viewport: GraphViewport = { x: -50, y: -25, scale: 0.5 }
    const point: Point = { x: 0, y: 0 }

    const screen = worldToScreen(viewport, point)
    const back = screenToWorld(viewport, screen)

    expect(back.x).toBeCloseTo(point.x)
    expect(back.y).toBeCloseTo(point.y)
  })

  it('works with negative coordinates', () => {
    const viewport: GraphViewport = { x: 10, y: 10, scale: 1 }
    const point: Point = { x: -5, y: -8 }

    const screen = worldToScreen(viewport, point)
    const back = screenToWorld(viewport, screen)

    expect(back.x).toBeCloseTo(point.x)
    expect(back.y).toBeCloseTo(point.y)
  })
})

describe('panViewport', () => {
  it('moves viewport by screen deltas', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const panned = panViewport(viewport, 10, 20)

    expect(panned.x).toBe(-10)
    expect(panned.y).toBe(-20)
    expect(panned.scale).toBe(1)
  })

  it('scales delta by current zoom', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 2 }
    const panned = panViewport(viewport, 10, 10)

    // At scale 2, 10 screen pixels = 5 world units
    expect(panned.x).toBe(-5)
    expect(panned.y).toBe(-5)
  })

  it('does not mutate original viewport', () => {
    const viewport: GraphViewport = { x: 5, y: 5, scale: 1 }
    panViewport(viewport, 10, 10)

    expect(viewport.x).toBe(5)
    expect(viewport.y).toBe(5)
  })
})

describe('zoomViewportAt', () => {
  it('zooms in at anchor, keeping world point stationary', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const anchor: Point = { x: 100, y: 100 }

    const zoomed = zoomViewportAt(viewport, 2, anchor)

    expect(zoomed.scale).toBe(2)
    // World point at screen (100, 100) before zoom was (100, 100)
    // After zoom, it should still be at screen (100, 100)
    const worldBefore = screenToWorld(viewport, anchor)
    const worldAfter = screenToWorld(zoomed, anchor)
    expect(worldAfter.x).toBeCloseTo(worldBefore.x)
    expect(worldAfter.y).toBeCloseTo(worldBefore.y)
  })

  it('zooms out at anchor', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 2 }
    const anchor: Point = { x: 50, y: 50 }

    const zoomed = zoomViewportAt(viewport, 0.5, anchor)

    expect(zoomed.scale).toBe(1)
    const worldBefore = screenToWorld(viewport, anchor)
    const worldAfter = screenToWorld(zoomed, anchor)
    expect(worldAfter.x).toBeCloseTo(worldBefore.x)
    expect(worldAfter.y).toBeCloseTo(worldBefore.y)
  })

  it('clamps to minScale', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: DEFAULT_LIMITS.minScale }
    const anchor: Point = { x: 100, y: 100 }

    const zoomed = zoomViewportAt(viewport, 0.5, anchor)

    expect(zoomed.scale).toBe(DEFAULT_LIMITS.minScale)
  })

  it('clamps to maxScale', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: DEFAULT_LIMITS.maxScale }
    const anchor: Point = { x: 100, y: 100 }

    const zoomed = zoomViewportAt(viewport, 2, anchor)

    expect(zoomed.scale).toBe(DEFAULT_LIMITS.maxScale)
  })

  it('uses custom limits', () => {
    const customLimits: ViewportLimits = { minScale: 0.1, maxScale: 5 }
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const anchor: Point = { x: 100, y: 100 }

    const zoomedIn = zoomViewportAt(viewport, 10, anchor, customLimits)
    expect(zoomedIn.scale).toBe(5)

    const zoomedOut = zoomViewportAt(viewport, 0.01, anchor, customLimits)
    expect(zoomedOut.scale).toBe(0.1)
  })

  it('returns same viewport if scale would not change', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: DEFAULT_LIMITS.minScale }
    const anchor: Point = { x: 100, y: 100 }

    const zoomed = zoomViewportAt(viewport, 0.5, anchor)

    expect(zoomed).toBe(viewport)
  })

  it('does not mutate original viewport', () => {
    const viewport: GraphViewport = { x: 10, y: 20, scale: 1.5 }
    zoomViewportAt(viewport, 2, { x: 0, y: 0 })

    expect(viewport.x).toBe(10)
    expect(viewport.y).toBe(20)
    expect(viewport.scale).toBe(1.5)
  })
})

describe('fitViewportToPoints', () => {
  it('returns default viewport for empty points', () => {
    const viewport = fitViewportToPoints([], 800, 600)

    expect(viewport.x).toBe(DEFAULT_VIEWPORT.x)
    expect(viewport.y).toBe(DEFAULT_VIEWPORT.y)
    expect(viewport.scale).toBe(DEFAULT_LIMITS.minScale)
  })

  it('returns default viewport for zero-size canvas', () => {
    const viewport = fitViewportToPoints([{ x: 10, y: 20 }], 0, 0)

    expect(viewport.scale).toBe(DEFAULT_LIMITS.minScale)
  })

  it('centers single point with minScale', () => {
    const points: readonly Point[] = [{ x: 100, y: 200 }]
    const viewport = fitViewportToPoints(points, 800, 600)

    expect(viewport.x).toBeCloseTo(100 - 800 / 2 / DEFAULT_LIMITS.minScale)
    expect(viewport.y).toBeCloseTo(200 - 600 / 2 / DEFAULT_LIMITS.minScale)
    expect(viewport.scale).toBe(DEFAULT_LIMITS.minScale)
  })

  it('fits multiple points with padding', () => {
    const points: readonly Point[] = [
      { x: 0, y: 0 },
      { x: 100, y: 100 },
    ]
    const viewport = fitViewportToPoints(points, 800, 600, 20)

    // Points span 100x100, canvas is 800x600, padding 20
    // Available: 760x560, scale = min(7.6, 5.6) = 5.6
    expect(viewport.scale).toBeCloseTo(5.6)
    // Center at (50, 50)
    expect(viewport.x).toBeCloseTo(50 - 800 / 2 / 5.6)
    expect(viewport.y).toBeCloseTo(50 - 600 / 2 / 5.6)
  })

  it('clamps scale to limits', () => {
    const points: readonly Point[] = [
      { x: 0, y: 0 },
      { x: 1, y: 1 },
    ]
    // Very small spread, would want huge scale
    const viewport = fitViewportToPoints(points, 800, 600, 0)

    expect(viewport.scale).toBe(DEFAULT_LIMITS.maxScale)
  })

  it('handles points with same coordinates', () => {
    const points: readonly Point[] = [
      { x: 50, y: 50 },
      { x: 50, y: 50 },
      { x: 50, y: 50 },
    ]
    const viewport = fitViewportToPoints(points, 800, 600)

    expect(viewport.scale).toBe(DEFAULT_LIMITS.minScale)
    expect(viewport.x).toBeCloseTo(50 - 800 / 2 / DEFAULT_LIMITS.minScale)
    expect(viewport.y).toBeCloseTo(50 - 600 / 2 / DEFAULT_LIMITS.minScale)
  })

  it('uses custom limits', () => {
    const customLimits: ViewportLimits = { minScale: 0.2, maxScale: 3 }
    const points: readonly Point[] = [
      { x: 0, y: 0 },
      { x: 100, y: 100 },
    ]
    const viewport = fitViewportToPoints(points, 800, 600, 20, customLimits)

    expect(viewport.scale).toBeLessThanOrEqual(3)
    expect(viewport.scale).toBeGreaterThanOrEqual(0.2)
  })

  it.each([
    ['vertical', { x: 0, y: 100 }, 40, 600],
    ['horizontal', { x: 100, y: 0 }, 600, 40],
  ])('ignores the flat axis of %s points when padding fills it', (_, end, width, height) => {
    const viewport = fitViewportToPoints([{ x: 0, y: 0 }, end], width, height)

    expect(viewport.scale).toBeCloseTo(5.6)
    expect(Number.isFinite(viewport.x)).toBe(true)
    expect(Number.isFinite(viewport.y)).toBe(true)
  })

  it('does not mutate input points', () => {
    const points: Point[] = [
      { x: 0, y: 0 },
      { x: 10, y: 10 },
    ]
    fitViewportToPoints(points, 800, 600)

    expect(points[0]?.x).toBe(0)
    expect(points[0]?.y).toBe(0)
  })
})

describe('hitTestNode', () => {
  it('returns index of node at exact hit', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const points: readonly Point[] = [
      { x: 10, y: 10 },
      { x: 20, y: 20 },
    ]
    const radii: readonly number[] = [8, 8]
    const screenPoint: Point = { x: 10, y: 10 }

    const hit = hitTestNode(viewport, points, screenPoint, radii)

    expect(hit).toBe(0)
  })

  it('returns topmost (highest index) on overlap', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const points: readonly Point[] = [
      { x: 10, y: 10 },
      { x: 10, y: 10 },
    ]
    const radii: readonly number[] = [10, 10]
    const screenPoint: Point = { x: 10, y: 10 }

    const hit = hitTestNode(viewport, points, screenPoint, radii)

    // Both nodes at same position, should return index 1 (topmost)
    expect(hit).toBe(1)
  })

  it('returns null for miss', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const points: readonly Point[] = [{ x: 10, y: 10 }]
    const radii: readonly number[] = [8]
    const screenPoint: Point = { x: 50, y: 50 }

    const hit = hitTestNode(viewport, points, screenPoint, radii)

    expect(hit).toBeNull()
  })

  it('respects viewport scale', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 2 }
    const points: readonly Point[] = [{ x: 10, y: 10 }]
    const radii: readonly number[] = [8]
    // At scale 2, node radius is 16 screen pixels (8 world units)
    // World point (10, 10) is at screen (20, 20)
    const screenPoint: Point = { x: 20, y: 20 }

    const hit = hitTestNode(viewport, points, screenPoint, radii)

    expect(hit).toBe(0)
  })

  it('uses fallbackRadius when radii array is shorter', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const points: readonly Point[] = [
      { x: 10, y: 10 },
      { x: 20, y: 20 },
    ]
    const radii: readonly number[] = [8] // Only one radius provided
    const screenPoint: Point = { x: 20, y: 20 }

    const hit = hitTestNode(viewport, points, screenPoint, radii, 5)

    // Second node uses fallbackRadius (5), first uses 8
    // Point (20, 20) is 10 units from (10, 10) - outside radius 8
    // Point (20, 20) is 0 units from (20, 20) - inside fallback radius 5
    expect(hit).toBe(1)
  })

  it('works with zoomed viewport', () => {
    const viewport: GraphViewport = { x: -50, y: -50, scale: 3 }
    const points: readonly Point[] = [{ x: 0, y: 0 }]
    const radii: readonly number[] = [10]
    // World (0, 0) -> screen (150, 150)
    const screenPoint: Point = { x: 150, y: 150 }

    const hit = hitTestNode(viewport, points, screenPoint, radii)

    expect(hit).toBe(0)
  })

  it.each([0.5, 2])('matches the drawn node edge at scale %d', (scale) => {
    const viewport: GraphViewport = { x: 0, y: 0, scale }
    const points: readonly Point[] = [{ x: 10, y: 10 }]
    const edge = (10 + 8) * scale

    expect(hitTestNode(viewport, points, { x: edge - 0.1, y: 10 * scale }, [8])).toBe(0)
    expect(hitTestNode(viewport, points, { x: edge + 0.1, y: 10 * scale }, [8])).toBeNull()
  })

  it('returns null for empty points', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const points: readonly Point[] = []
    const radii: readonly number[] = []
    const screenPoint: Point = { x: 10, y: 10 }

    const hit = hitTestNode(viewport, points, screenPoint, radii)

    expect(hit).toBeNull()
  })

  it('does not mutate inputs', () => {
    const viewport: GraphViewport = { x: 0, y: 0, scale: 1 }
    const points: Point[] = [{ x: 10, y: 10 }]
    const radii: number[] = [8]
    const screenPoint: Point = { x: 10, y: 10 }

    hitTestNode(viewport, points, screenPoint, radii)

    expect(points[0]?.x).toBe(10)
    expect(radii[0]).toBe(8)
  })
})

describe('wheelZoomFactor', () => {
  const factor = (deltaY: number, deltaMode = 0, ctrlKey = false) =>
    wheelZoomFactor({ deltaY, deltaMode, ctrlKey }, 0.01)

  it('zooms in when scrolling up and undoes it when scrolling back down', () => {
    expect(factor(-50)).toBeCloseTo(Math.exp(0.5))
    expect(factor(-50) * factor(50)).toBeCloseTo(1)
    expect(factor(0)).toBe(1)
  })

  it('reads line deltas and pinches as larger than their pixel value', () => {
    expect(factor(-3, 1)).toBeCloseTo(Math.exp(0.75))
    expect(factor(-5, 0, true)).toBeCloseTo(Math.exp(0.5))
  })

  it('never zooms more than one notch per event', () => {
    expect(factor(-5000)).toBeCloseTo(Math.E)
    expect(factor(1, 2)).toBeCloseTo(1 / Math.E)
  })
})
