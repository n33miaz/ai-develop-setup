import type { RecordGraphV1 } from '../../../contracts/generated/ts/record.graph.v1'
import { collectTimelineBounds, filterGraphByDateRange } from './query'

const SECONDS_PER_DAY = 86_400

export interface ReplayOptions {
  /** Timeline seconds covered by one elapsed second. */
  speed?: number
  /** Timeline seconds moved by one step. */
  stepSize?: number
  /** Whether playing at the end starts over instead of doing nothing. */
  restartAtEnd?: boolean
}

export interface ReplayState {
  /** Unix seconds; null when no node is dated. */
  bounds: { start: number; end: number } | null
  cursor: number
  playing: boolean
  speed: number
  stepSize: number
  restartAtEnd: boolean
}

function positiveOr(value: number | undefined, fallback: number): number {
  return value !== undefined && Number.isFinite(value) && value > 0 ? value : fallback
}

export function createReplay(doc: RecordGraphV1, options: ReplayOptions = {}): ReplayState {
  const range = collectTimelineBounds(doc)
  const bounds = range && {
    start: Date.parse(range.min) / 1000,
    end: Date.parse(range.max) / 1000,
  }
  return {
    bounds,
    cursor: bounds?.start ?? 0,
    playing: false,
    speed: positiveOr(options.speed, SECONDS_PER_DAY),
    stepSize: positiveOr(options.stepSize, SECONDS_PER_DAY),
    restartAtEnd: options.restartAtEnd ?? true,
  }
}

export function seekReplay(state: ReplayState, cursor: number): ReplayState {
  if (!state.bounds || Number.isNaN(cursor)) return state
  const { start, end } = state.bounds
  const clamped = Math.min(end, Math.max(start, cursor))
  return { ...state, cursor: clamped, playing: state.playing && clamped < end }
}

export function playReplay(state: ReplayState): ReplayState {
  if (!state.bounds) return state
  const { start, end } = state.bounds
  if (state.cursor < end) return { ...state, playing: true }
  if (!state.restartAtEnd || start === end) return state
  return { ...state, cursor: start, playing: true }
}

export function pauseReplay(state: ReplayState): ReplayState {
  return { ...state, playing: false }
}

/** A negative count steps backwards. */
export function stepReplay(state: ReplayState, count = 1): ReplayState {
  return seekReplay(state, state.cursor + count * state.stepSize)
}

export function advanceReplay(state: ReplayState, elapsedMs: number): ReplayState {
  if (!state.playing || !(elapsedMs > 0)) return state
  return seekReplay(state, state.cursor + (elapsedMs / 1000) * state.speed)
}

/** A graph with no dated node has no timeline, so it is shown whole. */
export function visibleReplayGraph(doc: RecordGraphV1, state: ReplayState): RecordGraphV1 {
  if (!state.bounds) return doc
  return filterGraphByDateRange(doc, { to: new Date(state.cursor * 1000).toISOString() })
}
