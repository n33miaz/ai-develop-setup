import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { createFakeCoreClient, HarnessListError, type CoreClient } from '../api'
import { isLocalCommand } from '../api/wire'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { spyOnSend } from '../test/send'
import { CATALOG, deferred, quietReconnect } from './helpers'

describe('tool list', () => {
  it.each([
    ['en', 'Work folders unavailable at startup: offline.'],
    ['pt-BR', 'Pastas de trabalho indisponíveis na partida: offline.'],
  ] as const)(
    'shows the unavailable folder in %s and keeps the available folder usable',
    async (locale, warning) => {
      const client = createFakeCoreClient({
        harnesses: ['claude'],
        workdir_aliases: ['online'],
        missing_workdir_aliases: ['offline'],
      })
      const send = spyOnSend(client)
      const t = createTranslator(locale)
      render(
        <I18nContext value={t}>
          <App client={client} live workdir="offline" />
        </I18nContext>,
      )
      expect(await screen.findByRole('alert')).toHaveTextContent(warning)
      expect(screen.getByText(t('queue.heading'))).toBeVisible()
      expect(screen.getByText(t('approvals.heading'))).toBeVisible()
      const button = screen.getByRole('button', { name: t('session.open', { harness: 'claude' }) })
      expect(button).toBeEnabled()
      fireEvent.click(button)
      await waitFor(() => {
        const opened = send.mock.calls.find(([command]) => command.method === 'session.open')
        expect(opened?.[0].params.workdir_alias).toBe('online')
      })
    },
  )

  it('offers the tools and folders the core reports for a new queue task', async () => {
    const client: CoreClient = createFakeCoreClient({
      harnesses: ['codex'],
      workdir_aliases: ['repo'],
    })
    const send = spyOnSend(client).mockImplementation((command) => {
      expect(isLocalCommand(command)).toBe(true)
      const reply = { jsonrpc: '2.0' as const, id: command.id }
      const queue_id = 'queue-01'
      if (command.method === 'queue.configured')
        return Promise.resolve({ ...reply, result: { queue_id } })
      if (command.method === 'queue.get')
        return Promise.resolve({
          ...reply,
          result: { queue_id, state: 'stopped', policy: null, tasks: [], more_tasks: false },
        })
      return Promise.resolve({ ...reply, result: { accepted: true, replayed: false } })
    })
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    await screen.findByRole('button', { name: 'Open codex' })
    const details = screen.getByText(t('queue.heading')).closest('details')
    if (!details) throw new Error('missing panel')
    details.open = true
    await screen.findByText(t('queue.configured', { value: 'queue-01' }))
    const refresh = within(details).getByRole('button', { name: t('controls.refresh') })
    fireEvent.click(refresh)
    fireEvent.change(await screen.findByLabelText(t('queue.taskTitle')), {
      target: { value: 'Fix the parser' },
    })
    fireEvent.change(screen.getByLabelText(t('queue.taskFolder')), { target: { value: 'repo' } })
    fireEvent.change(screen.getByLabelText(t('queue.taskTool')), { target: { value: 'codex' } })
    fireEvent.click(screen.getByRole('button', { name: t('queue.add') }))
    expect(await screen.findByText(t('controls.saved'))).toBeVisible()
    const added = send.mock.calls.find(([command]) => command.method === 'queue.add')
    expect(added?.[0].params).toMatchObject({
      queue_id: 'queue-01',
      title: 'Fix the parser',
      workspace_alias: 'repo',
      tool: 'codex',
    })
  })

  it('uses the tools and folder alias the core reports, ignoring the build-time list', async () => {
    const client = createFakeCoreClient({ harnesses: ['codex'], workdir_aliases: ['repo'] })
    const send = spyOnSend(client)
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live harnesses={['claude']} workdir="default" />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Open codex' })
    expect(screen.queryByRole('button', { name: 'Open claude' })).not.toBeInTheDocument()
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(send).toHaveBeenCalled()
    })
    expect(send.mock.calls[0]?.[0]).toMatchObject({
      method: 'session.open',
      params: { harness: 'codex', workdir_alias: 'repo' },
    })
  })
  it('keeps the configured folder alias when the core knows it', async () => {
    const client = createFakeCoreClient({
      harnesses: ['claude'],
      workdir_aliases: ['other', 'chosen'],
    })
    const send = spyOnSend(client)
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live workdir="chosen" />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Open claude' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(send).toHaveBeenCalled()
    })
    expect(send.mock.calls[0]?.[0]).toMatchObject({ params: { workdir_alias: 'chosen' } })
  })
  it('shows no tools and a warning when the core refuses the list', async () => {
    const client = createFakeCoreClient(CATALOG)
    vi.spyOn(client, 'listHarnesses').mockRejectedValue(new Error('command rejected'))
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live harnesses={['claude']} />
      </I18nContext>,
    )
    expect(await screen.findByRole('alert')).toHaveTextContent(t('harness.failed'))
    expect(screen.queryByRole('button', { name: 'Open claude' })).not.toBeInTheDocument()
  })
  it('falls back to the build-time list only in sample mode', () => {
    const client = createFakeCoreClient(CATALOG)
    const listHarnesses = vi.spyOn(client, 'listHarnesses')
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} harnesses={['sample-tool']} />
      </I18nContext>,
    )
    expect(screen.getByRole('button', { name: 'Open sample-tool' })).toBeDisabled()
    expect(listHarnesses).not.toHaveBeenCalled()
  })
})

