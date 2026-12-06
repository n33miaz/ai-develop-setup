import { expect, it, vi } from 'vitest'
import {
  OrganizeRefusal,
  applyOrganizePlan,
  requestOrganizePlan,
  type OrganizeReply,
  type OrganizeTransport,
} from './organize'

const record = {
  version: 1,
  plan_id: 'plan-1',
  created_at: '2026-12-06T10:00:00Z',
  root: '/work',
  dry_run: true,
  moves: [
    {
      source: 'a.txt',
      destination: 'docs/a.txt',
      backup: 'b/a.txt',
      category: 'docs',
      consent: false,
    },
    {
      source: 'b.png',
      destination: 'img/b.png',
      backup: 'b/b.png',
      category: 'images',
      consent: false,
    },
  ],
  skipped: [{ name: '.env', reason: 'hidden' }],
}

function transport(build: (id: string) => Partial<OrganizeReply>) {
  const send = vi.fn((command: { id: string }) =>
    Promise.resolve({ jsonrpc: '2.0', id: command.id, ...build(command.id) } as OrganizeReply),
  )
  return { send } as unknown as OrganizeTransport & { send: typeof send }
}

it('requests a plan and maps moves and skipped items', async () => {
  const client = transport(() => ({ result: record }))
  const plan = await requestOrganizePlan(client, ' /work ')
  expect(client.send.mock.calls[0]?.[0]).toMatchObject({
    method: 'organize.plan',
    params: { root: '/work' },
  })
  expect(plan.moves.map((m) => m.id)).toEqual(['a.txt', 'b.png'])
  expect(plan.moves[0]).toMatchObject({
    source: 'a.txt',
    destination: 'docs/a.txt',
    reason: 'docs',
  })
  expect(plan.skipped).toEqual([{ name: '.env', reason: 'hidden' }])
})

it('rejects an empty root and malformed plans', async () => {
  await expect(
    requestOrganizePlan(
      transport(() => ({})),
      '  ',
    ),
  ).rejects.toThrow('empty')
  await expect(
    requestOrganizePlan(
      transport(() => ({ result: { ...record, dry_run: false } })),
      '/work',
    ),
  ).rejects.toThrow('invalid')
})

it('throws a refusal carrying the error code', async () => {
  const client = transport(() => ({
    error: { code: -32000, message: 'no', data: { reason: 'x' } },
  }))
  await expect(requestOrganizePlan(client, '/work')).rejects.toBeInstanceOf(OrganizeRefusal)
})

it('sends only the approved ids and requires consent', async () => {
  const plan = await requestOrganizePlan(
    transport(() => ({ result: record })),
    '/work',
  )
  const client = transport(() => ({ result: { moved: [], failed: null, not_attempted: [] } }))
  await applyOrganizePlan(client, { plan, approvedIds: ['b.png'], consent: true })
  const params = (client.send.mock.calls[0]?.[0] as unknown as { params: Record<string, unknown> })
    .params
  expect(params.consented).toEqual(['b.png'])
  await expect(
    applyOrganizePlan(client, { plan, approvedIds: ['b.png'], consent: false }),
  ).rejects.toThrow('consent')
  await expect(applyOrganizePlan(client, { plan, approvedIds: [], consent: true })).rejects.toThrow(
    'no moves',
  )
  await expect(
    applyOrganizePlan(client, { plan, approvedIds: ['zzz'], consent: true }),
  ).rejects.toThrow('unknown')
  expect(client.send.mock.calls).toHaveLength(1)
})
