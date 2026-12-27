import { afterEach, describe, expect, it, vi } from 'vitest'
import type { CoreClient } from './client'
import { newCommand, sendCommand } from './command'
import { INTERNAL_ERROR } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { queueApprovals } from './queueApprovals'
import { inboxApi } from './inbox'
import { usageApi } from './usage'
import { createWsCoreClient } from './ws'
import { FakeSocket, connected, setup, token } from './ws.helpers'

describe('deadline of reads and sign-in', () => {
  afterEach(() => {
    vi.useRealTimers()
  })
  const reads = [
    {
      method: 'harness.list',
      read: (client: CoreClient) => client.listHarnesses(),
      result: { harnesses: [], workdir_aliases: [] },
    },
    {
      method: 'queue.get',
      read: (client: CoreClient) => queueApprovals(client).get('queue-01'),
      result: {
        queue_id: 'queue-01',
        state: 'stopped',
        policy: null,
        tasks: [],
        more_tasks: false,
      },
    },
    {
      method: 'queue.configured',
      read: (client: CoreClient) => queueApprovals(client).configured(),
      result: { queue_id: 'queue-01' },
    },
    {
      method: 'approval.list',
      read: (client: CoreClient) => queueApprovals(client).list(),
      result: { approvals: [], more: false, unreadable: 0 },
    },
    {
      method: 'usage.get',
      read: (client: CoreClient) => usageApi(client).get(),
      result: { tools: [], budget: null },
    },
    {
      method: 'inbox.get',
      read: (client: CoreClient) => inboxApi(client).get(),
      result: { counts: null },
    },
  ]
  /** Vence o pedido sem travar o teste quando ele nunca termina. */
  async function outcome(request: Promise<unknown>) {
    let settled: unknown = 'pending'
    request.then(
      () => (settled = 'resolved'),
      (error: unknown) => (settled = error),
    )
    await vi.advanceTimersByTimeAsync(50)
    return settled
  }

  it.each(reads)('expires $method and drops its late answer', async ({ method, read, result }) => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const late = await outcome(read(client))
    expect(late).toBeInstanceOf(Error)
    expect(late).toMatchObject({ message: 'core timeout' })
    expect(vi.getTimerCount()).toBe(0)
    const expired = socket.sent[1]
    expect(expired?.method).toBe(method)
    const again = read(client)
    // Fora do contrato de propósito: a resposta vencida é descartada antes de qualquer conferência.
    socket.receiveRaw({ jsonrpc: '2.0', id: expired?.id, result: { unexpected: true } })
    expect(client.getState()).toBe('connected')
    socket.receive({ jsonrpc: '2.0', id: socket.sent[2]?.id, result })
    await again
    expect(client.getState()).toBe('connected')
  })
  it.each(reads)('leaves no timer after $method ends', async ({ read, result }) => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    expect(vi.getTimerCount()).toBe(0)
    const answered = read(client)
    expect(vi.getTimerCount()).toBe(1)
    socket.receive({ jsonrpc: '2.0', id: socket.sent[1]?.id, result })
    await answered
    expect(vi.getTimerCount()).toBe(0)
    const refused = read(client)
    expect(vi.getTimerCount()).toBe(1)
    const error = { code: INTERNAL_ERROR, message: 'refused' }
    socket.receive({ jsonrpc: '2.0', id: socket.sent[2]?.id, error })
    await expect(refused).rejects.toThrow('command rejected')
    expect(vi.getTimerCount()).toBe(0)
    const dropped = read(client)
    expect(vi.getTimerCount()).toBe(1)
    client.disconnect()
    await expect(dropped).rejects.toThrow('core disconnected')
    expect(vi.getTimerCount()).toBe(0)
  })
  it('ends a sign-in that is never answered and lets the next attempt connect', async () => {
    vi.useFakeTimers()
    const silent = new FakeSocket()
    const second = new FakeSocket()
    const sockets = [silent, second]
    const client = createWsCoreClient({
      url: 'ws://127.0.0.1:12345',
      token,
      answerTimeoutMs: 50,
      socketFactory: () => sockets.shift() ?? new FakeSocket(),
    })
    const attempt = client.connect()
    silent.dispatchEvent(new Event('open'))
    expect(client.getState()).toBe('connecting')
    expect(await outcome(attempt)).toMatchObject({ message: 'core disconnected' })
    expect(client.getState()).toBe('link_unavailable')
    expect(vi.getTimerCount()).toBe(0)
    const retry = client.connect()
    second.dispatchEvent(new Event('open'))
    silent.answer(0)
    expect(client.getState()).toBe('connecting')
    second.answer(0)
    await retry
    expect(client.getState()).toBe('connected')
    expect(vi.getTimerCount()).toBe(0)
  })
  it.each(['refused', 'disconnected'])('leaves no timer after a sign-in is %s', async (end) => {
    vi.useFakeTimers()
    const { client, socket } = setup(50)
    const attempt = client.connect()
    socket.dispatchEvent(new Event('open'))
    expect(vi.getTimerCount()).toBe(1)
    if (end === 'disconnected') client.disconnect()
    else {
      const error = { code: INTERNAL_ERROR, message: 'refused' }
      socket.receive({ jsonrpc: '2.0', id: socket.sent[0]?.id, error })
    }
    await expect(attempt).rejects.toThrow('core disconnected')
    expect(vi.getTimerCount()).toBe(0)
  })
  it('prefers the shared option and falls back to the list one', async () => {
    vi.useFakeTimers()
    const socket = new FakeSocket()
    const client = createWsCoreClient({
      url: 'ws://127.0.0.1:12345',
      token,
      listTimeoutMs: 100000,
      answerTimeoutMs: 50,
      socketFactory: () => socket,
    })
    const ready = client.connect()
    socket.dispatchEvent(new Event('open'))
    socket.answer(0)
    await ready
    expect(await outcome(usageApi(client).get())).toMatchObject({ message: 'core timeout' })
  })
  it('takes the answer of an id sent again after its deadline', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const command = newCommand('usage.get')
    expect(await outcome(client.send(command))).toMatchObject({ message: 'core timeout' })
    const again = outcome(client.send(command))
    const result = { tools: [], budget: null }
    socket.receive({ jsonrpc: '2.0', id: command.id, result })
    expect(await again).toBe('resolved')
    expect(vi.getTimerCount()).toBe(0)
  })
  it('expires a read whose object changes after it is sent', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const command = newCommand('usage.get')
    const { id } = command
    const read = outcome(client.send(command))
    command.id = newCommand('usage.get').id
    expect(await read).toMatchObject({ message: 'core timeout' })
    // Fora do contrato de propósito: só o id do envio, já vencido, faz a resposta ser descartada.
    socket.receiveRaw({ jsonrpc: '2.0', id, result: { unexpected: true } })
    expect(client.getState()).toBe('connected')
  })
  it('takes the answer of a read whose object changes after it is sent', async () => {
    const { client, socket } = await connected()
    const command = newCommand('usage.get')
    const { id } = command
    const read = sendCommand(client, command)
    command.id = newCommand('usage.get').id
    const result = { tools: [], budget: null }
    socket.receive({ jsonrpc: '2.0', id, result })
    await expect(read).resolves.toMatchObject({ id, result })
  })
  it.each([2147483648, Infinity])('holds a deadline of %s to the timer limit', async (limit) => {
    vi.useFakeTimers()
    const { client } = await connected(limit)
    const read = client.send(newCommand('usage.get'))
    expect(await outcome(read)).toBe('pending')
    await vi.advanceTimersByTimeAsync(2147483647 - 50 - 1)
    expect(vi.getTimerCount()).toBe(1)
    await vi.advanceTimersByTimeAsync(1)
    await expect(read).rejects.toThrow('core timeout')
  })
  it('keeps waiting for a command that changes something', async () => {
    vi.useFakeTimers()
    const { client, socket } = await connected(50)
    const stop = queueApprovals(client).stop('queue-01')
    const write = client.send(
      newCommand('session.write', { session_id: 'session-a', data: 'YQ==' }),
    )
    expect(vi.getTimerCount()).toBe(0)
    expect(await outcome(Promise.race([stop, write]))).toBe('pending')
    socket.answer(1)
    socket.answer(2)
    await expect(stop).resolves.toMatchObject({ result: { accepted: true } })
    await expect(write).resolves.toMatchObject({ result: { accepted: true } })
  })
})
