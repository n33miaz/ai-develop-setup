import { act, renderHook } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import type { ConnectionState, CoreClient, Unsubscribe } from './client'
import { useConnectionGeneration, useConnectionState } from './useConnectionState'

function createClient(initialState: ConnectionState, initialGeneration = 0) {
  let state = initialState
  let generation = initialGeneration
  const listeners = new Set<(state: ConnectionState) => void>()
  const unsubscribe = vi.fn((listener: (state: ConnectionState) => void) => {
    listeners.delete(listener)
  })
  const getState = vi.fn(() => state)
  const getGeneration = vi.fn(() => generation)
  const client = {
    getState,
    getGeneration,
    onStateChange: vi.fn((listener: (state: ConnectionState) => void): Unsubscribe => {
      listeners.add(listener)
      return () => {
        unsubscribe(listener)
      }
    }),
  } as unknown as CoreClient

  return {
    client,
    getState,
    getGeneration,
    emit(nextState: ConnectionState, nextGeneration = generation) {
      state = nextState
      generation = nextGeneration
      for (const listener of listeners) listener(state)
    },
    listenerCount: () => listeners.size,
    unsubscribe,
  }
}

describe('useConnectionState', () => {
  it('reads the initial state and re-renders for state changes', () => {
    const source = createClient('disconnected')
    const { result } = renderHook(() => useConnectionState(source.client))

    expect(result.current).toBe('disconnected')
    expect(source.getState).toHaveBeenCalled()

    for (const state of [
      'connecting',
      'connected',
      'link_unavailable',
      'proof_missing',
      'relaunch_required',
      'retry_exhausted',
      'disconnected',
    ] as const) {
      act(() => {
        source.emit(state)
      })
      expect(result.current).toBe(state)
    }
  })

  it('reads and updates the generation while state stays the same', () => {
    const source = createClient('connected', 4)
    const { result } = renderHook(() => useConnectionGeneration(source.client))

    expect(result.current).toBe(4)
    expect(source.getGeneration).toHaveBeenCalled()

    act(() => {
      source.emit('connected', 5)
    })

    expect(result.current).toBe(5)
  })

  it('unsubscribes from the previous client when the client changes', () => {
    const previous = createClient('connecting')
    const next = createClient('connected')
    const { result, rerender } = renderHook(
      ({ client }: { client: CoreClient }) => useConnectionState(client),
      { initialProps: { client: previous.client } },
    )

    expect(previous.listenerCount()).toBe(1)
    rerender({ client: next.client })

    expect(previous.listenerCount()).toBe(0)
    expect(previous.unsubscribe).toHaveBeenCalledOnce()
    expect(next.listenerCount()).toBe(1)
    expect(result.current).toBe('connected')
  })

  it('calls the unsubscribe function when unmounted', () => {
    const source = createClient('connected')
    const { unmount } = renderHook(() => useConnectionState(source.client))

    unmount()

    expect(source.unsubscribe).toHaveBeenCalledOnce()
    expect(source.listenerCount()).toBe(0)
  })
})