describe('tool list states', () => {
  it('tells a pending list apart from an empty one', async () => {
    const client = createFakeCoreClient(CATALOG)
    const answer = deferred<{ harnesses: string[]; workdir_aliases: string[] }>()
    vi.spyOn(client, 'listHarnesses').mockReturnValue(answer.promise)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    expect(await screen.findByText(t('harness.loading'))).toBeInTheDocument()
    await act(async () => {
      answer.resolve({ harnesses: [], workdir_aliases: ['default'] })
      await answer.promise
    })
    expect(screen.getByText(t('harness.none'))).toBeInTheDocument()
    expect(screen.queryByText(t('harness.loading'))).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /^Open / })).not.toBeInTheDocument()
  })
  it('never opens a session without an alias the core announced', async () => {
    const client = createFakeCoreClient({ harnesses: ['claude'], workdir_aliases: [] })
    const send = spyOnSend(client)
    const subscribe = vi.spyOn(client, 'subscribe')
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live workdir="default" />
      </I18nContext>,
    )
    expect(await screen.findByText(t('harness.noWorkdir'))).toBeInTheDocument()
    const button = screen.getByRole('button', { name: 'Open claude' })
    expect(button).toBeDisabled()
    fireEvent.click(button)
    expect(send).not.toHaveBeenCalled()
    expect(subscribe).not.toHaveBeenCalled()
  })
  it('uses only the answer of the current connection after reconnecting', async () => {
    const client = createFakeCoreClient(CATALOG)
    const first = deferred<{ harnesses: string[]; workdir_aliases: string[] }>()
    const second = deferred<{ harnesses: string[]; workdir_aliases: string[] }>()
    vi.spyOn(client, 'listHarnesses')
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise)
    const send = spyOnSend(client)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    await screen.findByText(t('harness.loading'))
    act(() => {
      client.disconnect()
    })
    await act(async () => {
      await client.connect()
    })
    expect(screen.getByText(t('harness.loading'))).toBeInTheDocument()
    await act(async () => {
      second.resolve({ harnesses: ['codex'], workdir_aliases: ['new'] })
      await second.promise
    })
    await act(async () => {
      first.resolve({ harnesses: ['claude'], workdir_aliases: ['old'] })
      await first.promise
    })
    expect(screen.queryByRole('button', { name: 'Open claude' })).not.toBeInTheDocument()
    const button = screen.getByRole('button', { name: 'Open codex' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(send).toHaveBeenCalled()
    })
    expect(send.mock.calls[0]?.[0]).toMatchObject({
      params: { harness: 'codex', workdir_alias: 'new' },
    })
  })
  it('releases the session subscription when a listed tool fails to open', async () => {
    const client = createFakeCoreClient(CATALOG)
    const stop = vi.fn()
    const subscribe = vi.spyOn(client, 'subscribe').mockReturnValue(stop)
    spyOnSend(client).mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -32602, message: 'invalid command' },
      }),
    )
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Open claude' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    expect(await screen.findByRole('alert')).toHaveTextContent(t('session.commandFailed'))
    expect(subscribe).toHaveBeenCalledTimes(1)
    expect(stop).toHaveBeenCalledTimes(1)
  })
})

describe('tool list across connections', () => {
  it('drops a loaded list when the client reconnects before the screen sees the drop', async () => {
    const { client, reconnect } = quietReconnect()
    const next = deferred<{ harnesses: string[]; workdir_aliases: string[] }>()
    vi.spyOn(client, 'listHarnesses')
      .mockResolvedValueOnce({ harnesses: ['claude'], workdir_aliases: ['old'] })
      .mockReturnValueOnce(next.promise)
    const send = spyOnSend(client)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    await screen.findByRole('button', { name: 'Open claude' })
    await act(async () => {
      await reconnect()
    })
    expect(screen.queryByRole('button', { name: 'Open claude' })).not.toBeInTheDocument()
    expect(screen.getByText(t('harness.loading'))).toBeInTheDocument()
    await act(async () => {
      next.resolve({ harnesses: ['codex'], workdir_aliases: ['new'] })
      await next.promise
    })
    const button = screen.getByRole('button', { name: 'Open codex' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(send).toHaveBeenCalled()
    })
    expect(send.mock.calls[0]?.[0]).toMatchObject({
      params: { harness: 'codex', workdir_alias: 'new' },
    })
  })
  it('ignores the failure of a query from the previous connection', async () => {
    const { client, reconnect } = quietReconnect()
    let failFirst!: (error: Error) => void
    const first = new Promise<never>((_, reject) => {
      failFirst = reject
    })
    const second = deferred<{ harnesses: string[]; workdir_aliases: string[] }>()
    vi.spyOn(client, 'listHarnesses').mockReturnValueOnce(first).mockReturnValueOnce(second.promise)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    await screen.findByText(t('harness.loading'))
    await act(async () => {
      await reconnect()
    })
    await act(async () => {
      failFirst(new HarnessListError('timeout'))
      await first.catch(() => undefined)
    })
    expect(screen.queryByText(t('harness.timeout'))).not.toBeInTheDocument()
    expect(screen.getByText(t('harness.loading'))).toBeInTheDocument()
    await act(async () => {
      second.resolve({ harnesses: ['codex'], workdir_aliases: ['new'] })
      await second.promise
    })
    expect(screen.getByRole('button', { name: 'Open codex' })).toBeInTheDocument()
  })
})
