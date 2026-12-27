import { act, fireEvent, render, screen, within } from '@testing-library/react'
import { expect, vi } from 'vitest'
import recorded from '../../../contracts/golden/command.approval.list.response.v4/valid/02-with-effects.json'
import type { queueApprovals } from '../api/queueApprovals'
import { isApprovalList } from '../api/wire'
import { createTranslator, I18nContext } from '../i18n'
import { ApprovalsPanel } from './ApprovalsPanel'
import { QueuePanel } from './QueuePanel'

export type Api = ReturnType<typeof queueApprovals>

export function mockApi() {
  return {
    get: vi.fn<Api['get']>(),
    configured: vi.fn<Api['configured']>().mockResolvedValue('queue-01'),
    add: vi.fn<Api['add']>(),
    unconfirmedAdd: vi.fn<Api['unconfirmedAdd']>(),
    create: vi.fn<Api['create']>(),
    start: vi.fn<Api['start']>(),
    stop: vi.fn<Api['stop']>(),
    list: vi.fn<Api['list']>(),
    answer: vi.fn<Api['answer']>(),
  }
}

export function toggle(details: HTMLDetailsElement, open: boolean) {
  return act(
    () =>
      new Promise<void>((resolve) => {
        details.addEventListener(
          'toggle',
          () => {
            resolve()
          },
          { once: true },
        )
        details.open = open
      }),
  )
}

export async function open(name: string) {
  const details = screen.getByText(name).closest('details')
  if (!details) throw new Error('missing panel')
  await toggle(details, true)
  return within(details)
}

export async function reopen(name: string) {
  const details = screen.getByText(name).closest('details')
  if (!details) throw new Error('missing panel')
  await toggle(details, false)
  await toggle(details, true)
}

export type RecordedPage = Awaited<ReturnType<Api['list']>>

export async function openRecorded(change: (page: RecordedPage) => void = () => undefined) {
  const api = mockApi()
  const response: unknown = structuredClone(recorded)
  if (!isApprovalList(response)) throw new Error('invalid recorded fixture')
  change(response.result)
  api.list
    .mockResolvedValueOnce(response.result)
    .mockResolvedValue({ approvals: [], more: false, unreadable: 0 })
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  return { api, panel, approve: await panel.findByRole('button', { name: 'Aprovar' }) }
}

export const catalog = { harnesses: ['claude', 'codex'], workdir_aliases: ['docs', 'repo'] }
export const stopped: Awaited<ReturnType<Api['get']>> = {
  queue_id: 'queue-01',
  state: 'stopped',
  policy: null,
  tasks: [],
  more_tasks: false,
}

export async function openTaskForm(locale: 'pt-BR' | 'en' = 'pt-BR', api = mockApi()) {
  const t = createTranslator(locale)
  api.get.mockResolvedValue(stopped)
  render(
    <I18nContext.Provider value={t}>
      <QueuePanel api={api} catalog={catalog} />
    </I18nContext.Provider>,
  )
  const panel = await open(t('queue.heading'))
  await panel.findByText(t('queue.configured', { value: 'queue-01' }))
  expect(panel.queryByLabelText(t('queue.taskTitle'))).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: t('controls.refresh') }))
  await panel.findByLabelText(t('queue.taskTitle'))
  const fill = (title: string) => {
    fireEvent.change(panel.getByLabelText(t('queue.taskTitle')), { target: { value: title } })
    fireEvent.change(panel.getByLabelText(t('queue.taskFolder')), { target: { value: 'repo' } })
    fireEvent.change(panel.getByLabelText(t('queue.taskTool')), { target: { value: 'codex' } })
  }
  const add = () => {
    fireEvent.click(panel.getByRole('button', { name: t('queue.add') }))
  }
  return { api, panel, t, fill, add }
}

export function pending<Value>() {
  let resolve: (value: Value) => void = () => undefined
  let reject: (reason: Error) => void = () => undefined
  const promise = new Promise<Value>((accept, refuse) => {
    resolve = accept
    reject = refuse
  })
  return { promise, resolve, reject }
}

export function recordedPage(): RecordedPage {
  const response: unknown = structuredClone(recorded)
  if (!isApprovalList(response)) throw new Error('invalid recorded fixture')
  return response.result
}
