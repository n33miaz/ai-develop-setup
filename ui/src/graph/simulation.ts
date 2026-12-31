/**
 * Barnes-Hut 2D force-directed layout simulation.
 * Pure, zero-dependency implementation with deterministic initialization.
 */

export interface SimulationConfig {
  /** Barnes-Hut opening angle (theta). Lower = more accurate, higher = faster. */
  theta: number
  /** Repulsion force strength between nodes. */
  repulsionStrength: number
  /** Spring (edge) rest length. */
  springLength: number
  /** Spring (edge) stiffness. */
  springStrength: number
  /** Center gravity force strength pulling nodes toward origin. */
  centerGravity: number
  /** Velocity damping factor (0..1). */
  damping: number
  /** Initial alpha (temperature) for cooling schedule. */
  alpha: number
  /** Fraction of alpha removed per step (0..1). */
  alphaDecay: number
  /** Minimum alpha; simulation settles when alpha < minAlpha. */
  minAlpha: number
  /** Maximum velocity magnitude clamp. */
  maxVelocity: number
}

const defaultConfig: SimulationConfig = {
  theta: 0.8,
  repulsionStrength: 50,
  springLength: 30,
  springStrength: 0.1,
  centerGravity: 0.01,
  damping: 0.9,
  alpha: 1,
  alphaDecay: 1 - Math.pow(0.001, 1 / 300),
  minAlpha: 0.001,
  maxVelocity: 100,
}

export interface Vec2 {
  x: number
  y: number
}

export interface Node {
  x: number
  y: number
  vx: number
  vy: number
  pinned: boolean
}

export interface Edge {
  source: number
  target: number
}

export interface SimulationState {
  nodes: Node[]
  edges: Edge[]
  config: SimulationConfig
  alpha: number
  settled: boolean
}

type QuadChildren = [QuadNode, QuadNode, QuadNode, QuadNode]

interface QuadNode {
  /** Geometric center of the cell; fixed once created. */
  cx: number
  cy: number
  /** Center of mass of the points inside the cell. */
  x: number
  y: number
  mass: number
  size: number
  children: QuadChildren | null
  nodeIndex: number | null
}

// Beyond this, cell spans and squared distances lose precision or overflow.
const MAX_COORDINATE = 1e9

/** False for NaN, infinities and magnitudes the force math cannot handle. */
function isUsable(x: number, y: number): boolean {
  return Math.abs(x) <= MAX_COORDINATE && Math.abs(y) <= MAX_COORDINATE
}

/**
 * Deterministic pseudo-random generator for reproducible initial placement.
 * Uses a simple linear congruential generator.
 */
class DeterministicRng {
  private state: number

  constructor(seed: number) {
    this.state = seed >>> 0
  }

  next(): number {
    this.state = (this.state * 1664525 + 1013904223) >>> 0
    return this.state / 0x100000000
  }
}

/**
 * Create initial node positions deterministically based on node count.
 * Places nodes on a circle with radius proportional to sqrt(count).
 */
function createInitialNodes(nodeCount: number): Node[] {
  const nodes: Node[] = []
  if (nodeCount === 0) return nodes

  const radius = Math.max(10, Math.sqrt(nodeCount) * 10)
  const rng = new DeterministicRng(nodeCount * 0x9e3779b9)

  for (let i = 0; i < nodeCount; i++) {
    const angle = (i / nodeCount) * 2 * Math.PI + rng.next() * 0.1
    const r = radius * (0.5 + rng.next() * 0.5)
    nodes.push({
      x: Math.cos(angle) * r,
      y: Math.sin(angle) * r,
      vx: 0,
      vy: 0,
      pinned: false,
    })
  }
  return nodes
}

/**
 * Build a quadtree from the current node positions.
 * Handles coincident points safely by adding a small epsilon.
 */
function buildQuadtree(nodes: Node[], theta: number): QuadNode {
  // Compute bounding box
  let minX = Infinity
  let minY = Infinity
  let maxX = -Infinity
  let maxY = -Infinity

  for (const node of nodes) {
    if (!isUsable(node.x, node.y)) continue
    if (node.x < minX) minX = node.x
    if (node.y < minY) minY = node.y
    if (node.x > maxX) maxX = node.x
    if (node.y > maxY) maxY = node.y
  }

  if (minX > maxX) {
    minX = minY = maxX = maxY = 0
  }

  // Expand slightly to handle coincident points
  const eps = 1e-6
  minX -= eps
  minY -= eps
  maxX += eps
  maxY += eps

  // Ensure minimum size for root to prevent degenerate quadtree
  const size = Math.max(maxX - minX, maxY - minY, 1)
  const centerX = (minX + maxX) / 2
  const centerY = (minY + maxY) / 2

  const root: QuadNode = {
    cx: centerX,
    cy: centerY,
    x: 0,
    y: 0,
    mass: 0,
    size,
    children: null,
    nodeIndex: null,
  }

  for (const [i, node] of nodes.entries()) {
    if (!isUsable(node.x, node.y)) continue
    insert(root, node, i, theta)
  }

  return root
}

