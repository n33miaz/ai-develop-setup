import { describe, expect, it } from 'vitest'
import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'
import {
  buildAdjacency,
  collectTimelineBounds,
  filterGraphByDateRange,
  searchGraphNodes,
} from './query'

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

describe('buildAdjacency', () => {
  it('collects incoming, outgoing, self loops, and unique neighbors', () => {
    const doc = graph(
      [
        { kind: 'task', id: 'a' },
        { kind: 'task', id: 'b' },
      ],
      [
        { from: 0, to: 1, kind: 'link' },
        { from: 1, to: 1, kind: 'task' },
      ],
    )
    const adjacency = buildAdjacency(doc)
    expect(adjacency.outgoing).toEqual([[doc.edges[0]], [doc.edges[1]]])
    expect(adjacency.incoming).toEqual([[], doc.edges])
    expect(adjacency.neighborsOf(0)).toEqual(new Set([1]))
    expect(adjacency.neighborsOf(1)).toEqual(new Set([0, 1]))
  })

  it('ignores edges with invalid endpoints', () => {
    const adjacency = buildAdjacency(
      graph(
        [{ kind: 'task', id: 'a' }],
        [
          { from: -1, to: 0, kind: 'link' },
          { from: 0, to: 1, kind: 'link' },
        ],
      ),
    )
    expect(adjacency.incoming).toEqual([[]])
    expect(adjacency.outgoing).toEqual([[]])
    expect(adjacency.neighborsOf(4)).toEqual(new Set())
  })
})

describe('searchGraphNodes', () => {
  const doc = graph([
    { kind: 'file', id: 'src/App.tsx', source_path: 'src/App.tsx' },
    { kind: 'memory', id: 'memo-42', source_path: 'Notes/Ideas.md' },
    { kind: 'task', id: 'TASK-7' },
  ])

  it('matches id, kind, and source path without case sensitivity', () => {
    expect(searchGraphNodes(doc, 'app')).toEqual([0])
    expect(searchGraphNodes(doc, 'MEMO')).toEqual([1])
    expect(searchGraphNodes(doc, 'ideas.md')).toEqual([1])
    expect(searchGraphNodes(doc, 'TASK')).toEqual([2])
  })

  it('returns all indices for blank queries and none for missing terms', () => {
    expect(searchGraphNodes(doc, '  ')).toEqual([0, 1, 2])
    expect(searchGraphNodes(doc, 'absent')).toEqual([])
  })
})

describe('timeline helpers', () => {
  const doc = graph(
    [
      { kind: 'task', id: 'old', date: 100 },
      { kind: 'folder', id: 'undated', source_path: 'folder' },
      { kind: 'task', id: 'middle', date: 200 },
      { kind: 'task', id: 'new', date: 300 },
    ],
    [
      { from: 0, to: 2, kind: 'link' },
      { from: 2, to: 3, kind: 'link' },
      { from: 1, to: 2, kind: 'link' },
    ],
  )

  it('filters dated nodes inclusively and remaps retained edges', () => {
    expect(
      filterGraphByDateRange(doc, { from: '1970-01-01T00:03:00Z', to: '1970-01-01T00:05:00Z' }),
    ).toMatchObject({
      nodes: [{ id: 'middle' }, { id: 'new' }],
      edges: [{ from: 0, to: 1, kind: 'link' }],
    })
  })

  it('excludes undated nodes in an active range and keeps all dated nodes without bounds', () => {
    expect(filterGraphByDateRange(doc, {})).toMatchObject({
      nodes: [{ id: 'old' }, { id: 'middle' }, { id: 'new' }],
    })
  })

  it('returns ISO timeline bounds over dated nodes only', () => {
    expect(collectTimelineBounds(doc)).toEqual({
      min: '1970-01-01T00:01:40.000Z',
      max: '1970-01-01T00:05:00.000Z',
    })
    expect(collectTimelineBounds(graph([{ kind: 'folder', id: 'x', source_path: 'x' }]))).toBeNull()
    expect(collectTimelineBounds(graph([]))).toBeNull()
  })
})
