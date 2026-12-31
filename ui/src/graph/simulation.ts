/**
 * Barnes-Hut 2D force-directed layout simulation.
 * Pure, zero-dependency implementation with deterministic initialization.
 */

/** Every value is a number of at least 0; only those that say so accept Infinity. */
export interface SimulationConfig {
  /** Barnes-Hut opening angle (theta). Lower = more accurate, higher = faster; may be Infinity. */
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
  /** Maximum velocity magnitude clamp; may be Infinity. */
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

/** Nodes sharing one exact position. */
interface Body {
  x: number
  y: number
  mass: number
}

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
  /** Members of a cell without children; empty once it is split. */
  bodies: Body[]
}

// Beyond this, cell spans and squared distances lose precision or overflow.
const MAX_COORDINATE = 1e9

// A larger graph would exhaust the memory of the page before its first step.
const MAX_NODE_COUNT = 1_000_000

// Cells below this size keep all their members instead of splitting again.
const MIN_CELL_SIZE = 1e-4

/** False for NaN, infinities and magnitudes the force math cannot handle. */
function isUsable(x: number, y: number): boolean {
  return Math.abs(x) <= MAX_COORDINATE && Math.abs(y) <= MAX_COORDINATE
}

function clampCoordinate(value: number): number {
  return Math.max(-MAX_COORDINATE, Math.min(MAX_COORDINATE, value))
}

function isNodeCount(value: number): boolean {
  return Number.isInteger(value) && value >= 0 && value <= MAX_NODE_COUNT
}

function isNodeIndex(index: number, nodeCount: number): boolean {
  return Number.isInteger(index) && index >= 0 && index < nodeCount
}

function isFiniteNonNegative(value: number): boolean {
  return Number.isFinite(value) && value >= 0
}

function isNonNegative(value: number): boolean {
  return value >= 0
}

function isFraction(value: number): boolean {
  return value >= 0 && value <= 1
}

const configDomains: Record<keyof SimulationConfig, (value: number) => boolean> = {
  theta: isNonNegative,
  repulsionStrength: isFiniteNonNegative,
  springLength: isFiniteNonNegative,
  springStrength: isFiniteNonNegative,
  centerGravity: isFiniteNonNegative,
  damping: isFraction,
  alpha: isFiniteNonNegative,
  alphaDecay: isFraction,
  minAlpha: isFiniteNonNegative,
  maxVelocity: isNonNegative,
}

/** Merge over the defaults, which also replace values outside their domain. */
function resolveConfig(config: Partial<SimulationConfig> = {}): SimulationConfig {
  const resolved = { ...defaultConfig, ...config }
  for (const key of Object.keys(defaultConfig) as (keyof SimulationConfig)[]) {
    if (!configDomains[key](resolved[key])) resolved[key] = defaultConfig[key]
  }
  return resolved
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
 */
function buildQuadtree(nodes: Node[]): QuadNode {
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
    bodies: [],
  }

  for (const node of nodes) {
    if (!isUsable(node.x, node.y)) continue
    insert(root, { x: node.x, y: node.y, mass: 1 })
  }

  return root
}

function insert(quad: QuadNode, body: Body): void {
  const totalMass = quad.mass + body.mass
  quad.x = (quad.x * quad.mass + body.x * body.mass) / totalMass
  quad.y = (quad.y * quad.mass + body.y * body.mass) / totalMass
  quad.mass = totalMass

  if (quad.children) {
    insert(findChild(quad, quad.children, body.x, body.y), body)
    return
  }

  const same = quad.bodies.find((other) => other.x === body.x && other.y === body.y)
  if (same) {
    same.mass += body.mass
    return
  }

  quad.bodies.push(body)
  if (quad.bodies.length === 1 || quad.size < MIN_CELL_SIZE) return

  const members = quad.bodies
  quad.bodies = []
  quad.children = createChildren(quad)
  for (const member of members) {
    insert(findChild(quad, quad.children, member.x, member.y), member)
  }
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
    bodies: [],
  })

  return [
    child(-quarter, -quarter), // NW
    child(quarter, -quarter), // NE
    child(-quarter, quarter), // SW
    child(quarter, quarter), // SE
  ]
}

function findChild(quad: QuadNode, children: QuadChildren, x: number, y: number): QuadNode {
  if (x < quad.cx) {
    return y < quad.cy ? children[0] : children[2]
  }
  return y < quad.cy ? children[1] : children[3]
}

