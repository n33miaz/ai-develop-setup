import { act, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createFakeCoreClient, type CommandResponseV2 } from './api'
import { App } from './App'
import { created } from './App.live/helpers'
import {
  open,
  openRecorded,
  recordedPage,
  mockApi,
  stopped,
  catalog,
} from './components/QueueApprovals.helpers'
import { ApprovalsPanel } from './components/ApprovalsPanel'
import { QueuePanel } from './components/QueuePanel'
import { createTranslator, I18nContext } from './i18n'

vi.mock('./components/Terminal/Terminal', () => ({
  Terminal: ({ onInput }: { onInput?: (bytes: Uint8Array) => void }) => (
    <p>{onInput ? 'terminal accepts input' : 'terminal is output only'}</p>
  ),
}))

const t = createTranslator('en')

async function renderApp(readOnly: boolean, allowApprovals?: boolean) {
  const core = createFakeCoreClient({ harnesses: ['tool-a'], workdir_aliases: ['default'] })
  const send = vi.spyOn(core, 'send')
  const listed = vi.spyOn(core, 'listHarnesses')
  render(
    <I18nContext value={t}>
      <App
        client={core}
        live
        readOnly={readOnly}
        {...(allowApprovals === undefined ? {} : { allowApprovals })}
        sessionStreams={['session/s-1']}
      />
    </I18nContext>,
  )
  await vi.waitFor(() => {
    expect(listed).toHaveBeenCalled()
  })
  await act(async () => {
    await Promise.resolve()
  })
  act(() => {
    created(core, 's-1', 'Session 1')
    core.end('session/s-1', -32013)
  })
  return { send }
}

describe('app in read-only mode', () => {
  it('offers the session controls in local mode', async () => {
    await renderApp(false)
    expect(screen.getByRole('button', { name: 'Open tool-a' })).toBeEnabled()
    expect(screen.getByRole('button', { name: t('session.close') })).toBeEnabled()
    expect(screen.getByText('terminal accepts input')).toBeVisible()
  })

  it('shows the session without any control that writes', async () => {
    const { send } = await renderApp(true)
    expect(screen.getByText(t('session.notice.closing'))).toBeVisible()
    expect(screen.queryByRole('button', { name: 'Open tool-a' })).toBeNull()
    expect(screen.queryByRole('button', { name: t('session.close') })).toBeNull()
    expect(screen.getByText('terminal is output only')).toBeVisible()
    expect(send.mock.calls.map(([command]) => command.method)).not.toContain('session.resize')
  })

  it('passes the mode to the queue and approvals panels', async () => {
    const { send } = await renderApp(true)
    send.mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        result: command.method === 'approval.list' ? recordedPage() : stopped,
      } as unknown as CommandResponseV2),
    )
    const approvals = await open(t('approvals.heading'))
    await approvals.findByRole('article')
    expect(approvals.queryByRole('button', { name: t('approvals.deny') })).toBeNull()
  })

  it('lets an allowed remote device answer approvals and still hides other writes', async () => {
    const { send } = await renderApp(true, true)
    send.mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        result: command.method === 'approval.list' ? recordedPage() : stopped,
      } as unknown as CommandResponseV2),
    )
    expect(screen.queryByRole('button', { name: 'Open tool-a' })).toBeNull()
    expect(screen.queryByRole('button', { name: t('session.close') })).toBeNull()
    expect(screen.getByText('terminal is output only')).toBeVisible()
    const approvals = await open(t('approvals.heading'))
    await approvals.findByRole('article')
    await userEvent.click(approvals.getByRole('button', { name: t('approvals.deny') }))
    await vi.waitFor(() => {
      expect(send.mock.calls.map(([command]) => command.method)).toContain('approval.answer')
    })
  })
})

describe('panels in read-only mode', () => {
  it('shows the queue state without start or add controls', async () => {
    const api = mockApi()
    api.get.mockResolvedValue(stopped)
    render(
      <I18nContext value={t}>
        <QueuePanel api={api} catalog={catalog} readOnly />
      </I18nContext>,
    )
    const panel = await open(t('queue.heading'))
    await panel.findByText(t('queue.configured', { value: 'queue-01' }))
    act(() => {
      panel.getByRole('button', { name: t('controls.refresh') }).click()
    })
    await panel.findByText(t('queue.stopped'))
    expect(panel.queryByRole('button', { name: t('queue.start') })).toBeNull()
    expect(panel.queryByRole('button', { name: t('queue.add') })).toBeNull()
    expect(panel.queryByLabelText(t('queue.taskTitle'))).toBeNull()
  })

  it('shows recorded approvals without decision buttons', async () => {
    const api = mockApi()
    api.list.mockResolvedValue(recordedPage())
    render(
      <I18nContext value={t}>
        <ApprovalsPanel api={api} readOnly />
      </I18nContext>,
    )
    const panel = await open(t('approvals.heading'))
    await panel.findByRole('article')
    expect(panel.getByText(t('approvals.targets'))).toBeVisible()
    expect(panel.queryByRole('button', { name: t('approvals.approve') })).toBeNull()
    expect(panel.queryByRole('button', { name: t('approvals.deny') })).toBeNull()
    expect(panel.queryByText(t('approvals.confirm'))).toBeNull()
  })

  it('keeps the decision buttons by default', async () => {
    const { panel } = await openRecorded()
    expect(panel.getByRole('button', { name: 'Negar' })).toBeEnabled()
  })
})
