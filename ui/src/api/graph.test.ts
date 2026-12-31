import { expect, it } from 'vitest'
import type { RecordGraphV1 } from './contracts'
import { filterGraphByKinds, validateGraphDocument } from './graph'

function graph(nodes: RecordGraphV1['nodes'], edges: RecordGraphV1['edges'] = []): RecordGraphV1 {
  return {
    version: 1,
    nodes,
    edges,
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
}

it('accepts unique ids within each node family', () => {
  expect(() => {
    validateGraphDocument(
      graph([
        { kind: 'file', id: 'same' },
        { kind: 'memory', id: 'same' },
        { kind: 'task', id: 'same' },
        { kind: 'github', id: 'same' },
      ]),
    )
  }).not.toThrow()
})

it.each([
  [{ from: 1, to: 0, kind: 'link' }],
  [{ from: 0.5, to: 0, kind: 'link' }],
  [{ from: 0, to: -1, kind: 'link' }],
  [{ from: 0, to: 1.25, kind: 'link' }],
] as const)('rejects invalid edge indices: %j', (edge) => {
  expect(() => {
    validateGraphDocument(graph([{ kind: 'file', id: 'a' }], [edge]))
  }).toThrow('invalid graph edge index')
})

it.each([
  [
    { kind: 'file', id: 'duplicate' },
    { kind: 'file', id: 'duplicate' },
  ],
  [
    { kind: 'file', id: 'duplicate' },
    { kind: 'folder', id: 'duplicate' },
  ],
] as const)('rejects duplicate ids within the workspace family: %j', (first, second) => {
  expect(() => {
    validateGraphDocument(graph([first, second]))
  }).toThrow('duplicate graph node id')
})

it('rejects contains edges leaving opaque nodes', () => {
  expect(() => {
    validateGraphDocument(
      graph(
        [
          { kind: 'opaque', id: 'folder' },
          { kind: 'file', id: 'child' },
        ],
        [{ from: 0, to: 1, kind: 'contains' }],
      ),
    )
  }).toThrow('opaque graph node cannot contain children')
})

it('filters nodes and remaps retained edge indices', () => {
  const source = graph(
    [
      { kind: 'folder', id: 'folder' },
      { kind: 'file', id: 'file' },
      { kind: 'memory', id: 'memory' },
      { kind: 'task', id: 'task' },
    ],
    [
      { from: 0, to: 1, kind: 'contains' },
      { from: 1, to: 2, kind: 'mentions' },
      { from: 2, to: 3, kind: 'task' },
    ],
  )

  expect(filterGraphByKinds(source, new Set(['file', 'memory']))).toMatchObject({
    nodes: [
      { kind: 'file', id: 'file' },
      { kind: 'memory', id: 'memory' },
    ],
    edges: [{ from: 0, to: 1, kind: 'mentions' }],
    omitted: source.omitted,
  })
})
