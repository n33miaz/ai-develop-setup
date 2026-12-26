import Ajv2020, { type AnySchema } from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { CoreClient, HarnessListError } from './client'
import { newCommand, sendCommand } from './command'
import { createFakeCoreClient } from './fake'
import type { CommandRequestV1 } from './contracts'
import {
  CAPACITY_EXCEEDED,
  HARNESS_NOT_CONFIGURED,
  INTERNAL_ERROR,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { queueApprovals } from './queueApprovals'
import { inboxApi } from './inbox'
import { usageApi } from './usage'
import { LOCAL_METHODS } from './wire'
import { createWsCoreClient } from './ws'

const schemas = import.meta.glob<AnySchema>('../../../contracts/schemas/*.schema.json', {
  eager: true,
  import: 'default',
})
const ajv = new Ajv2020({ strict: true, strictRequired: false, allowUnionTypes: true })
addFormats(ajv)
for (const schema of Object.values(schemas)) ajv.addSchema(schema)
function valid(urn: string, message: unknown) {
  const validate = ajv.getSchema(urn)
  if (!validate) throw new Error('missing schema')
  expect(validate(message), JSON.stringify(validate.errors)).toBe(true)
}

class FakeSocket extends EventTarget {
  sent: CommandRequestV1[] = []
  send(text: string) {
    const command = JSON.parse(text) as CommandRequestV1
    valid(`urn:ads:command:${command.method}:1`, command)
    this.sent.push(command)
  }
  close() {
    this.dispatchEvent(new Event('close'))
  }
  receive(message: unknown) {
    valid('urn:ads:contract:local-api.server-message:14', message)
    this.receiveRaw(message)
  }
  /** Entrega sem conferir: simula um núcleo que manda o que o contrato não aceita. */
  receiveRaw(message: unknown) {
    this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(message) }))
  }
  answer(index: number) {
    this.receive({
      jsonrpc: '2.0',
      id: this.sent[index]?.id,
      result: { accepted: true, replayed: false },
    })
  }
}
const token = 'a'.repeat(43)
const policy = {
  attempt_limit: 2,
  admission_limit: 1000,
  window_seconds: 3600,
  window_admissions: 10,
  manual_window_admissions: 10,
  bug_rule_window_admissions: 3,
  clock_skew_seconds: 5,
  clock_rewind_seconds: 300,
  host_confirm_seconds: 60,
}
function setup(listTimeoutMs?: number) {
  const socket = new FakeSocket()
  const urls: string[] = []
  const client = createWsCoreClient({
    url: 'ws://127.0.0.1:12345',
    token,
    ...(listTimeoutMs === undefined ? {} : { listTimeoutMs }),
    socketFactory: (url) => {
      urls.push(url)
      return socket
    },
  })
  return { socket, client, urls }
}
async function connected(listTimeoutMs?: number) {
  const context = setup(listTimeoutMs)
  const ready = context.client.connect()
  context.socket.dispatchEvent(new Event('open'))
  context.socket.answer(0)
  await ready
  return context
}
function event(seq: number, stream = 'session/session-a') {
  const fake = createFakeCoreClient()
  return {
    ...fake.emit({
      data_class: 'private',
      type: 'urn:ads:event:session.output:1',
      stream,
      data: {
        session_id: stream.split('/')[1],
        offset: 0,
        length: 1,
        payload: 'YQ==',
        encoding: 'base64',
      },
    }),
    seq,
  }
}