/** Add the repulsion of one mass on the node; a coincident one, itself included, adds none. */
function addRepulsion(node: Node, body: Body, strength: number, out: Vec2): void {
  // Points from the other mass to this node, so the force pushes away
  const dx = node.x - body.x
  const dy = node.y - body.y
  const distSq = dx * dx + dy * dy
  if (distSq < 1e-12) return

  const dist = Math.sqrt(distSq)
  const force = (strength * body.mass) / distSq
  out.x += (dx / dist) * force
  out.y += (dy / dist) * force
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
  // Inside the cell its mass includes the node; beside it a center of mass gathered
  // in the far corner would hide a close member. Both cases always open the cell.
  const isNear = Math.abs(node.x - quad.cx) < quad.size && Math.abs(node.y - quad.cy) < quad.size
  const dx = node.x - quad.x
  const dy = node.y - quad.y

  if (!isNear && quad.size / Math.sqrt(dx * dx + dy * dy) < theta) {
    addRepulsion(node, quad, strength, out)
    return
  }

  for (const body of quad.bodies) addRepulsion(node, body, strength, out)

  if (!quad.children) return
  for (const child of quad.children) {
    if (child.mass > 0) computeRepulsion(node, child, theta, strength, out)
  }
}

/**
 * Create a new simulation state.
 * Throws a RangeError unless the node count is an integer from 0 to 1,000,000.
 */
export function createSimulation(
  nodeCount: number,
  edges: Edge[],
  config?: Partial<SimulationConfig>,
): SimulationState {
  if (!isNodeCount(nodeCount)) {
    throw new RangeError(`node count must be an integer from 0 to ${String(MAX_NODE_COUNT)}`)
  }
  const mergedConfig = resolveConfig(config)
  const nodes = createInitialNodes(nodeCount)

  // Filter valid edges (ignore out-of-range indices, self-loops handled in step).
  // Copies keep later changes to the caller's objects away from the checked indices.
  const validEdges = edges
    .map(({ source, target }) => ({ source, target }))
    .filter((e) => isNodeIndex(e.source, nodeCount) && isNodeIndex(e.target, nodeCount))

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
  const { nodes, edges, config } = state
  const alpha = isFiniteNonNegative(state.alpha) ? state.alpha : 0

  if (nodes.length === 0) {
    return { ...state, alpha: 0, settled: true }
  }

  // Build quadtree for repulsion
  const quadtree = buildQuadtree(nodes)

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
    if (Math.hypot(vx, vy) > config.maxVelocity) {
      // The magnitude of two finite components can overflow, so shrink them first
      const largest = Math.max(Math.abs(vx), Math.abs(vy))
      const ux = vx / largest
      const uy = vy / largest
      const scale = config.maxVelocity / Math.hypot(ux, uy)
      vx = ux * scale
      vy = uy * scale
    }

    // An overflowed force or a corrupt velocity has no direction left to follow
    if (!Number.isFinite(vx) || !Number.isFinite(vy)) vx = vy = 0

    const x = clampCoordinate(node.x + vx)
    const y = clampCoordinate(node.y + vy)
    // At the border only the distance really covered counts as velocity
    if (x !== node.x + vx) vx = x - node.x
    if (y !== node.y + vy) vy = y - node.y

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
  if (!isNodeIndex(index, state.nodes.length) || !isUsable(x, y)) return state
  const nodes = [...state.nodes]
  nodes[index] = { ...nodes[index], x, y, vx: 0, vy: 0, pinned: true }
  return { ...state, nodes }
}

/**
 * Unpin a node, allowing it to move again.
 */
export function unpinNode(state: SimulationState, index: number): SimulationState {
  const node = state.nodes[index]
  if (!node || !isNodeIndex(index, state.nodes.length)) return state
  const nodes = [...state.nodes]
  nodes[index] = { ...node, pinned: false }
  return { ...state, nodes }
}

/**
 * Reheat the simulation to resume movement (e.g., after layout changes).
 * An invalid temperature leaves the state unchanged.
 */
export function reheat(state: SimulationState, alpha?: number): SimulationState {
  const newAlpha = alpha ?? state.config.alpha
  if (!isFiniteNonNegative(newAlpha)) return state
  return { ...state, alpha: newAlpha, settled: false }
}