function insert(quad: QuadNode, node: Node, index: number, theta: number): void {
  if (!isUsable(node.x, node.y)) return

  if (quad.nodeIndex !== null) {
    // Already has a node, subdivide
    const existingIndex = quad.nodeIndex
    // Store existing node position before subdividing
    const existingX = quad.x
    const existingY = quad.y
    quad.nodeIndex = null
    // Re-inserting counts this node again
    quad.mass = 0

    quad.children ??= createChildren(quad)

    // Re-insert existing node using its stored position
    insert(quad, { x: existingX, y: existingY, vx: 0, vy: 0, pinned: false }, existingIndex, theta)
    // Insert new node
    insert(quad, node, index, theta)
    return
  }

  if (!quad.children) {
    // Empty quadrant, store node here
    quad.nodeIndex = index
    quad.mass = 1
    quad.x = node.x
    quad.y = node.y
    return
  }

  // Minimum quadrant size to prevent infinite recursion with coincident points
  if (quad.size < 1e-4) {
    // Quadrant too small, accumulate at this level
    const totalMass = quad.mass + 1
    quad.x = (quad.x * quad.mass + node.x) / totalMass
    quad.y = (quad.y * quad.mass + node.y) / totalMass
    quad.mass = totalMass
    return
  }

  // Has children, find appropriate child
  const child = findChild(quad, node.x, node.y)
  insert(child, node, index, theta)

  // Update center of mass
  const totalMass = quad.mass + 1
  quad.x = (quad.x * quad.mass + node.x) / totalMass
  quad.y = (quad.y * quad.mass + node.y) / totalMass
  quad.mass = totalMass
}

function createChildren(parent: QuadNode): QuadChildren {
  const half = parent.size / 2
  const quarter = half / 2
  const { cx, cy } = parent
  const child = (dx: number, dy: number): QuadNode => ({
    cx: cx + dx,
    cy: cy + dy,
    x: 0,
    y: 0,
    mass: 0,
    size: half,
    children: null,
    nodeIndex: null,
  })

  return [
    child(-quarter, -quarter), // NW
    child(quarter, -quarter), // NE
    child(-quarter, quarter), // SW
    child(quarter, quarter), // SE
  ]
}

function findChild(quad: QuadNode, x: number, y: number): QuadNode {
  const children = quad.children
  if (!children) {
    // Should not happen if called correctly, but handle gracefully
    return quad
  }
  if (x < quad.cx) {
    return y < quad.cy ? children[0] : children[2]
  }
  return y < quad.cy ? children[1] : children[3]
}

/**
 * Compute repulsion force from quadtree using Barnes-Hut approximation.
 */
function computeRepulsion(
  node: Node,
  quad: QuadNode,
  theta: number,
  strength: number,
  out: Vec2,
): void {
  if (!isUsable(node.x, node.y)) return

  // Points from the other mass to this node, so the force pushes away
  const dx = node.x - quad.x
  const dy = node.y - quad.y
  const distSq = dx * dx + dy * dy

  // Skip if too close (including coincident points)
  if (distSq < 1e-12) return

  if (quad.nodeIndex !== null) {
    // Leaf node
    const dist = Math.sqrt(distSq)
    const force = (strength * quad.mass) / distSq
    out.x += (dx / dist) * force
    out.y += (dy / dist) * force
    return
  }

  // Check Barnes-Hut criterion
  if (quad.size / Math.sqrt(distSq) < theta) {
    // Treat as single body
    const dist = Math.sqrt(distSq)
    const force = (strength * quad.mass) / distSq
    out.x += (dx / dist) * force
    out.y += (dy / dist) * force
    return
  }

  // Recurse into children
  if (quad.children) {
    for (const child of quad.children) {
      if (child.mass > 0) {
        computeRepulsion(node, child, theta, strength, out)
      }
    }
  }
}

/**
 * Create a new simulation state.
 */