describe('local WebSocket client', () => {
  it('reads usage, quota and budget', async () => {
    const { client, socket } = await connected()
    const api = usageApi(client)
    const result = {
      tools: [
        {
          harness: 'claude',
          profiles: [
            {
              account_alias: 'acct-01',
              logged_in: true,
              quota: { five_hour_pct: 4, weekly_pct: null },
            },
          ],
        },
      ],
      budget: null,
    }
    const usage = api.get()
    expect(socket.sent.at(-1)).toMatchObject({ method: 'usage.get', params: {} })
    socket.receive({ jsonrpc: '2.0', id: socket.sent.at(-1)?.id, result })
    await expect(usage).resolves.toEqual(result)
  })

  it('sends the queue and approval commands and validates their replies', async () => {
    const { client, socket } = await connected()
    const api = queueApprovals(client)
    const queue = api.get('queue-01')
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent.at(-1)?.id,
      result: { queue_id: 'queue-01', state: 'stopped', policy, tasks: [], more_tasks: false },
    })
    await expect(queue).resolves.toEqual({
      queue_id: 'queue-01',
      state: 'stopped',
      policy,
      tasks: [],
      more_tasks: false,
    })

    const configured = api.configured()
    expect(socket.sent.at(-1)).toMatchObject({ method: 'queue.configured', params: {} })
    socket.receive({ jsonrpc: '2.0', id: socket.sent.at(-1)?.id, result: { queue_id: 'queue-01' } })
    await expect(configured).resolves.toBe('queue-01')

    for (const action of ['create', 'start', 'stop'] as const) {
      const result = api[action]('queue-01')
      expect(socket.sent.at(-1)).toMatchObject({
        method: 'queue.' + action,
        params: { queue_id: 'queue-01' },
      })
      socket.answer(socket.sent.length - 1)
      await expect(result).resolves.toMatchObject({ result: { accepted: true } })
    }

    const task = {
      queue_id: 'queue-01',
      title: 'Fix the flaky parser test',
      workspace_alias: 'docs',
      tool: 'example-tool',
    }
    const added = api.add(task)
    expect(socket.sent.at(-1)).toMatchObject({
      method: 'queue.add',
      params: { ...task, _meta: { origin: 'local' } },
    })
    socket.answer(socket.sent.length - 1)
    await expect(added).resolves.toMatchObject({ result: { accepted: true } })
    const sent = socket.sent.length
    await expect(api.add({ ...task, workspace_alias: 'C:/work/docs' })).rejects.toThrow(
      'invalid local command',
    )
    expect(socket.sent).toHaveLength(sent)
    expect(api.unconfirmedAdd()).toBeUndefined()

    const list = api.list()
    expect(socket.sent.at(-1)?.method).toBe('approval.list')
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent.at(-1)?.id,
      result: { approvals: [], more: true, unreadable: 2 },
    })
    await expect(list).resolves.toEqual({ approvals: [], more: true, unreadable: 2 })

    const params = {
      action_id: 'action-01',
      approval_id: 'approval-01',
      plan_hash: 'sha256:' + 'a'.repeat(64),
      decision: 'deny',
    } as const
    const answer = api.answer(params)
    expect(socket.sent.at(-1)).toMatchObject({ method: 'approval.answer', params })
    socket.answer(socket.sent.length - 1)
    await expect(answer).resolves.toMatchObject({ result: { accepted: true } })

    const refused = api.start('queue-01')
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent.at(-1)?.id,
      error: { code: HARNESS_NOT_CONFIGURED, message: 'unconfigured' },
    })
    await expect(refused).rejects.toMatchObject({ code: HARNESS_NOT_CONFIGURED })
    expect(client.getState()).toBe('connected')
  })

  it('reuses the key of an unconfirmed task until the core accepts it', async () => {
    const { client, socket } = await connected()
    const api = queueApprovals(client)
    const task = { queue_id: 'queue-01', title: 'Fix it', workspace_alias: 'docs', tool: 'codex' }
    const keys = () => socket.sent.slice(1).map(({ params }) => params._meta.idempotency_key)
    const refuse = async (code: number) => {
      const result = api.add(task)
      const id = socket.sent.at(-1)?.id
      socket.receive({ jsonrpc: '2.0', id, error: { code, message: 'refused' } })
      await expect(result).rejects.toMatchObject({ code })
    }
    const accept = async (params: typeof task) => {
      const result = api.add(params)
      socket.answer(socket.sent.length - 1)
      await result
    }
    await refuse(CAPACITY_EXCEEDED)
    expect(api.unconfirmedAdd()).toBeUndefined()
    await refuse(INTERNAL_ERROR)
    expect(api.unconfirmedAdd()).toEqual(task)
    // A later refusal says nothing about the attempt that got no confirmation.
    await refuse(CAPACITY_EXCEEDED)
    expect(api.unconfirmedAdd()).toEqual(task)
    await accept({ ...task, title: 'Another task' })
    expect(api.unconfirmedAdd()).toEqual(task)
    await accept(task)
    expect(api.unconfirmedAdd()).toBeUndefined()
    await accept(task)
    const [first, lost, retried, other, accepted, repeated] = keys()
    expect(retried).toBe(lost)
    expect(accepted).toBe(lost)
    expect(new Set([first, lost, other, repeated]).size).toBe(4)
  })

  it('accepts the oldest retained event when replay starts from zero', async () => {
    const { client, socket } = await connected()
    const seen: number[] = []
    client.subscribe('session/session-a', 0, (event) => seen.push(event.seq))
    socket.answer(1)
    socket.receive(event(7))
    socket.receive(event(8))
    expect(seen).toEqual([7, 8])
    expect(client.getState()).toBe('connected')
  })
  it('validates every supported session command before sending it', async () => {
    const { client, socket } = await connected()
    const commands = [
      newCommand('session.open', {
        session_id: 'session-a',
        harness: 'harness-a',
        workdir_alias: 'workspace-a',
        cols: 80,
        rows: 24,
      }),
      newCommand('session.write', { session_id: 'session-a', data: 'YQ==' }),
    ]
    for (const command of commands) {
      const response = client.send(command)
      socket.answer(socket.sent.length - 1)
      expect((await response).id).toBe(command.id)
    }
    await expect(
      client.send(newCommand('session.write', { session_id: 'session-a' })),
    ).rejects.toThrow('invalid local command')
    await expect(client.send(newCommand('fs.delete', {}))).rejects.toThrow('invalid local command')
  })
  it('drops the link when an organize reply answers another method', async () => {
    const { client, socket } = await connected()
    const write = client.send(
      newCommand('session.write', { session_id: 'session-a', data: 'YQ==' }),
    )
    const id = socket.sent.at(-1)?.id
    socket.receive({
      jsonrpc: '2.0',
      id,
      result: { moved: [], failed: null, not_attempted: [] },
    })
    await expect(write).rejects.toBeDefined()
    expect(client.getState()).toBe('link_unavailable')
  })
  it('rejects malformed server messages without exposing their contents', async () => {
    const { client, socket } = await connected()
    const rejected = expect(
      client.send(newCommand('session.close', { session_id: 'session-a' })),
    ).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ token }) }))
    await rejected
    expect(client.getState()).toBe('link_unavailable')
  })
  it('disconnects on an invalid session payload even when its envelope is valid', async () => {
    const { client, socket } = await connected()
    const invalid = { ...event(1), data: { payload: token } }
    socket.receive(invalid)
    expect(client.getState()).toBe('link_unavailable')
  })
  it('does not deliver an event across a sequence gap', async () => {
    const { client, socket } = await connected()
    const seen: number[] = []
    client.subscribe('session/session-a', 0, (event) => seen.push(event.seq))
    socket.answer(1)
    socket.receive(event(1))
    socket.receive(event(3))
    expect(seen).toEqual([1])
    expect(client.getState()).toBe('link_unavailable')
  })
  it('ignores an old socket after a new connection starts', async () => {
    const first = new FakeSocket()
    const second = new FakeSocket()
    let attempts = 0
    const client = createWsCoreClient({
      url: 'ws://localhost:12345',
      token,
      socketFactory: () => (attempts++ === 0 ? first : second),
    })
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    client.disconnect()
    const ready = client.connect()
    await rejected
    expect(client.connect()).toBe(ready)
    first.dispatchEvent(new Event('open'))
    expect(first.sent).toHaveLength(0)
    second.dispatchEvent(new Event('open'))
    second.answer(0)
    await ready
    first.close()
    expect(client.getState()).toBe('connected')
  })
  it('authenticates before connecting or sending another command', async () => {
    const { client, socket, urls } = setup()
    const ready = client.connect()
    expect(client.connect()).toBe(ready)
    expect(client.getState()).toBe('connecting')
    await expect(
      client.send(newCommand('session.close', { session_id: 'session-a' })),
    ).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new Event('open'))
    expect(socket.sent).toHaveLength(1)
    expect(socket.sent[0]).toMatchObject({ method: 'auth.hello', params: { token } })
    expect(urls).toEqual(['ws://127.0.0.1:12345/'])
    socket.answer(0)
    await ready
    expect(client.getState()).toBe('connected')
  })
  it('matches responses by id even when replies arrive in reverse order', async () => {
    const { client, socket } = await connected()
    const first = newCommand('session.close', { session_id: 'session-a' })
    const second = newCommand('session.resize', { session_id: 'session-a', cols: 80, rows: 24 })
    const a = client.send(first)
    const b = client.send(second)
    socket.answer(2)
    socket.answer(1)
    expect((await a).id).toBe(first.id)
    expect((await b).id).toBe(second.id)
  })
  it('subscribes from a cursor and delivers only the matching stream in sequence', async () => {
    const { client, socket } = await connected()
    const seen: number[] = []
    const stop = client.subscribe('session/session-a', 2, (event) => seen.push(event.seq))
    expect(socket.sent[1]).toMatchObject({
      method: 'events.subscribe',
      params: { stream: 'session/session-a', after_seq: 2 },
    })
    socket.answer(1)
    socket.receive(event(3, 'session/session-b'))
    socket.receive(event(2))
    socket.receive(event(3))
    socket.receive(event(3))
    socket.receive(event(4))
    stop()
    socket.receive(event(5))
    expect(seen).toEqual([3, 4])
  })
  it('ends only the subscription answered later with -32004 and keeps the connection', async () => {
    const { client, socket } = await connected()
    const seen: string[] = []
    const ended: number[] = []
    client.subscribe(
      'session/session-a',
      0,
      (event) => seen.push(event.stream),
      (code) => ended.push(code),
    )
    client.subscribe('session/session-b', 0, (event) => seen.push(event.stream))
    socket.answer(1)
    socket.answer(2)
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32004, message: 'replay unavailable' },
    })
    socket.receive(event(1))
    socket.receive(event(1, 'session/session-b'))
    expect(ended).toEqual([-32004])
    expect(seen).toEqual(['session/session-b'])
    expect(client.getState()).toBe('connected')
  })
  it('reports a pending close on subscribe without disconnecting', async () => {
    const { client, socket } = await connected()
    const ended: number[] = []
    client.subscribe(
      'session/session-a',
      0,
      () => undefined,
      (code) => ended.push(code),
    )
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32013, message: 'session close pending' },
    })
    await Promise.resolve()
    expect(ended).toEqual([-32013])
    expect(client.getState()).toBe('connected')
  })
  it('ignores the end of a subscription already cancelled', async () => {
    const { client, socket } = await connected()
    const ended: number[] = []
    const stop = client.subscribe(
      'session/session-a',
      0,
      () => undefined,
      (code) => ended.push(code),
    )
    socket.answer(1)
    stop()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32004, message: 'replay unavailable' },
    })
    expect(ended).toEqual([])
    expect(client.getState()).toBe('connected')
  })
  it('ignores a late refusal of a subscription cancelled before its answer', async () => {
    const { client, socket } = await connected()
    const seen: string[] = []
    const stop = client.subscribe('session/session-a', 0, (event) => seen.push(event.stream))
    client.subscribe('session/session-b', 0, (event) => seen.push(event.stream))
    stop()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32602, message: 'invalid command' },
    })
    await Promise.resolve()
    socket.answer(2)
    socket.receive(event(1, 'session/session-b'))
    expect(client.getState()).toBe('connected')
    expect(seen).toEqual(['session/session-b'])
  })
  it('disconnects on an unexpected error after a subscription was accepted', async () => {
    const { client, socket } = await connected()
    client.subscribe('session/session-a', 0, () => undefined)
    socket.answer(1)
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32603, message: 'service unavailable' },
    })
    expect(client.getState()).toBe('link_unavailable')
  })
  it('still disconnects when a subscription is refused for another reason', async () => {
    const { client, socket } = await connected()
    client.subscribe('session/session-a', 0, () => undefined)
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32602, message: 'invalid command' },
    })
    await Promise.resolve()
    expect(client.getState()).toBe('link_unavailable')
  })
  it('rejects pending requests and announces disconnection on transport failure', async () => {
    const { client, socket } = await connected()
    const states: string[] = []
    client.onStateChange((state) => states.push(state))
    const pending = client.send(
      newCommand('session.write', { session_id: 'session-a', data: 'YQ==' }),
    )
    const rejected = expect(pending).rejects.toThrow('core disconnected')
    socket.close()
    await rejected
    expect(client.getState()).toBe('link_unavailable')
    expect(states).toEqual(['link_unavailable'])
  })
  it('settles a connection cancelled before the socket opens', async () => {
    const { client } = setup()
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    client.disconnect()
    await rejected
    expect(client.getState()).toBe('disconnected')
  })
  it('does not expose server authentication errors', async () => {
    const { client, socket } = setup()
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new Event('open'))
    socket.receive({ jsonrpc: '2.0', id: socket.sent[0]?.id, error: { code: -1, message: token } })
    await rejected
  })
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
  it('refuses to authenticate when the hello reply is a tool list', async () => {
    const { client, socket } = setup()
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new Event('open'))
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[0]?.id,
      result: { harnesses: [], workdir_aliases: [] },
    })
    await rejected
  })
  it.each([
    'ws://127.0.0.1:12345/?token=secret',
    'ws://example.test',
    'ws://user:secret@localhost:12345',
  ])('rejects an unsafe endpoint without echoing it', (url) => {
    expect(() => createWsCoreClient({ url, token })).toThrow('invalid local endpoint')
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

describe('one core subscription per stream', () => {
  const subscribes = (socket: FakeSocket) =>
    socket.sent.filter((command) => command.method === 'events.subscribe')

  it('serves repeated subscriptions of a stream from one core subscription', async () => {
    const { client, socket } = await connected()
    const first: number[] = []
    client.subscribe('session/session-a', 0, (event) => first.push(event.seq))
    socket.answer(1)
    socket.receive(event(1))
    socket.receive(event(2))
    // Each new listener gets what was already received, and the core is not asked again.
    for (let round = 0; round < 200; round += 1) {
      const seen: number[] = []
      const stop = client.subscribe('session/session-a', 0, (event) => seen.push(event.seq))
      expect(seen).toEqual([1, 2])
      stop()
    }
    socket.receive(event(3))
    expect(subscribes(socket)).toHaveLength(1)
    expect(first).toEqual([1, 2, 3])
    expect(client.getState()).toBe('connected')
  })

  it('keeps the core subscription after the last listener leaves', async () => {
    const { client, socket } = await connected()
    const stop = client.subscribe('session/session-a', 0, () => undefined)
    socket.answer(1)
    stop()
    socket.receive(event(1))
    const seen: number[] = []
    client.subscribe('session/session-a', 0, (event) => seen.push(event.seq))
    socket.receive(event(2))
    expect(seen).toEqual([1, 2])
    expect(subscribes(socket)).toHaveLength(1)
  })

  async function keeping(options: { replayEvents?: number; replayBytes?: number }) {
    const socket = new FakeSocket()
    const client = createWsCoreClient({
      url: 'ws://127.0.0.1:12345',
      token,
      ...options,
      socketFactory: () => socket,
    })
    const ready = client.connect()
    socket.dispatchEvent(new Event('open'))
    socket.answer(0)
    await ready
    return { client, socket }
  }

  it('ends only the listener that asks for events no longer kept', async () => {
    const { client, socket } = await keeping({ replayEvents: 2 })
    const first: number[] = []
    client.subscribe('session/session-a', 0, (event) => first.push(event.seq))
    socket.answer(1)
    for (const seq of [1, 2, 3, 4]) socket.receive(event(seq))
    // Events 3 and 4 are kept: a listener after 2 needs nothing else.
    const kept: number[] = []
    client.subscribe('session/session-a', 2, (event) => kept.push(event.seq))
    expect(kept).toEqual([3, 4])
    // Event 2 is gone: this listener alone ends, without asking the core again.
    const late: number[] = []
    const ended: number[] = []
    client.subscribe(
      'session/session-a',
      1,
      (event) => late.push(event.seq),
      (code) => ended.push(code),
    )
    expect(ended).toEqual([])
    await Promise.resolve()
    expect(ended).toEqual([-32004])
    socket.receive(event(5))
    expect(late).toEqual([])
    expect(first).toEqual([1, 2, 3, 4, 5])
    expect(kept).toEqual([3, 4, 5])
    expect(subscribes(socket)).toHaveLength(1)
    expect(client.getState()).toBe('connected')
  })

  it('does not end a listener that left before its end was due', async () => {
    const { client, socket } = await keeping({ replayEvents: 1 })
    client.subscribe('session/session-a', 0, () => undefined)
    socket.answer(1)
    for (const seq of [1, 2]) socket.receive(event(seq))
    const ended: number[] = []
    const stop = client.subscribe(
      'session/session-a',
      0,
      () => undefined,
      (code) => ended.push(code),
    )
    stop()
    const gone = client.subscribe(
      'session/session-a',
      1,
      () => undefined,
      (code) => ended.push(code),
    )
    gone()
    await Promise.resolve()
    expect(ended).toEqual([])
  })

  it.each([{ replayEvents: 0 }, { replayBytes: 0 }, { replayEvents: -1, replayBytes: 0.5 }])(
    'falls back to the default limits below 1 (%o)',
    async (options) => {
      const { client, socket } = await keeping(options)
      client.subscribe('session/session-a', 0, () => undefined)
      socket.answer(1)
      for (const seq of [1, 2]) socket.receive(event(seq))
      // A remounted terminal still gets what was received, and nothing ends.
      const ended: number[] = []
      const seen: number[] = []
      client.subscribe(
        'session/session-a',
        0,
        (event) => seen.push(event.seq),
        (code) => ended.push(code),
      )
      await Promise.resolve()
      expect(seen).toEqual([1, 2])
      expect(ended).toEqual([])
      expect(subscribes(socket)).toHaveLength(1)
    },
  )

  it('bounds what it keeps by bytes as well', async () => {
    const one = JSON.stringify(event(1)).length
    const { client, socket } = await keeping({ replayBytes: one * 2 + 10 })
    client.subscribe('session/session-a', 0, () => undefined)
    socket.answer(1)
    for (const seq of [1, 2, 3]) socket.receive(event(seq))
    // From the start, a late listener gets what is still kept, like the core would send.
    const seen: number[] = []
    client.subscribe('session/session-a', 0, (event) => seen.push(event.seq))
    expect(seen).toEqual([2, 3])
  })

  it('ends every listener of the stream once', async () => {
    const { client, socket } = await connected()
    const ended: string[] = []
    const stop = client.subscribe(
      'session/session-a',
      0,
      () => undefined,
      () => ended.push('gone'),
    )
    client.subscribe(
      'session/session-a',
      0,
      () => undefined,
      (code) => ended.push(`second ${String(code)}`),
    )
    client.subscribe(
      'session/session-a',
      0,
      () => undefined,
      (code) => ended.push(`third ${String(code)}`),
    )
    socket.answer(1)
    stop()
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[1]?.id,
      error: { code: -32004, message: 'replay unavailable' },
    })
    expect(ended).toEqual(['second -32004', 'third -32004'])
    // A new listener after the end asks the core for the new incarnation.
    client.subscribe('session/session-a', 0, () => undefined)
    expect(subscribes(socket)).toHaveLength(2)
    expect(client.getState()).toBe('connected')
  })
})

