import { describe, expect, it, vi } from 'vitest'
import {
  createSimulation,
  step,
  pinNode,
  unpinNode,
  reheat,
  type SimulationState,
  type Edge,
  type Node,
  type SimulationConfig,
  type Vec2,
} from './simulation'

function runSteps(state: SimulationState, steps: number): SimulationState {
  let current = state
  for (let i = 0; i < steps; i++) {
    current = step(current)
  }
  return current
}

function nodeAt(state: SimulationState, index: number): Node {
  const node = state.nodes[index]
  if (!node) throw new Error(`no node at index ${String(index)}`)
  return node
}

function allFinite(state: SimulationState): boolean {
  return state.nodes.every(
    (n) => isFinite(n.x) && isFinite(n.y) && isFinite(n.vx) && isFinite(n.vy),
  )
}

/** State with one resting node on each point. */
function place(points: Vec2[], config?: Partial<SimulationConfig>): SimulationState {
  const state = createSimulation(points.length, [], config)
  return { ...state, nodes: state.nodes.map((node, i) => ({ ...node, ...points[i] })) }
}

/** Repeatable points in a square with the given half side. */
function scatter(count: number, half: number): Vec2[] {
  let seed = 7
  const next = () => {
    seed = (seed * 48271) % 2147483647
    return (seed / 2147483647) * 2 * half - half
  }
  return Array.from({ length: count }, () => ({ x: next(), y: next() }))
}

/** Exact repulsion on one point; pairs closer than 1e-6 have no direction and add nothing. */
function directSum(points: Vec2[], index: number, strength: number) {
  const self = points[index] ?? { x: NaN, y: NaN }
  const total = { x: 0, y: 0, magnitude: 0 }
  for (const other of points) {
    const dx = self.x - other.x
    const dy = self.y - other.y
    const distSq = dx * dx + dy * dy
    if (distSq < 1e-12) continue
    const force = strength / distSq
    total.x += (dx / Math.sqrt(distSq)) * force
    total.y += (dy / Math.sqrt(distSq)) * force
    total.magnitude += force
  }
  return total
}

