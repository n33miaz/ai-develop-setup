import { describe, expect, it } from 'vitest'
import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'
import {
  advanceReplay,
  createReplay,
  pauseReplay,
  playReplay,
  seekReplay,
  stepReplay,
  visibleReplayGraph,
} from './replay'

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

const doc = graph(
  [
    { kind: 'task', id: 'late', date: 300 },
    { kind: 'task', id: 'undated' },
    { kind: 'task', id: 'early', date: 100 },
    { kind: 'task', id: 'middle', date: 200 },
  ],
  [
    { from: 2, to: 3, kind: 'link' },
    { from: 3, to: 0, kind: 'link' },
    { from: 2, to: 1, kind: 'link' },
  ],
)

const options = { speed: 50, stepSize: 100 }

function visibleIds(cursor: number): string[] {
  const state = seekReplay(createReplay(doc), cursor)
  return visibleReplayGraph(doc, state).nodes.map((node) => node.id)
}

describe('createReplay', () => {
  it('starts paused at the first bound with default speed and step', () => {
    expect(createReplay(doc)).toEqual({
      bounds: { start: 100, end: 300 },
      cursor: 100,
      playing: false,
      speed: 86_400,
      stepSize: 86_400,
      restartAtEnd: true,
    })
  })

  it('replaces unusable speed and step size with the defaults', () => {
    for (const value of [0, -1, Number.NaN, Number.POSITIVE_INFINITY]) {
      const state = createReplay(doc, { speed: value, stepSize: value })
      expect([state.speed, state.stepSize]).toEqual([86_400, 86_400])
    }
  })
})

describe('playback', () => {
  it('plays and pauses', () => {
    const playing = playReplay(createReplay(doc, options))
    expect(playing.playing).toBe(true)
    expect(pauseReplay(playing).playing).toBe(false)
  })

  it('advances by elapsed time and speed only while playing', () => {
    const paused = createReplay(doc, options)
    expect(advanceReplay(paused, 1000)).toBe(paused)
    expect(advanceReplay(playReplay(paused), 1000).cursor).toBe(150)
  })

  it('accumulates short frames', () => {
    let state = playReplay(createReplay(doc, { speed: 1 }))
    for (let frame = 0; frame < 8; frame += 1) state = advanceReplay(state, 250)
    expect(state.cursor).toBe(102)
  })

  it('ignores elapsed durations that are not positive', () => {
    const state = playReplay(createReplay(doc, options))
    for (const elapsed of [0, -100, Number.NaN]) expect(advanceReplay(state, elapsed)).toBe(state)
  })

  it('stops at the end', () => {
    const state = advanceReplay(playReplay(createReplay(doc, options)), 60_000)
    expect(state).toMatchObject({ cursor: 300, playing: false })
  })

  it('starts over when played at the end, unless disabled', () => {
    const restarted = playReplay(seekReplay(createReplay(doc), 300))
    expect(restarted).toMatchObject({ cursor: 100, playing: true })

    const ended = seekReplay(createReplay(doc, { restartAtEnd: false }), 300)
    expect(playReplay(ended)).toBe(ended)
  })
})

describe('seek and step', () => {
  it('clamps seeking to the bounds and ignores NaN', () => {
    const state = createReplay(doc)
    expect(seekReplay(state, -50).cursor).toBe(100)
    expect(seekReplay(state, 9000).cursor).toBe(300)
    expect(seekReplay(state, Number.NaN)).toBe(state)
  })

  it('keeps playing after a seek short of the end', () => {
    const playing = playReplay(createReplay(doc))
    expect(seekReplay(playing, 200).playing).toBe(true)
    expect(seekReplay(playing, 300).playing).toBe(false)
  })

  it('steps forwards and backwards within the bounds', () => {
    const state = createReplay(doc, options)
    expect(stepReplay(state).cursor).toBe(200)
    expect(stepReplay(state, 5).cursor).toBe(300)
    expect(stepReplay(stepReplay(state), -1).cursor).toBe(100)
    expect(stepReplay(state, -1).cursor).toBe(100)
  })
})

describe('visibleReplayGraph', () => {
  it('grows with the cursor, without undated nodes', () => {
    expect(visibleIds(100)).toEqual(['early'])
    expect(visibleIds(199.9)).toEqual(['early'])
    expect(visibleIds(200)).toEqual(['early', 'middle'])
    expect(visibleIds(300)).toEqual(['late', 'early', 'middle'])
  })

  it('keeps only edges between visible nodes', () => {
    const state = seekReplay(createReplay(doc), 200)
    expect(visibleReplayGraph(doc, state).edges).toEqual([{ from: 0, to: 1, kind: 'link' }])
  })

  it.each([
    ['empty', graph([])],
    ['undated', graph([{ kind: 'task', id: 'a' }])],
  ])('leaves an %s graph whole and without playback', (_, still) => {
    const state = createReplay(still)
    expect(state).toMatchObject({ bounds: null, cursor: 0, playing: false })
    expect(playReplay(state)).toBe(state)
    expect(stepReplay(state)).toBe(state)
    expect(seekReplay(state, 100)).toBe(state)
    expect(visibleReplayGraph(still, state)).toBe(still)
  })

  it('does not start over on a single-instant timeline', () => {
    const single = graph([{ kind: 'task', id: 'a', date: 100 }])
    const state = createReplay(single)
    expect(playReplay(state)).toBe(state)
    expect(visibleReplayGraph(single, state).nodes).toHaveLength(1)
  })
})
