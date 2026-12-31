import { describe, expect, it } from 'vitest'
import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'
import { highlightNeighborhood } from './highlight'

const doc: RecordGraphV1 = {
  version: 1,
  nodes: ['a', 'b', 'c', 'd', 'e'].map((id) => ({ kind: 'task', id })),
  edges: [
    { kind: 'link', from: 2, to: 1 },
    { kind: 'link', from: 0, to: 2 },
    { kind: 'link', from: 1, to: 3 },
    { kind: 'mentions', from: 1, to: 2 },
    { kind: 'link', from: 3, to: 3 },
  ],
  omitted: {
    invalid_entries: 0,
    duplicate_entries: 0,
    hidden_entries: 0,
    entries_over_node_limit: 0,
    references_over_entry_limit: 0,
    unresolved_references: 0,
    references_over_node_limit: 0,
    edges_over_limit: 0,
  },
}

describe('highlightNeighborhood', () => {
  it('emphasizes nothing without a hovered node', () => {
    expect(highlightNeighborhood(doc, null)).toEqual({ nodes: [], edges: [] })
  })

  it.each([-1, 5, 1.5, Number.NaN])('emphasizes nothing for the invalid index %s', (index) => {
    expect(highlightNeighborhood(doc, index)).toEqual({ nodes: [], edges: [] })
  })

  it('keeps only the node itself when it is isolated', () => {
    expect(highlightNeighborhood(doc, 4)).toEqual({ nodes: [4], edges: [] })
  })

  it('follows incoming edges', () => {
    expect(highlightNeighborhood({ ...doc, edges: [{ kind: 'link', from: 2, to: 0 }] }, 0)).toEqual(
      {
        nodes: [0, 2],
        edges: [0],
      },
    )
  })

  it('follows outgoing edges', () => {
    expect(highlightNeighborhood(doc, 0)).toEqual({ nodes: [0, 2], edges: [1] })
  })

  it('combines both directions and lists each neighbor once', () => {
    expect(highlightNeighborhood(doc, 1)).toEqual({ nodes: [1, 2, 3], edges: [0, 2, 3] })
  })

  it('includes a self loop', () => {
    expect(highlightNeighborhood(doc, 3)).toEqual({ nodes: [1, 3], edges: [2, 4] })
  })

  it('skips edges whose other endpoint is not a node', () => {
    const broken: RecordGraphV1 = { ...doc, edges: [{ kind: 'link', from: 0, to: 9 }] }
    expect(highlightNeighborhood(broken, 0)).toEqual({ nodes: [0], edges: [] })
  })
})
