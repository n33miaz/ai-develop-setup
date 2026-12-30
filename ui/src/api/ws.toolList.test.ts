import { afterEach, describe, expect, it, vi } from 'vitest'
import type { HarnessListError } from './client'
import { newCommand } from './command'
import { createWsCoreClient } from './ws'
import { FakeSocket, connected, token } from './ws.helpers'

describe('local WebSocket client', () => {
  it('lists the configured tools through harness.list', async () => {
    const { client, socket } = await connected()
    const listed = client.listHarnesses()
    expect(socket.sent[1]).toMatchObject({ method: 'harness.list', params: { _meta: {} } })
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      result: { harnesses: ['claude'], workdir_aliases: ['default'] },
    })
    await expect(listed).resolves.toEqual({ harnesses: ['claude'], workdir_aliases: ['default'] })
    await expect(client.send(newCommand('harness.list'))).rejects.toThrow('use listHarnesses')
  })
  it('rejects a refused harness.list without exposing the server message', async () => {
    const { client, socket } = await connected()
    const listed = client.listHarnesses()
    socket.receive({ jsonrpc: '2.0', id: socket.sent[1]?.id, error: { code: -1, message: token } })
    await expect(listed).rejects.toThrow('command rejected')
    expect(client.getState()).toBe('connected')
  })
  it('passes missing workdir aliases through the catalog response', async () => {
    const { client, socket } = await connected()
    const listed = client.listHarnesses()
    const result = {
      harnesses: ['claude'],
      workdir_aliases: ['online'],
      missing_workdir_aliases: ['offline'],
    }
    socket.receive({ jsonrpc: '2.0', id: socket.sent[1]?.id, result })
    await expect(listed).resolves.toEqual(result)
  })
  it('disconnects when a reply does not have the shape of its request', async () => {
    const list = await connected()
    const listed = list.client.listHarnesses()
    list.socket.answer(1)
    await expect(listed).rejects.toThrow('core disconnected')
    expect(list.client.getState()).toBe('link_unavailable')
    const other = await connected()
    const closing = other.client.send(newCommand('session.close', { session_id: 'session-a' }))
    other.socket.receive({
      jsonrpc: '2.0',
      id: other.socket.sent[1]?.id,
      result: { harnesses: [], workdir_aliases: [] },
    })
    await expect(closing).rejects.toThrow('core disconnected')
  })
  it.each([
    ['an extra field', { harnesses: ['claude'], workdir_aliases: ['default'], program: 'x' }],
    ['a POSIX path as alias', { harnesses: ['claude'], workdir_aliases: ['/srv/work'] }],
    ['a Windows path as alias', { harnesses: ['claude'], workdir_aliases: ['C:\\work'] }],
    [
      'a path as a missing alias',
      { harnesses: ['claude'], workdir_aliases: [], missing_workdir_aliases: ['/srv/work'] },
    ],
    ['a repeated tool', { harnesses: ['claude', 'claude'], workdir_aliases: [] }],
    ['no alias list', { harnesses: ['claude'] }],
  ])('drops the connection on a tool list with %s', async (_, result) => {
    const { client, socket } = await connected()
    const listed = client.listHarnesses()
    socket.receiveRaw({ jsonrpc: '2.0', id: socket.sent[1]?.id, result })
    await expect(listed).rejects.toThrow('core disconnected')
    expect(client.getState()).toBe('link_unavailable')
  })
  it('rejects the list when an older core does not know the method', async () => {
    const { client, socket } = await connected()
    const listed = client.listHarnesses()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32601, message: 'unknown method' },
    })
    await expect(listed).rejects.toThrow('command rejected')
    expect(client.getState()).toBe('connected')
  })
  it('gives up on a list the core never answers and ignores the late reply', async () => {
    const { client, socket } = await connected(20)
    const listed = client.listHarnesses()
    await expect(listed).rejects.toThrow('core timeout')
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      result: { harnesses: ['claude'], workdir_aliases: ['default'] },
    })
    expect(client.getState()).toBe('connected')
    const again = client.listHarnesses()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[2]?.id,
      result: { harnesses: [], workdir_aliases: [] },
    })
    await expect(again).resolves.toEqual({ harnesses: [], workdir_aliases: [] })
  })
})

