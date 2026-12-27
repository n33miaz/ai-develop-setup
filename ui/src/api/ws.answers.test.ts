import { describe, expect, it, vi } from 'vitest'
import { newCommand } from './command'
import { LOCAL_METHODS } from './wire'
import { connected, setup } from './ws.helpers'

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