export function createSimulation(
  nodeCount: number,
  edges: Edge[],
  config?: Partial<SimulationConfig>,
): SimulationState {
  const mergedConfig: SimulationConfig = { ...defaultConfig, ...config }
  const nodes = createInitialNodes(nodeCount)

  // Filter valid edges (ignore out-of-range indices, self-loops handled in step)
  const validEdges = edges.filter(
    (e) => e.source >= 0 && e.source < nodeCount && e.target >= 0 && e.target < nodeCount,
  )

  return {
    nodes,
    edges: validEdges,
    config: mergedConfig,
    alpha: mergedConfig.alpha,
    settled: false,
  }
}

/**
 * Perform one simulation step.
 * Returns updated state with new alpha and settled status.
 */
export function step(state: SimulationState): SimulationState {
  const { nodes, edges, config, alpha } = state

  if (nodes.length === 0) {
    return { ...state, alpha: 0, settled: true }
  }

  // Build quadtree for repulsion
  const quadtree = buildQuadtree(nodes, config.theta)

  // Compute forces
  const forces: Vec2[] = nodes.map(() => ({ x: 0, y: 0 }))

  // Repulsion forces
  for (const [i, node] of nodes.entries()) {
    const force = forces[i]
    if (!force || node.pinned || !isUsable(node.x, node.y)) continue
    computeRepulsion(node, quadtree, config.theta, config.repulsionStrength, force)
  }

  // Spring forces (edges)
  for (const edge of edges) {
    const source = nodes[edge.source]
    const target = nodes[edge.target]
    const sourceForce = forces[edge.source]
    const targetForce = forces[edge.target]

    if (!source || !target || !sourceForce || !targetForce) continue
    if (!isUsable(source.x, source.y) || !isUsable(target.x, target.y)) continue

    const dx = target.x - source.x
    const dy = target.y - source.y
    const distSq = dx * dx + dy * dy

    if (distSq < 1e-12) continue // Coincident nodes

    const dist = Math.sqrt(distSq)
    const force = config.springStrength * (dist - config.springLength)
    const fx = (dx / dist) * force
    const fy = (dy / dist) * force

    if (!source.pinned) {
      sourceForce.x += fx
      sourceForce.y += fy
    }
    if (!target.pinned) {
      targetForce.x -= fx
      targetForce.y -= fy
    }
  }

  // Center gravity
  for (const [i, node] of nodes.entries()) {
    const force = forces[i]
    if (!force || node.pinned || !isUsable(node.x, node.y)) continue
    force.x -= node.x * config.centerGravity
    force.y -= node.y * config.centerGravity
  }

  // Update velocities and positions
  let maxMove = 0
  const newNodes = nodes.map((node, i) => {
    const force = forces[i]
    if (!force || node.pinned || !isUsable(node.x, node.y)) {
      return { ...node, vx: 0, vy: 0 }
    }

    let vx = node.vx * config.damping + force.x * alpha
    let vy = node.vy * config.damping + force.y * alpha

    // Clamp velocity
    const speed = Math.hypot(vx, vy)
    if (speed > config.maxVelocity) {
      const scale = config.maxVelocity / speed
      vx *= scale
      vy *= scale
    }

    const x = node.x + vx
    const y = node.y + vy

    // Track maximum movement for settlement detection
    const move = Math.hypot(vx, vy)
    if (move > maxMove) maxMove = move

    return { ...node, x, y, vx, vy }
  })

  // Cool down
  const newAlpha = alpha * (1 - config.alphaDecay)
  const settled = newAlpha < config.minAlpha && maxMove < config.minAlpha

  return {
    ...state,
    nodes: newNodes,
    alpha: newAlpha,
    settled,
  }
}

/**
 * Pin a node at a specific position (for drag interaction).
 * An unusable position leaves the state unchanged.
 */
export function pinNode(
  state: SimulationState,
  index: number,
  x: number,
  y: number,
): SimulationState {
  if (index < 0 || index >= state.nodes.length || !isUsable(x, y)) return state
  const nodes = [...state.nodes]
  nodes[index] = { ...nodes[index], x, y, vx: 0, vy: 0, pinned: true }
  return { ...state, nodes }
}

/**
 * Unpin a node, allowing it to move again.
 */
export function unpinNode(state: SimulationState, index: number): SimulationState {
  const node = state.nodes[index]
  if (!node) return state
  const nodes = [...state.nodes]
  nodes[index] = { ...node, pinned: false }
  return { ...state, nodes }
}

/**
 * Reheat the simulation to resume movement (e.g., after layout changes).
 */
export function reheat(state: SimulationState, alpha?: number): SimulationState {
  const newAlpha = alpha ?? state.config.alpha
  return { ...state, alpha: newAlpha, settled: false }
}
