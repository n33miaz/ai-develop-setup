import { act, render, screen, within } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import golden from '../../../../contracts/golden/record.inbox-counts.v1/valid/01-base.json'
import { App } from '../../App'
import { createFakeCoreClient } from '../../api/fake'
import type { CommandRequestV1, CommandResponseV2 } from '../../api/contracts'
import { createTranslator, I18nContext } from '../../i18n'
import { InboxCounts, type InboxCountsValue } from './InboxCounts'
import { inboxRefreshInterval } from './useInboxCounts'

const counts = { ...golden, version: 1 as const }

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
})

function show(value: InboxCountsValue, locale: 'en' | 'pt-BR' = 'en') {
  render(
    <I18nContext value={createTranslator(locale)}>
      <InboxCounts counts={value} />
    </I18nContext>,
  )
}

/** Os pares rótulo e número de um grupo, na ordem da tela. */
function group(name: string) {
  const list = screen.getByRole('heading', { name }).nextElementSibling
  return [...(list?.children ?? [])].map((row) => [...row.children].map((cell) => cell.textContent))
}

it('shows the counts by urgency and by age', () => {
  show(counts)
  expect(group('By urgency')).toEqual([
    ['Urgent', '1'],
    ['Overdue', '1'],
    ['Due within 3 days', '2'],
    ['High', '2'],
    ['Normal', '2'],
    ['Low', '0'],
    ['Waiting', '1'],
  ])
  expect(group('By age')).toEqual([
    ['Today', '1'],
    ['Up to 7 days', '2'],
    ['Older', '2'],
    ['Undated', '1'],
  ])
  expect(screen.getByText(/^6 open · counted /)).toBeVisible()
})

it('keeps the name of a configured priority it does not know and shows retired ones', () => {
  show({ ...counts, by_priority: [{ priority: 'p0', count: 3 }], other_priority: 4 }, 'pt-BR')
  expect(group('Por urgência')).toEqual([
    ['p0', '3'],
    ['Vencido', '1'],
    ['Vence em até 3 dias', '2'],
    ['Outra prioridade', '4'],
  ])
})

it('keeps apart a configured priority named like a translated label', () => {
  const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
  const by_priority = ['urgent', 'Urgent', 'Overdue', 'overdue'].map((priority, count) => ({
    priority,
    count,
  }))
  show({ ...counts, by_priority })
  expect(group('By urgency')).toEqual([
    ['Urgent', '0'],
    ['Overdue', '1'],
    ['Due within 3 days', '2'],
    ['Urgent', '1'],
    ['Overdue', '2'],
    ['overdue', '3'],
  ])
  expect(error).not.toHaveBeenCalled()
})

it('tells an unavailable inbox from one still being read', () => {
  show(null)
  expect(screen.getByText(/^Counts unavailable/)).toBeVisible()
  show('loading')
  expect(screen.getByText('Contacting the core…')).toBeVisible()
  expect(screen.queryByText('By urgency')).toBeNull()
})

it('renders a count taken on a leap second', () => {
  show({ ...counts, counted_at: '2016-12-31T23:59:60Z' })
  expect(screen.getByText(/^6 open · counted /)).toBeVisible()
})

it('keeps one request in flight, so a slow answer is still shown', async () => {
  vi.useFakeTimers()
  let sent = 0
  liveApp(() => {
    sent += 1
    return new Promise((resolve) =>
      setTimeout(() => {
        resolve({ result: { counts } })
      }, 1500),
    )
  })
  await act(() => vi.advanceTimersByTimeAsync(1600))
  expect(screen.getByText(/^6 open/)).toBeVisible()
  expect(sent).toBe(1)
  await act(() => vi.advanceTimersByTimeAsync(400))
  expect(sent).toBe(2)
})

it.each([
  [undefined, 60000],
  ['999', 60000],
  ['1000', 1000],
  ['2147483647', 2147483647],
  ['2147483648', 60000],
])('takes a refresh interval of %s as %d ms', (configured, expected) => {
  expect(inboxRefreshInterval(configured)).toBe(expected)
})

type Answer = Partial<CommandResponseV2> | { result: { counts: unknown } }

function liveApp(reply: () => Answer | Promise<Answer>) {
  const base = createFakeCoreClient()
  const client = {
    ...base,
    send: (command: CommandRequestV1) =>
      command.method === 'inbox.get'
        ? Promise.resolve(reply()).then(
            (answer) => ({ jsonrpc: '2.0', id: command.id, ...answer }) as CommandResponseV2,
          )
        : base.send(command),
  }
  render(
    <I18nContext value={createTranslator('en')}>
      <App client={client} live inboxRefreshMs={1000} />
    </I18nContext>,
  )
}

it('places the served counts above the other panels and refreshes them', async () => {
  vi.useFakeTimers()
  let open = 6
  liveApp(() => ({ result: { counts: { ...counts, open } } }))
  await act(() => vi.advanceTimersByTimeAsync(0))
  const inbox = screen.getByRole('region', { name: 'Owner inbox' })
  expect(within(inbox).getByText(/^6 open/)).toBeVisible()
  for (const other of ['Usage and accounts', 'Task queue', 'Approvals']) {
    const position = inbox.compareDocumentPosition(screen.getByText(other))
    expect(position & Node.DOCUMENT_POSITION_FOLLOWING, other).toBeTruthy()
  }
  open = 9
  await act(() => vi.advanceTimersByTimeAsync(1000))
  expect(within(inbox).getByText(/^9 open/)).toBeVisible()
})

it.each([
  ['no counts', { result: { counts: null } }],
  ['an older core', { error: { code: -32601, message: 'unknown method' } }],
  ['a reply with item text', { result: { counts: { ...counts, items: ['Renew'] } } }],
])('shows the unavailable state for %s', async (_, reply) => {
  liveApp(() => reply)
  expect(await screen.findByText(/^Counts unavailable/)).toBeVisible()
  expect(screen.queryByText('Renew')).toBeNull()
})
