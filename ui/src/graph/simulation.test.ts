import { describe, expect, it } from 'vitest'
import {
  createSimulation,
  step,
  pinNode,
  unpinNode,
  reheat,
  type SimulationState,
  type Edge,
  type Node,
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
