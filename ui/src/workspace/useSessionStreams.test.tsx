import { act, renderHook } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import {
  createFakeCoreClient,
  SESSION_CLOSE_PENDING,
  useConnectionGeneration,
  useConnectionState,
  type FakeCoreClient,
} from '../api'
import { SUBSCRIPTION_REPLAY_UNAVAILABLE } from '../api/client'
import { CATALOG, created, exited, trackSubscriptions } from '../App.live/helpers'
import { useSessionStreams, type OpeningSession } from './useSessionStreams'

async function follow(client: FakeCoreClient, streams: readonly string[] = []) {
  const onFinish = vi.fn()
  await client.connect()
  const view = renderHook(() =>
    useSessionStreams({
      client,
      live: true,
      connection: useConnectionState(client),
      generation: useConnectionGeneration(client),
      streams,
      onFinish,
    }),
  )
  const shown = () =>
    view.result.current.sessions.map((session) => ({
      id: session.id,
      status: session.status,
      closable: view.result.current.isClosable(session),
    }))
  const startOpening = (id: string) => {
    let opening!: OpeningSession
    act(() => {
      opening = view.result.current.startOpening(id)
    })
    return opening
  }
  const reconnect = () =>
    act(async () => {
      client.disconnect()
      await client.connect()
    })
  return { ...view, onFinish, shown, startOpening, reconnect }
}

describe('session streams', () => {
  it('lists the sessions of the configured streams until they end', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { result, shown, onFinish } = await follow(client, ['session/a', 'session/b'])
    act(() => {
      created(client, 'a', 'A')
      created(client, 'b', 'B')
    })
    expect(shown().map(({ id }) => id)).toEqual(['a', 'b'])
    act(() => {
      exited(client, 'a')
    })
    expect(shown().map(({ id }) => id)).toEqual(['b'])
    expect(onFinish.mock.calls).toEqual([['a', true]])
    expect(result.current.isFinished('a')).toBe(true)
    expect(result.current.isFinished('b')).toBe(false)
  })

  it('offers to close a session whose close is pending', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    const { result, shown, onFinish } = await follow(client, ['session/a'])
    act(() => {
      created(client, 'a', 'A')
      ends[0]?.end(SESSION_CLOSE_PENDING)
    })
    expect(shown()).toEqual([{ id: 'a', status: 'closing', closable: true }])
    act(() => {
      result.current.finish('a')
    })
    expect(shown()).toEqual([])
    expect(onFinish.mock.calls).toEqual([['a', false]])
  })

  it('offers to close a failed setup only after a reconnection', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { shown, startOpening, reconnect } = await follow(client)
    const opening = startOpening('a')
    expect(opening.isCurrent()).toBe(true)
    act(() => {
      opening.failSetup()
    })
    expect(shown()).toEqual([{ id: 'a', status: 'setupFailed', closable: false }])
    await reconnect()
    expect(shown()).toEqual([{ id: 'a', status: 'setupFailed', closable: true }])
  })

  it('keeps an opened session closable when its renewed subscription is refused', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    const { shown, startOpening, reconnect } = await follow(client)
    const opening = startOpening('a')
    opening.confirm()
    act(() => {
      created(client, 'a', 'A')
    })
    await reconnect()
    act(() => {
      ends.at(-1)?.end(SUBSCRIPTION_REPLAY_UNAVAILABLE)
    })
    expect(shown()).toEqual([{ id: 'a', status: 'ended', closable: true }])
    expect(opening.isCurrent()).toBe(false)
  })

  it('does not follow a released opening after a reconnection', async () => {
    const client = createFakeCoreClient(CATALOG)
    const subscribe = vi.spyOn(client, 'subscribe')
    const { startOpening, reconnect } = await follow(client)
    const opening = startOpening('a')
    opening.release()
    expect(opening.isCurrent()).toBe(false)
    await reconnect()
    expect(subscribe).toHaveBeenCalledTimes(1)
  })

  it('forgets an opening whose subscription throws', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { result, reconnect } = await follow(client)
    const subscribe = vi.spyOn(client, 'subscribe').mockImplementationOnce(() => {
      throw new Error('subscribe failed')
    })
    expect(() => result.current.startOpening('a')).toThrow('subscribe failed')
    await reconnect()
    expect(subscribe).toHaveBeenCalledTimes(1)
  })
})
