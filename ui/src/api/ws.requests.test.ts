import { describe, expect, it } from 'vitest'
import { newCommand } from './command'
import {
  CAPACITY_EXCEEDED,
  HARNESS_NOT_CONFIGURED,
  INTERNAL_ERROR,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { queueApprovals } from './queueApprovals'
import { usageApi } from './usage'
import { connected, event, token } from './ws.helpers'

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
})