describe('answer kind by request method', () => {
  const session_id = 'session-a'
  const queue_id = 'queue-01'
  const results = {
    acknowledgement: { accepted: true, replayed: false },
    'harness.list': { harnesses: [], workdir_aliases: [] },
    'queue.get': { queue_id, state: 'stopped', policy: null, tasks: [], more_tasks: false },
    'queue.configured': { queue_id },
    'usage.get': { tools: [], budget: null },
    'inbox.get': { counts: null },
    'approval.list': { approvals: [], more: false, unreadable: 0 },
    'organize.plan': {
      version: 1,
      plan_id: '01ARZ3NDEKTSV4RRFFQ69G5FAV',
      created_at: '2026-01-01T00:00:00Z',
      root: '/srv/example',
      dry_run: true,
      moves: [],
      skipped: [],
    },
    'organize.apply': { moved: [], failed: null, not_attempted: [] },
  }
  const requests: Record<string, Record<string, unknown>> = {
    'auth.hello': {},
    'events.subscribe': {},
    'harness.list': {},
    'queue.get': { queue_id },
    'queue.configured': {},
    'queue.add': { queue_id, title: 'Fix it', workspace_alias: 'docs', tool: 'codex' },
    'queue.create': { queue_id },
    'queue.start': { queue_id },
    'queue.stop': { queue_id },
    'approval.list': {},
    'approval.answer': {
      action_id: 'action-01',
      approval_id: 'approval-01',
      plan_hash: 'sha256:' + 'a'.repeat(64),
      decision: 'deny',
    },
    'usage.get': {},
    'inbox.get': {},
    'session.open': { session_id, harness: 'codex', workdir_alias: 'docs', cols: 80, rows: 24 },
    'session.write': { session_id, data: 'YQ==' },
    'session.resize': { session_id, cols: 80, rows: 24 },
    'session.close': { session_id },
  }
  const settled = () => undefined
  async function asked(method: string) {
    if (method === 'auth.hello') {
      const context = setup()
      context.client.connect().catch(settled)
      context.socket.dispatchEvent(new Event('open'))
      return context
    }
    const context = await connected()
    if (method === 'harness.list') context.client.listHarnesses().catch(settled)
    else if (method === 'events.subscribe')
      context.client.subscribe('session/session-a', 0, settled)
    else context.client.send(newCommand(method, requests[method])).catch(settled)
    return context
  }
  const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
  const table = Object.keys(requests).flatMap((method) =>
    Object.entries(results).map(([kind, result]) => ({
      method,
      kind,
      result,
      state:
        kind === (method in results ? method : 'acknowledgement')
          ? 'connected'
          : 'link_unavailable',
    })),
  )

  it.each(table)('$method answered with $kind: $state', async ({ method, result, state }) => {
    const { client, socket } = await asked(method)
    const request = socket.sent.at(-1)
    expect(request?.method).toBe(method)
    socket.receive({ jsonrpc: '2.0', id: request?.id, result })
    await flush()
    expect(client.getState()).toBe(state)
  })
  const late = 'the answer may come late and still be true'
  const withoutDeadline: Record<string, string> = {
    'events.subscribe': 'the core answers in order, so a slow command before it delays it',
    'queue.add': late,
    'queue.create': late,
    'queue.start': late,
    'queue.stop': late,
    'approval.answer': late,
    'session.open': late,
    'session.write': late,
    'session.resize': late,
    'session.close': late,
  }
  it('covers every method the interface may send', () => {
    expect(Object.keys(requests).sort()).toEqual([...LOCAL_METHODS].sort())
  })
  it.each(LOCAL_METHODS)('%s has a deadline or a reason not to', async (method) => {
    vi.useFakeTimers()
    try {
      const { client } = await asked(method)
      expect(vi.getTimerCount()).toBe(method in withoutDeadline ? 0 : 1)
      client.disconnect()
    } finally {
      vi.useRealTimers()
    }
  })
  it.each(Object.keys(requests))('%s refused', async (method) => {
    const { client, socket } = await asked(method)
    const id = socket.sent.at(-1)?.id
    socket.receive({ jsonrpc: '2.0', id, error: { code: -32004, message: 'refused' } })
    await flush()
    expect(client.getState()).toBe(method === 'auth.hello' ? 'link_unavailable' : 'connected')
  })
  it.each(Object.entries(results))('ignores %s for an unknown request', async (_, result) => {
    const { client, socket } = await connected()
    socket.receive({ jsonrpc: '2.0', id: '01ARZ3NDEKTSV4RRFFQ69G5FAD', result })
    await flush()
    expect(client.getState()).toBe('connected')
  })
})