describe('tool list deadline', () => {
  afterEach(() => {
    vi.useRealTimers()
  })
  it('tells a timeout apart from an older core that does not know the method', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const late = client.listHarnesses()
    const lateReason = late.catch((error: unknown) => (error as HarnessListError).reason)
    await vi.advanceTimersByTimeAsync(50)
    expect(await lateReason).toBe('timeout')
    const old = client.listHarnesses()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[2]?.id,
      error: { code: -32601, message: 'unknown method' },
    })
    await expect(old).rejects.toMatchObject({ reason: 'unsupported' })
    const refused = client.listHarnesses()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[3]?.id,
      error: { code: -32602, message: 'invalid command' },
    })
    await expect(refused).rejects.toMatchObject({ reason: 'refused' })
  })
  it('clears the deadline when the list arrives or the connection drops', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const listed = client.listHarnesses()
    expect(vi.getTimerCount()).toBe(1)
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      result: { harnesses: [], workdir_aliases: [] },
    })
    await listed
    expect(vi.getTimerCount()).toBe(0)
    const dropped = client.listHarnesses()
    socket.close()
    await expect(dropped).rejects.toThrow('core disconnected')
    expect(vi.getTimerCount()).toBe(0)
  })
  it('discards late replies to an expired list while other requests continue', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const late = client.listHarnesses()
    const settled = late.catch(() => undefined)
    await vi.advanceTimersByTimeAsync(50)
    await settled
    const closing = client.send(newCommand('session.close', { session_id: 'session-a' }))
    socket.receiveRaw({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      result: { harnesses: ['claude'], workdir_aliases: ['/srv/work'], program: 'x' },
    })
    expect(client.getState()).toBe('connected')
    socket.answer(2)
    await expect(closing).resolves.toMatchObject({ result: { accepted: true } })
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      result: { harnesses: ['claude'], workdir_aliases: ['default'] },
    })
    expect(client.getState()).toBe('connected')
  })
})

describe('expired tool list ids', () => {
  afterEach(() => {
    vi.useRealTimers()
  })
  it('forgets expired ids when the connection ends', async () => {
    vi.useFakeTimers()
    const sockets: FakeSocket[] = []
    const client = createWsCoreClient({
      url: 'ws://127.0.0.1:12345',
      token,
      listTimeoutMs: 50,
      socketFactory: () => {
        const socket = new FakeSocket()
        sockets.push(socket)
        return socket
      },
    })
    const open = async () => {
      const ready = client.connect()
      const socket = sockets[sockets.length - 1]
      if (!socket) throw new Error('missing socket')
      socket.dispatchEvent(new Event('open'))
      socket.answer(0)
      await ready
      return socket
    }
    const first = await open()
    const late = client.listHarnesses().catch(() => undefined)
    await vi.advanceTimersByTimeAsync(50)
    await late
    const expiredId = first.sent[1]?.id
    client.disconnect()
    const second = await open()
    second.receiveRaw({
      jsonrpc: '2.0',
      id: expiredId,
      result: { harnesses: ['claude'], workdir_aliases: ['/srv/work'] },
    })
    expect(client.getState()).toBe('link_unavailable')
  })
  it('keeps only the newest 32 expired ids', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const lists = Array.from({ length: 33 }, () => client.listHarnesses().catch(() => undefined))
    await vi.advanceTimersByTimeAsync(50)
    await Promise.all(lists)
    const malformed = (id: string | undefined) => ({
      jsonrpc: '2.0',
      id,
      result: { harnesses: ['claude'], workdir_aliases: ['/srv/work'] },
    })
    socket.receiveRaw(malformed(socket.sent[33]?.id))
    expect(client.getState()).toBe('connected')
    socket.receiveRaw(malformed(socket.sent[1]?.id))
    expect(client.getState()).toBe('link_unavailable')
  })
})