describe('Barnes-Hut force simulation', () => {
  describe('empty and single-node graphs', () => {
    it('empty graph remains finite and settles immediately', () => {
      const state = createSimulation(0, [])
      expect(state.nodes).toHaveLength(0)
      expect(state.alpha).toBe(1)
      expect(state.settled).toBe(false)

      const stepped = step(state)
      expect(stepped.alpha).toBeLessThan(1)
      expect(stepped.settled).toBe(true)
      expect(allFinite(stepped)).toBe(true)
    })

    it('single node remains finite and settles', () => {
      const state = createSimulation(1, [])
      expect(state.nodes).toHaveLength(1)
      expect(allFinite(state)).toBe(true)

      const stepped = runSteps(state, 2000)
      expect(allFinite(stepped)).toBe(true)
      expect(stepped.settled).toBe(true)
      // Single node moves toward origin due to center gravity
      // Center gravity is weak so it may not reach <1 in default steps
      expect(Math.hypot(nodeAt(stepped, 0).x, nodeAt(stepped, 0).y)).toBeLessThan(20)
    })
  })

  describe('two disconnected nodes', () => {
    it('repel apart from each other initially but center gravity pulls them', () => {
      const state = createSimulation(2, [])

      const stepped = runSteps(state, 200)
      expect(allFinite(stepped)).toBe(true)

      const finalDist = Math.hypot(
        nodeAt(stepped, 0).x - nodeAt(stepped, 1).x,
        nodeAt(stepped, 0).y - nodeAt(stepped, 1).y,
      )

      // With center gravity, nodes settle at finite distance
      expect(finalDist).toBeGreaterThan(0)
      expect(finalDist).toBeLessThan(100)
    })
  })

  describe('repulsion', () => {
    it('pushes unconnected nodes apart', () => {
      const state = createSimulation(2, [], { centerGravity: 0 })
      const distance = (s: SimulationState) =>
        Math.hypot(nodeAt(s, 0).x - nodeAt(s, 1).x, nodeAt(s, 0).y - nodeAt(s, 1).y)

      expect(distance(step(state))).toBeGreaterThan(distance(state))
    })

    it('counts every node once when approximating a distant group', () => {
      let state = createSimulation(3, [], { centerGravity: 0 })
      state = pinNode(state, 1, 1000, 0)
      state = pinNode(state, 2, 1001, 0)
      state = { ...state, nodes: [{ ...nodeAt(state, 0), x: 0, y: 0 }, ...state.nodes.slice(1)] }

      const exact = -50 / 1000 ** 2 - 50 / 1001 ** 2
      expect(nodeAt(step(state), 0).vx).toBeCloseTo(exact, 8)
    })

    it('stays close to the exact all-pairs forces with the default opening angle', () => {
      const approximate = step(createSimulation(200, [], { centerGravity: 0 }))
      const exact = step(createSimulation(200, [], { centerGravity: 0, theta: 0 }))

      let error = 0
      let total = 0
      for (const [i, node] of exact.nodes.entries()) {
        error += Math.hypot(
          nodeAt(approximate, i).vx - node.vx,
          nodeAt(approximate, i).vy - node.vy,
        )
        total += Math.hypot(node.vx, node.vy)
      }

      expect(error / total).toBeLessThan(0.05)
    })
  })

  describe('two edge-connected nodes', () => {
    it('converge toward finite equilibrium', () => {
      const edges: Edge[] = [{ source: 0, target: 1 }]
      const connected = createSimulation(2, edges)

      const steppedConnected = runSteps(connected, 300)

      expect(allFinite(steppedConnected)).toBe(true)

      const distConnected = Math.hypot(
        nodeAt(steppedConnected, 0).x - nodeAt(steppedConnected, 1).x,
        nodeAt(steppedConnected, 0).y - nodeAt(steppedConnected, 1).y,
      )

      // Connected nodes settle at spring length equilibrium
      expect(distConnected).toBeGreaterThan(0)
      expect(distConnected).toBeLessThan(100)
    })
  })

  describe('coincident nodes', () => {
    it('do not hang or produce NaN', () => {
      // Create simulation with 3 nodes, then manually set two to same position
      const state = createSimulation(3, [
        { source: 0, target: 1 },
        { source: 1, target: 2 },
      ])
      const nodes = [...state.nodes]
      nodes[0] = { ...nodeAt(state, 0), x: 0, y: 0 }
      nodes[1] = { ...nodeAt(state, 1), x: 0, y: 0 }
      const coincidentState = { ...state, nodes }

      const stepped = runSteps(coincidentState, 1000)
      expect(allFinite(stepped)).toBe(true)
      expect(stepped.settled).toBe(true)
    })

    it('all nodes at origin with edges still produces finite result', () => {
      const edges: Edge[] = [
        { source: 0, target: 1 },
        { source: 1, target: 2 },
        { source: 2, target: 0 },
      ]
      const state = createSimulation(3, edges)
      const nodes = state.nodes.map((n) => ({ ...n, x: 0, y: 0 }))
      const originState = { ...state, nodes }

      const stepped = runSteps(originState, 100)
      expect(allFinite(stepped)).toBe(true)
    })
  })

  describe('pinning and unpinning', () => {
    it('pinned nodes stay fixed during step while neighbors adjust', () => {
      const edges: Edge[] = [
        { source: 0, target: 1 },
        { source: 1, target: 2 },
      ]
      let state = createSimulation(3, edges)

      // Pin node 1 at a specific position
      state = pinNode(state, 1, 100, 50)
      const pinnedX = nodeAt(state, 1).x
      const pinnedY = nodeAt(state, 1).y

      const initialNeighbor0 = { x: nodeAt(state, 0).x, y: nodeAt(state, 0).y }
      const initialNeighbor2 = { x: nodeAt(state, 2).x, y: nodeAt(state, 2).y }

      state = runSteps(state, 50)

      // Pinned node should not move
      expect(nodeAt(state, 1).x).toBeCloseTo(pinnedX, 5)
      expect(nodeAt(state, 1).y).toBeCloseTo(pinnedY, 5)
      expect(nodeAt(state, 1).pinned).toBe(true)

      // Unpinned neighbors should have moved
      expect(nodeAt(state, 0).x).not.toBeCloseTo(initialNeighbor0.x, 2)
      expect(nodeAt(state, 2).x).not.toBeCloseTo(initialNeighbor2.x, 2)
    })

    it('unpinning allows movement again', () => {
      const edges: Edge[] = [{ source: 0, target: 1 }]
      let state = createSimulation(2, edges)

      // Pin node 0 away from origin so there's a force when unpinned
      state = pinNode(state, 0, 50, 30)
      state = runSteps(state, 20)
      const posAfterPin = { x: nodeAt(state, 0).x, y: nodeAt(state, 0).y }

      state = unpinNode(state, 0)
      // Reheat with moderate alpha to get noticeable movement without instability
      state = reheat(state, 0.5)
      state = runSteps(state, 50)

      // Node should have moved after unpinning (spring force pulls it toward node 1)
      const moved =
        Math.hypot(nodeAt(state, 0).x - posAfterPin.x, nodeAt(state, 0).y - posAfterPin.y) > 0.1
      expect(moved).toBe(true)
      expect(nodeAt(state, 0).pinned).toBe(false)
    })

    it('pin/unpin with invalid index returns unchanged state', () => {
      const state = createSimulation(2, [])
      expect(pinNode(state, -1, 0, 0)).toBe(state)
      expect(pinNode(state, 5, 0, 0)).toBe(state)
      expect(unpinNode(state, -1)).toBe(state)
      expect(unpinNode(state, 5)).toBe(state)
    })
  })

  describe('deterministic output', () => {
    it('identical runs produce identical results', () => {
      const edges: Edge[] = [
        { source: 0, target: 1 },
        { source: 1, target: 2 },
        { source: 2, target: 3 },
        { source: 3, target: 0 },
      ]

      const state1 = createSimulation(4, edges)
      const state2 = createSimulation(4, edges)

      const stepped1 = runSteps(state1, 50)
      const stepped2 = runSteps(state2, 50)

      for (let i = 0; i < 4; i++) {
        expect(nodeAt(stepped1, i).x).toBeCloseTo(nodeAt(stepped2, i).x, 10)
        expect(nodeAt(stepped1, i).y).toBeCloseTo(nodeAt(stepped2, i).y, 10)
        expect(nodeAt(stepped1, i).vx).toBeCloseTo(nodeAt(stepped2, i).vx, 10)
        expect(nodeAt(stepped1, i).vy).toBeCloseTo(nodeAt(stepped2, i).vy, 10)
      }
    })
  })

  describe('cooling and settlement', () => {
    it('stops active motion once alpha < minAlpha', () => {
      const state = createSimulation(5, [{ source: 0, target: 1 }])
      const stepped = runSteps(state, 1000)
      expect(stepped.settled).toBe(true)
      expect(stepped.alpha).toBeLessThan(state.config.minAlpha)
    })

    it('cools gradually, reaching minAlpha after about 300 steps', () => {
      let state = createSimulation(2, [])
      let steps = 0
      while (state.alpha >= state.config.minAlpha && steps < 1000) {
        state = step(state)
        steps++
      }

      expect(steps).toBeGreaterThanOrEqual(299)
      expect(steps).toBeLessThanOrEqual(301)
    })

    it('reheat resumes motion', () => {
      const edges: Edge[] = [{ source: 0, target: 1 }]
      let state = createSimulation(2, edges)
      state = runSteps(state, 1000)
      expect(state.settled).toBe(true)
      expect(state.alpha).toBeLessThan(state.config.minAlpha)

      // Capture positions at settled state
      const settledPos = state.nodes.map((n) => ({ x: n.x, y: n.y }))

      // Reheat
      state = reheat(state)
      expect(state.settled).toBe(false)
      expect(state.alpha).toBeGreaterThan(state.config.minAlpha)

      // Run a few more steps
      state = runSteps(state, 20)

      // Nodes should have moved from settled positions
      let moved = false
      for (const [i, pos] of settledPos.entries()) {
        if (
          Math.abs(nodeAt(state, i).x - pos.x) > 0.01 ||
          Math.abs(nodeAt(state, i).y - pos.y) > 0.01
        ) {
          moved = true
        }
      }
      expect(moved).toBe(true)
    })

    it('reheat with custom alpha uses that alpha', () => {
      const state = createSimulation(2, [])
      const reheated = reheat(state, 0.5)
      expect(reheated.alpha).toBe(0.5)
      expect(reheated.settled).toBe(false)
    })
  })

  describe('moderate-size synthetic graph', () => {
    it('500 nodes, 750 edges completes steps with all coordinates finite', () => {
      const nodeCount = 500
      const edges: Edge[] = []

      // Create a connected graph with some random-ish edges
      for (let i = 1; i < nodeCount; i++) {
        edges.push({ source: i, target: Math.floor(i * 0.618) % i })
      }

      // Add extra edges
      for (let i = 0; i < 250; i++) {
        const a = Math.floor((i * 123457) % nodeCount)
        const b = Math.floor((i * 765431) % nodeCount)
        if (a !== b) edges.push({ source: a, target: b })
      }

      const state = createSimulation(nodeCount, edges)
      expect(state.nodes).toHaveLength(nodeCount)
      expect(state.edges.length).toBeGreaterThanOrEqual(748) // Some self-loops filtered

      const stepped = runSteps(state, 100)
      expect(allFinite(stepped)).toBe(true)
      expect(stepped.nodes.length).toBe(nodeCount)
    })
  })

  describe('unusable coordinates', () => {
    it.each([Infinity, -Infinity, NaN, 1.7e308])('pinNode rejects %s', (value) => {
      const state = createSimulation(4, [])

      expect(pinNode(state, 0, value, 0)).toBe(state)
      expect(pinNode(state, 0, 0, value)).toBe(state)
    })

    it.each([
      [Infinity, -Infinity],
      [-Infinity, NaN],
      [1.7e308, -1.7e308],
    ])('steps a state holding %s and %s without spreading it', (first, second) => {
      const state = createSimulation(5, [
        { source: 0, target: 2 },
        { source: 1, target: 3 },
      ])
      const nodes = [...state.nodes]
      nodes[0] = { ...nodeAt(state, 0), x: first, y: first }
      nodes[1] = { ...nodeAt(state, 1), x: second, y: second }

      const stepped = runSteps({ ...state, nodes }, 50)

      expect(allFinite({ ...stepped, nodes: stepped.nodes.slice(2) })).toBe(true)
      expect(nodeAt(stepped, 0).x).toBe(first)
      expect(nodeAt(stepped, 1).x).toBe(second)
    })
  })

  describe('repulsion against the direct sum over pairs', () => {
    const strength = 1e-3
    const layouts: Record<string, () => Vec2[]> = {
      random: () => scatter(150, 200),
      coincident: () => [
        ...Array.from({ length: 20 }, () => ({ x: 10, y: 0 })),
        ...Array.from({ length: 20 }, () => ({ x: -3, y: 7 })),
        { x: 0, y: 0 },
      ],
      near: () => [...scatter(40, 5e-5), { x: 1, y: 1 }, { x: 1 + 2e-5, y: 1 }],
      'one corner': () => [
        { x: 0, y: 0 },
        ...Array.from({ length: 19 }, (_, i) => ({ x: 10 + (i + 1) / 1000, y: 10 })),
      ],
      'mass in the far corner of the next cell': () => [
        { x: -0.06, y: -0.06 },
        { x: 0.05, y: 0.05 },
        { x: -10, y: -10 },
        ...scatter(30, 0.01).map((p) => ({ x: 9.9 + p.x, y: 9.9 + p.y })),
      ],
      'near the coordinate limit': () =>
        scatter(40, 50).map((p) => ({ x: 1e9 - 60 + p.x, y: 60 - 1e9 + p.y })),
      'on a center of mass': () => [
        { x: 0, y: 0 },
        ...[-8, -4, 4, 8].flatMap((d) => [
          { x: d, y: d },
          { x: d, y: -d },
        ]),
      ],
    }

    function errors(points: Vec2[], theta?: number): { worst: number; mean: number } {
      const state = place(points, {
        centerGravity: 0,
        repulsionStrength: strength,
        maxVelocity: Infinity,
        ...(theta === undefined ? {} : { theta }),
      })
      const stepped = step(state)
      let worst = 0
      let sum = 0
      for (const i of points.keys()) {
        const exact = directSum(points, i, strength)
        const node = nodeAt(stepped, i)
        // Relative to the summed magnitudes, so balanced forces do not divide by zero
        const error = Math.hypot(node.vx - exact.x, node.vy - exact.y) / (exact.magnitude || 1)
        worst = Math.max(worst, error)
        sum += error
      }
      return { worst, mean: sum / points.length }
    }

    it.each(Object.keys(layouts))('equals it with theta 0: %s', (name) => {
      expect(errors(layouts[name]?.() ?? [], 0).worst).toBeLessThan(1e-9)
    })

    it.each(Object.keys(layouts))(
      'stays within 30% per node and 10% on average by default: %s',
      (name) => {
        const { worst, mean } = errors(layouts[name]?.() ?? [])
        expect(worst).toBeLessThan(0.3)
        expect(mean).toBeLessThan(0.1)
      },
    )

    it('keeps every member of a cell that cannot be split further', () => {
      const state = place(
        [
          { x: 0, y: 0 },
          { x: 10, y: 0 },
          { x: 10, y: 0 },
        ],
        { centerGravity: 0, theta: 0 },
      )
      expect(nodeAt(step(state), 0).vx).toBeCloseTo(-1, 12)
    })

    it.each([0.8, 1, 5, Infinity])('never counts the asked node with theta %s', (theta) => {
      const points = layouts['one corner']?.() ?? []
      const exact = directSum(points, 0, 50)
      const stepped = step(place(points, { centerGravity: 0, theta }))
      expect(nodeAt(stepped, 0).vx).toBeCloseTo(exact.x, 3)
    })
  })

  describe('step output limits', () => {
    const limit = 1e9

    it.each([
      ['right', 1, 0],
      ['left', -1, 0],
      ['bottom', 0, 1],
      ['top', 0, -1],
      ['corner', 1, 1],
    ])('keeps a node pushed past the %s border inside and active', (_, sx, sy) => {
      const state = place(
        [
          { x: sx * limit, y: sy * limit },
          { x: sx * (limit - 1), y: sy * (limit - 1) },
        ],
        { centerGravity: 0 },
      )
      const stepped = step(state)
      const node = nodeAt(stepped, 0)
      expect([node.x, node.y]).toEqual([sx * limit + 0, sy * limit + 0])
      expect([node.vx, node.vy]).toEqual([0, 0])

      // Still inside the usable range, so the forces keep acting on it
      const pulled = { ...stepped, config: { ...stepped.config, centerGravity: 1 } }
      const after = nodeAt(step(pulled), 0)
      expect(Math.hypot(after.x, after.y)).toBeLessThan(Math.hypot(node.x, node.y))
    })

    it('still slides along the border it touches', () => {
      const state = place(
        [
          { x: limit, y: 0 },
          { x: limit - 1, y: -1 },
        ],
        { centerGravity: 0 },
      )
      const node = nodeAt(step(state), 0)
      expect(node.x).toBe(limit)
      expect(node.y).toBeGreaterThan(0)
    })

    it.each([NaN, Infinity, -Infinity])('recovers from a velocity of %s', (velocity) => {
      const state = createSimulation(2, [])
      const nodes = [{ ...nodeAt(state, 0), vx: velocity }, nodeAt(state, 1)]
      expect(allFinite(step({ ...state, nodes }))).toBe(true)
    })

    it('stays finite when a force overflows', () => {
      const state = createSimulation(3, [], { repulsionStrength: Number.MAX_VALUE, alpha: 1e9 })
      expect(allFinite(runSteps(state, 3))).toBe(true)
    })
  })

  describe('node count validation', () => {
    it.each([1.5, 0.5, -1, -0.5, NaN, Infinity, -Infinity, 2 ** 53, 1_000_001])(
      'rejects %s before allocating',
      (count) => {
        // An endless count must fail at the first allocation instead of hanging the run
        const push = vi.spyOn(Array.prototype, 'push').mockImplementation(() => {
          throw new Error('allocated')
        })
        let error: unknown
        try {
          createSimulation(count, [])
        } catch (caught) {
          error = caught
        } finally {
          push.mockRestore()
        }
        expect(error).toBeInstanceOf(RangeError)
      },
    )
  })

  describe('temperature validation', () => {
    const invalid = [NaN, Infinity, -Infinity, -1]

    it.each(invalid)('reheat ignores %s', (alpha) => {
      const state = createSimulation(2, [])
      expect(reheat(state, alpha)).toBe(state)
    })

    it.each(invalid)('creation replaces %s with the default', (alpha) => {
      const state = createSimulation(2, [], { alpha })
      expect(state.alpha).toBe(1)
      expect(reheat(state).alpha).toBe(1)
      expect(allFinite(step(state))).toBe(true)
    })

    it.each(invalid)('step treats %s as cold and can settle', (alpha) => {
      const stepped = runSteps({ ...createSimulation(2, []), alpha }, 200)
      expect(allFinite(stepped)).toBe(true)
      expect(stepped.settled).toBe(true)
    })

    it('accepts zero', () => {
      expect(reheat(createSimulation(2, []), 0).alpha).toBe(0)
      expect(createSimulation(2, [], { alpha: 0 }).alpha).toBe(0)
    })
  })

  describe('configuration validation', () => {
    it.each([
      'theta',
      'repulsionStrength',
      'springLength',
      'springStrength',
      'centerGravity',
      'damping',
      'alphaDecay',
      'minAlpha',
      'maxVelocity',
    ] as const)('replaces a NaN %s with the default', (key) => {
      const state = createSimulation(2, [], { [key]: NaN })
      expect(state.config).toEqual(createSimulation(2, []).config)
    })

    it.each([
      ['theta', -1],
      ['repulsionStrength', -1],
      ['repulsionStrength', Infinity],
      ['springLength', -1],
      ['springLength', Infinity],
      ['springStrength', -1],
      ['springStrength', Infinity],
      ['centerGravity', -1],
      ['centerGravity', Infinity],
      ['damping', -0.1],
      ['damping', 1.1],
      ['alphaDecay', -1],
      ['alphaDecay', 2],
      ['minAlpha', -1],
      ['minAlpha', Infinity],
      ['maxVelocity', -1],
    ] as const)('replaces an out-of-range %s of %s with the default', (key, value) => {
      const state = createSimulation(2, [], { [key]: value })
      expect(state.config).toEqual(createSimulation(2, []).config)
    })

    it.each([
      ['theta', 0],
      ['theta', Infinity],
      ['repulsionStrength', 0],
      ['springLength', 0],
      ['springStrength', 0],
      ['centerGravity', 0],
      ['centerGravity', 1e308],
      ['damping', 0],
      ['damping', 1],
      ['alphaDecay', 0],
      ['alphaDecay', 1],
      ['minAlpha', 0],
      ['maxVelocity', 0],
      ['maxVelocity', Infinity],
    ] as const)('keeps a %s of %s', (key, value) => {
      expect(createSimulation(2, [], { [key]: value }).config[key]).toBe(value)
    })
  })

  describe('spring force', () => {
    it.each([
      ['pulls the ends of a stretched edge together', 50, 2],
      ['pushes the ends of a compressed edge apart', 10, -2],
    ])('%s', (_, length, speed) => {
      const config = { centerGravity: 0, repulsionStrength: 0 }
      const state = place(
        [
          { x: 0, y: 0 },
          { x: length, y: 0 },
        ],
        config,
      )
      const stepped = step({ ...state, edges: [{ source: 0, target: 1 }] })

      expect(nodeAt(stepped, 0).vx).toBeCloseTo(speed, 12)
      expect(nodeAt(stepped, 1).vx).toBeCloseTo(-speed, 12)
    })
  })

  describe('input ownership', () => {
    it('ignores later changes to the edges it was created from', () => {
      const edge = { source: 0, target: 1 }
      const state = createSimulation(2, [edge])
      const before = step(state)

      edge.source = 1
      edge.target = 2

      expect(state.edges).toEqual([{ source: 0, target: 1 }])
      expect(step(state).nodes).toEqual(before.nodes)
    })
  })

  describe('velocity limit', () => {
    it('keeps the direction when the speed of two finite components overflows', () => {
      let state = createSimulation(1, [], { centerGravity: 1e308 })
      state = unpinNode(pinNode(state, 0, 1.3, 1.3), 0)

      const node = nodeAt(step(state), 0)

      expect(node.vx).toBeCloseTo(-100 / Math.SQRT2, 10)
      expect(node.vy).toBeCloseTo(-100 / Math.SQRT2, 10)
    })
  })

  describe('node index validation', () => {
    const invalid = [0.5, 1.5, NaN, Infinity, -Infinity, -1, 2]

    it.each(invalid)('pinning and unpinning ignore %s', (index) => {
      const state = createSimulation(2, [])
      expect(pinNode(state, index, 1, 1)).toBe(state)
      expect(unpinNode(state, index)).toBe(state)
    })

    it.each(invalid)('edges using %s are dropped', (index) => {
      const state = createSimulation(2, [
        { source: index, target: 1 },
        { source: 0, target: index },
        { source: 0, target: 1 },
      ])
      expect(state.edges).toEqual([{ source: 0, target: 1 }])
    })
  })

  describe('edge cases', () => {
    it('ignores out-of-range edge indices', () => {
      const edges: Edge[] = [
        { source: 0, target: 1 },
        { source: 5, target: 0 }, // Invalid
        { source: 0, target: -1 }, // Invalid
        { source: 1, target: 2 },
      ]
      const state = createSimulation(3, edges)
      // Should only have valid edges
      expect(state.edges.length).toBe(2)
      const stepped = runSteps(state, 50)
      expect(allFinite(stepped)).toBe(true)
    })

    it('handles self-loops gracefully', () => {
      const edges: Edge[] = [
        { source: 0, target: 0 }, // Self-loop
        { source: 1, target: 1 }, // Self-loop
        { source: 0, target: 1 },
      ]
      const state = createSimulation(2, edges)
      expect(state.edges.length).toBe(3) // Self-loops kept but handled in step
      const stepped = runSteps(state, 50)
      expect(allFinite(stepped)).toBe(true)
    })

    it('disconnected components settle independently', () => {
      const edges: Edge[] = [
        { source: 0, target: 1 }, // Component 1
        { source: 2, target: 3 }, // Component 2
      ]
      const state = createSimulation(4, edges)
      const stepped = runSteps(state, 1000)
      expect(allFinite(stepped)).toBe(true)
      expect(stepped.settled).toBe(true)

      // Each component should be internally cohesive
      const dist01 = Math.hypot(
        nodeAt(stepped, 0).x - nodeAt(stepped, 1).x,
        nodeAt(stepped, 0).y - nodeAt(stepped, 1).y,
      )
      const dist23 = Math.hypot(
        nodeAt(stepped, 2).x - nodeAt(stepped, 3).x,
        nodeAt(stepped, 2).y - nodeAt(stepped, 3).y,
      )
      expect(dist01).toBeLessThan(100)
      expect(dist23).toBeLessThan(100)
    })
  })
})
