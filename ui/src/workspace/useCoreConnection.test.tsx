import { act, renderHook } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { createFakeCoreClient, HarnessListError, type HarnessCatalog } from '../api'
import { CATALOG, deferred, quietReconnect } from '../App.live/helpers'
import { useCoreConnection } from './useCoreConnection'

describe('core connection', () => {
  it('connects while live, lists the tools and disconnects on leaving', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { result, unmount } = renderHook(() => useCoreConnection(client, true))
    expect(result.current.catalog).toBeNull()
    await act(async () => {
      await Promise.resolve()
    })
    expect(result.current).toEqual({ connection: 'connected', generation: 1, catalog: CATALOG })
    unmount()
    expect(client.getState()).toBe('disconnected')
  })

  it('stays offline when it is not live', () => {
    const client = createFakeCoreClient(CATALOG)
    const connect = vi.spyOn(client, 'connect')
    const { result } = renderHook(() => useCoreConnection(client, false))
    expect(connect).not.toHaveBeenCalled()
    expect(result.current).toEqual({ connection: 'disconnected', generation: 0, catalog: null })
  })

  it.each([
    [new HarnessListError('timeout'), 'timeout'],
    [new Error('refused'), 'refused'],
  ])('reports why the list failed: %s', async (error, reason) => {
    const client = createFakeCoreClient(CATALOG)
    vi.spyOn(client, 'listHarnesses').mockRejectedValue(error)
    const { result } = renderHook(() => useCoreConnection(client, true))
    await act(async () => {
      await Promise.resolve()
    })
    expect(result.current.catalog).toBe(reason)
  })

  it('drops the list of an earlier connection until the current one answers', async () => {
    const { client, reconnect } = quietReconnect()
    const second = deferred<HarnessCatalog>()
    vi.spyOn(client, 'listHarnesses')
      .mockResolvedValueOnce(CATALOG)
      .mockReturnValueOnce(second.promise)
    const { result } = renderHook(() => useCoreConnection(client, true))
    await act(async () => {
      await Promise.resolve()
    })
    expect(result.current.catalog).toEqual(CATALOG)
    await act(() => reconnect())
    expect(result.current).toMatchObject({ generation: 2, catalog: null })
    const renewed = { ...CATALOG, harnesses: ['codex'] }
    await act(async () => {
      second.resolve(renewed)
      await second.promise
    })
    expect(result.current.catalog).toEqual(renewed)
  })
})
