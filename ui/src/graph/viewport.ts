/**
 * 2D canvas camera and hit-test helpers for the graph view.
 * Pure, deterministic functions with no side effects.
 */

export interface Point {
  x: number
  y: number
}

export interface GraphViewport {
  x: number
  y: number
  scale: number
}

export interface ViewportLimits {
  minScale: number
  maxScale: number
}

export const DEFAULT_LIMITS: ViewportLimits = {
  minScale: 0.05,
  maxScale: 10,
}

export const DEFAULT_VIEWPORT: GraphViewport = {
  x: 0,
  y: 0,
  scale: 1,
}

/**
 * Convert a world-space point to screen-space coordinates.
 */
export function worldToScreen(viewport: GraphViewport, point: Point): Point {
  return {
    x: (point.x - viewport.x) * viewport.scale,
    y: (point.y - viewport.y) * viewport.scale,
  }
}

/**
 * Convert a screen-space point to world-space coordinates.
 * Exact inverse of worldToScreen.
 */
export function screenToWorld(viewport: GraphViewport, point: Point): Point {
  return {
    x: point.x / viewport.scale + viewport.x,
    y: point.y / viewport.scale + viewport.y,
  }
}

/**
 * Pan the viewport by screen-space deltas.
 * Positive dx moves the view right (world moves left).
 */
export function panViewport(viewport: GraphViewport, dx: number, dy: number): GraphViewport {
  return {
    ...viewport,
    x: viewport.x - dx / viewport.scale,
    y: viewport.y - dy / viewport.scale,
  }
}

/**
 * Zoom the viewport at a screen-space anchor point.
 * The world point under anchorScreen stays stationary on screen.
 * Scale is clamped to [minScale, maxScale].
 */
export function zoomViewportAt(
  viewport: GraphViewport,
  factor: number,
  anchorScreen: Point,
  limits: ViewportLimits = DEFAULT_LIMITS,
): GraphViewport {
  const newScale = Math.min(limits.maxScale, Math.max(limits.minScale, viewport.scale * factor))

  if (newScale === viewport.scale) {
    return viewport
  }

  // World point under the anchor before zoom
  const anchorWorld = screenToWorld(viewport, anchorScreen)

  // New viewport position so the same world point maps to the same screen anchor
  return {
    scale: newScale,
    x: anchorWorld.x - anchorScreen.x / newScale,
    y: anchorWorld.y - anchorScreen.y / newScale,
  }
}

/**
 * Fit the viewport to contain all given points with optional padding.
 * Returns a viewport centered on the points' bounding box.
 * Handles empty, single-point, and zero-size canvas safely with finite output.
 */
export function fitViewportToPoints(
  points: readonly Point[],
  canvasWidth: number,
  canvasHeight: number,
  padding = 20,
  limits: ViewportLimits = DEFAULT_LIMITS,
): GraphViewport {
  if (points.length === 0 || canvasWidth <= 0 || canvasHeight <= 0) {
    return { ...DEFAULT_VIEWPORT, scale: limits.minScale }
  }

  let minX = points[0].x
  let maxX = points[0].x
  let minY = points[0].y
  let maxY = points[0].y

  for (let i = 1; i < points.length; i++) {
    const p = points[i]
    if (p.x < minX) minX = p.x
    if (p.x > maxX) maxX = p.x
    if (p.y < minY) minY = p.y
    if (p.y > maxY) maxY = p.y
  }

  const width = maxX - minX
  const height = maxY - minY

  // If all points are the same, center on the point with minScale
  if (width === 0 && height === 0) {
    return {
      x: minX - canvasWidth / 2 / limits.minScale,
      y: minY - canvasHeight / 2 / limits.minScale,
      scale: limits.minScale,
    }
  }

  const scaleX = (canvasWidth - 2 * padding) / width
  const scaleY = (canvasHeight - 2 * padding) / height
  let scale = Math.min(scaleX, scaleY)

  // Clamp to limits
  scale = Math.min(limits.maxScale, Math.max(limits.minScale, scale))

  const centerX = (minX + maxX) / 2
  const centerY = (minY + maxY) / 2

  return {
    x: centerX - canvasWidth / 2 / scale,
    y: centerY - canvasHeight / 2 / scale,
    scale,
  }
}

/**
 * Hit-test a node at a screen-space point.
 * Returns the index of the topmost (highest index) matching node,
 * or null if no node is hit.
 * Respects viewport scale and per-node radii with a fallback.
 */
export function hitTestNode(
  viewport: GraphViewport,
  points: readonly Point[],
  screenPoint: Point,
  radii: readonly number[],
  fallbackRadius = 8,
): number | null {
  const worldPoint = screenToWorld(viewport, screenPoint)

  // Check from topmost (highest index) to bottom
  for (let i = points.length - 1; i >= 0; i--) {
    const p = points[i]
    const r = radii[i] ?? fallbackRadius
    const scaledRadius = r * viewport.scale
    const dx = worldPoint.x - p.x
    const dy = worldPoint.y - p.y
    if (dx * dx + dy * dy <= scaledRadius * scaledRadius) {
      return i
    }
  }

  return null
}
