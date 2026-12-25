import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { StrictMode } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  CoreClientError,
  createFakeCoreClient,
  HarnessListError,
  type CommandRequestV1,
  type CommandResponseV2,
  type CoreClient,
  type FakeCoreClient,
  type SubscriptionEndCode,
} from './api'
import { isLocalCommand } from './api/wire'
import { App } from './App'
import { createTranslator, I18nContext } from './i18n'
import { sampleSessionEvents } from './sample/data'

describe('live interface', () => {
  it('reconstructs sessions from subscribed events without sample content', async () => {
    const client = createFakeCoreClient()
    const t = createTranslator('en')
    const { unmount } = render(
      <StrictMode>
        <I18nContext value={t}>
          <App client={client} live sessionStreams={['session/session-a']} />
        </I18nContext>
      </StrictMode>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    const sample = t('notice.sample', { openLink: t('connection.openLink') })
    expect(screen.queryByText(sample)).not.toBeInTheDocument()
    act(() => {
      for (const draft of sampleSessionEvents(t)) {
        if (draft.stream === 'session/session-a') client.emit(draft)
      }
    })
    expect(
      screen.getByRole('region', { name: t('terminal.label', { name: t('sample.session.a') }) }),
    ).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /Sample session B/ })).not.toBeInTheDocument()
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.ended:1',
        stream: 'session/session-a',
        data: { session_id: 'session-a', reason: 'exit', exit_code: 0 },
      })
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    unmount()
    expect(client.getState()).toBe('disconnected')
  })
})

const CATALOG = { harnesses: ['claude'], workdir_aliases: ['default'] }

describe('opening sessions', () => {
  it('opens a schema-valid session and observes creation after the response', async () => {
    const client = createFakeCoreClient(CATALOG)
    const send = vi.spyOn(client, 'send').mockImplementation((command) => {
      expect(isLocalCommand(command)).toBe(true)
      return Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        result: { accepted: true, replayed: false },
      })
    })
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Open claude' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(button).toHaveAttribute('aria-disabled', 'false')
    })
    // A conexão que abre só entrega eventos da sessão depois da resposta.
    const id = send.mock.calls[0]?.[0].params.session_id as string
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.created:1',
        stream: `session/${id}`,
        data: { session_id: id, harness: 'claude', display_name: 'New session' },
      })
    })
    await waitFor(() => {
      expect(
        screen.getByRole('region', { name: 'Terminal of session New session' }),
      ).toBeInTheDocument()
    })
    expect(send.mock.calls[0]?.[0]).toMatchObject({
      method: 'session.open',
      params: { harness: 'claude', workdir_alias: 'default' },
    })
    expect(document.activeElement?.tagName).toBe('TEXTAREA')
  })
  it('shows a translated warning for a server rejection', async () => {
    const client = createFakeCoreClient(CATALOG)
    vi.spyOn(client, 'send').mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -1, message: 'private server details' },
      }),
    )
    const t = createTranslator('pt-BR')
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Abrir claude' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    expect(await screen.findByRole('alert')).toHaveTextContent(t('session.commandFailed'))
    expect(screen.queryByText('private server details')).not.toBeInTheDocument()
  })
  it('keeps the button of a pending open focusable and opens once', async () => {
    const user = userEvent.setup()
    const client = createFakeCoreClient(CATALOG)
    let refuse: () => void = () => undefined
    const send = vi.spyOn(client, 'send').mockImplementation(
      (command) =>
        new Promise((resolve) => {
          refuse = () => {
            resolve({ jsonrpc: '2.0', id: command.id, error: { code: -1, message: 'no' } })
          }
        }),
    )
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Open claude' })
    button.focus()
    await user.keyboard('{Enter}')
    expect(button).toBeEnabled()
    expect(button).toHaveAttribute('aria-disabled', 'true')
    fireEvent.click(button)
    expect(send).toHaveBeenCalledOnce()
    refuse()
    expect(await screen.findByRole('alert')).toBeVisible()
    expect(button).toHaveFocus()
    send.mockImplementation((command) =>
      Promise.resolve({ jsonrpc: '2.0', id: command.id, error: { code: -1, message: 'no' } }),
    )
    await user.keyboard('{Enter>4/}')
    expect(send).toHaveBeenCalledTimes(2)
  })
})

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
      const send = vi.spyOn(client, 'send')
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
    const send = vi.spyOn(client, 'send').mockImplementation((command) => {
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
    const send = vi.spyOn(client, 'send')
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
    const send = vi.spyOn(client, 'send')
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

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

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
    const send = vi.spyOn(client, 'send')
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
    const send = vi.spyOn(client, 'send')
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
    vi.spyOn(client, 'send').mockImplementation((command) =>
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

/** Cliente cuja queda e volta chegam à tela como um só aviso, sem o estado desconectado no meio. */
function quietReconnect() {
  const fake = createFakeCoreClient(CATALOG)
  const listeners = new Set<(state: ReturnType<FakeCoreClient['getState']>) => void>()
  let muted = false
  fake.onStateChange((state) => {
    if (!muted) for (const listener of [...listeners]) listener(state)
  })
  const client: FakeCoreClient = {
    ...fake,
    onStateChange(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
  // `notify = false`: a tela nem fica sabendo da reconexão (renderização velha).
  const reconnect = async (notify = true) => {
    muted = true
    fake.disconnect()
    await fake.connect()
    muted = false
    if (notify) for (const listener of [...listeners]) listener(fake.getState())
  }
  return { client, reconnect }
}

describe('tool list across connections', () => {
  it('drops a loaded list when the client reconnects before the screen sees the drop', async () => {
    const { client, reconnect } = quietReconnect()
    const next = deferred<{ harnesses: string[]; workdir_aliases: string[] }>()
    vi.spyOn(client, 'listHarnesses')
      .mockResolvedValueOnce({ harnesses: ['claude'], workdir_aliases: ['old'] })
      .mockReturnValueOnce(next.promise)
    const send = vi.spyOn(client, 'send')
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

describe('sessions the core cannot keep', () => {
  function created(client: FakeCoreClient, id: string, name: string) {
    client.emit({
      type: 'urn:ads:event:session.created:1',
      stream: `session/${id}`,
      data: { session_id: id, harness: 'claude', display_name: name },
    })
  }

  function exited(client: FakeCoreClient, id: string) {
    client.emit({
      type: 'urn:ads:event:session.ended:1',
      stream: `session/${id}`,
      data: { session_id: id, reason: 'exit', exit_code: 0 },
    })
  }

  it('shows a pending close and sends session.close from its button', async () => {
    const client = createFakeCoreClient(CATALOG)
    const send = vi.spyOn(client, 'send')
    const t = createTranslator('pt-BR')
    render(
      <I18nContext value={t}>
        <App client={client} live sessionStreams={['session/session-a']} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    act(() => {
      created(client, 'session-a', 'Sessão A')
      client.end('session/session-a', -32013)
    })
    expect(screen.getByRole('button', { name: /Sessão A/ })).toHaveTextContent(
      t('session.state.closing'),
    )
    expect(screen.getByText(t('session.notice.closing'))).toBeInTheDocument()
    expect(client.getState()).toBe('connected')
    fireEvent.click(screen.getByRole('button', { name: t('session.close') }))
    await waitFor(() => {
      expect(screen.getByText(t('sessions.empty'))).toBeInTheDocument()
    })
    const command = send.mock.calls.at(-1)?.[0]
    expect(command).toMatchObject({
      method: 'session.close',
      params: { session_id: 'session-a' },
    })
    expect(command && isLocalCommand(command)).toBe(true)
    expect(screen.queryByText(t('session.notice.closing'))).not.toBeInTheDocument()
  })

  it('keeps the close button when the core refuses session.close', async () => {
    const client = createFakeCoreClient(CATALOG)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live sessionStreams={['session/session-a']} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    act(() => {
      created(client, 'session-a', 'Session A')
      client.end('session/session-a', -32013)
    })
    vi.spyOn(client, 'send').mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -32603, message: 'service unavailable' },
      }),
    )
    fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not close Session A.')
    expect(screen.getByRole('button', { name: 'Close session' })).toBeInTheDocument()
  })

  it('clears the command warning when a later close succeeds', async () => {
    const client = createFakeCoreClient(CATALOG)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live sessionStreams={['session/session-a']} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    act(() => {
      created(client, 'session-a', 'Session A')
      client.end('session/session-a', -32013)
    })
    vi.spyOn(client, 'send').mockImplementation((command) =>
      Promise.resolve<CommandResponseV2>(
        command.method === 'session.open'
          ? { jsonrpc: '2.0', id: command.id, error: { code: -1, message: 'refused' } }
          : { jsonrpc: '2.0', id: command.id, result: { accepted: true, replayed: false } },
      ),
    )
    fireEvent.click(await screen.findByRole('button', { name: 'Open claude' }))
    expect(await screen.findByRole('alert')).toHaveTextContent(t('session.commandFailed'))
    fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
    expect(await screen.findByText('No sessions.')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it('names a session without a name in the close alert', async () => {
    const client = createFakeCoreClient(CATALOG)
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live sessionStreams={['session/s-01']} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    act(() => {
      client.end('session/s-01', -32013)
    })
    vi.spyOn(client, 'send').mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -32603, message: 'service unavailable' },
      }),
    )
    fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not close Unnamed session.')
    expect(screen.getByRole('alert')).not.toHaveTextContent('s-01')
  })

  it('marks a session whose subscription ended without losing the connection', async () => {
    const client = createFakeCoreClient(CATALOG)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live sessionStreams={['session/session-a', 'session/session-b']} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    act(() => {
      created(client, 'session-a', 'Session A')
      created(client, 'session-b', 'Session B')
      client.end('session/session-a', -32004)
    })
    expect(screen.getByRole('button', { name: /Session A/ })).toHaveTextContent('Ended')
    expect(screen.getByText(t('session.notice.ended'))).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: t('session.close') })).not.toBeInTheDocument()
    expect(client.getState()).toBe('connected')
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.activity_changed:1',
        stream: 'session/session-b',
        data: { session_id: 'session-b', activity: 'idle' },
      })
    })
    expect(screen.getByRole('button', { name: /Session B/ })).toHaveTextContent('Idle')
  })

  /**
   * Encerra cada assinatura de sessão individualmente, como o cliente real: o fim só chega a uma
   * assinatura ainda ativa e a desliga. Conta os cancelamentos feitos pela tela.
   */
  function trackSubscriptions(client: FakeCoreClient) {
    const ends: { stream: string; end: (code: SubscriptionEndCode) => boolean }[] = []
    const stopped: string[] = []
    const original = client.subscribe.bind(client)
    vi.spyOn(client, 'subscribe').mockImplementation((stream, afterSeq, onEvent, onEnd) => {
      const stop = original(stream, afterSeq, onEvent)
      let active = true
      if (onEnd)
        ends.push({
          stream,
          end: (code) => {
            if (!active) return false
            active = false
            stop()
            onEnd(code)
            return true
          },
        })
      return () => {
        if (onEnd && active) stopped.push(stream)
        active = false
        stop()
      }
    })
    return { ends, stopped }
  }

  async function openWith(
    client: FakeCoreClient,
    answer: (command: CommandRequestV1) => Promise<CommandResponseV2>,
    t = createTranslator('en'),
    props: Partial<Parameters<typeof App>[0]> = {},
  ) {
    const send = vi.spyOn(client, 'send').mockImplementation(answer)
    render(
      <I18nContext value={t}>
        <App client={client} live harnesses={['claude']} {...props} />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', {
      name: t('session.open', { harness: 'claude' }),
    })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(button).toHaveAttribute('aria-disabled', 'false')
    })
    return send
  }

  function deferred() {
    let resolve: (response: CommandResponseV2) => void = () => undefined
    const promise = new Promise<CommandResponseV2>((done) => {
      resolve = done
    })
    return { promise, resolve }
  }

  const accepted = (command: CommandRequestV1 | undefined): CommandResponseV2 => ({
    jsonrpc: '2.0',
    id: command?.id ?? '',
    result: { accepted: true, replayed: false },
  })

  const refusal = (command: CommandRequestV1 | undefined): CommandResponseV2 => ({
    jsonrpc: '2.0',
    id: command?.id ?? '',
    error: { code: -32603, message: 'service unavailable' },
  })

  /** Sessões dos fluxos dados; as assinaturas nos índices de `closing` recebem -32013. */
  async function renderClosing(
    client: FakeCoreClient,
    ends: readonly { end: (code: SubscriptionEndCode) => void }[],
    ids: readonly string[],
    closing: readonly number[],
  ) {
    const view = render(
      <I18nContext value={createTranslator('en')}>
        <App
          client={client}
          live
          sessionStreams={ids.map((id) => `session/${id}`)}
          closeTimeoutMs={50}
        />
      </I18nContext>,
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(client.getState()).toBe('connected')
    act(() => {
      for (const id of new Set(ids)) created(client, id, `Session ${id.slice(-1).toUpperCase()}`)
      for (const index of closing) ends[index]?.end(-32013)
    })
    return view
  }

  const refused = (command: CommandRequestV1, code: number) =>
    Promise.resolve<CommandResponseV2>({
      jsonrpc: '2.0',
      id: command.id,
      error: { code, message: 'refused' },
    })

  it('offers cleanup after a configured session exits before automatic cleanup fails', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    await renderClosing(client, ends, ['session-a'], [])
    act(() => {
      exited(client, 'session-a')
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    act(() => {
      expect(ends[0]?.end(-32013)).toBe(true)
    })
    expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
  })

  it('shows the close action when -32013 arrives after -32014', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    await openWith(client, (command) => refused(command, -32014))
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
    act(() => {
      ends.at(-1)?.end(-32013)
    })
    expect(screen.getByRole('button', { name: 'Close session' })).toBeInTheDocument()
  })

  it('names a failed setup without events and allows cleanup when automatic cleanup fails', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends, stopped } = trackSubscriptions(client)
    await openWith(client, (command) => refused(command, -32014))
    expect(screen.getByRole('button', { name: /Unnamed session/ })).toHaveTextContent(
      'Failed to start',
    )
    expect(stopped).toHaveLength(0)
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
    act(() => {
      expect(ends[0]?.end(-32013)).toBe(true)
    })
    expect(screen.getByRole('button', { name: /Unnamed session/ })).toHaveTextContent('Closing')
    expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
  })

  it.each(['accepted', 'missing'])(
    'removes a failed setup after reconnecting when close is %s',
    async (result) => {
      const { client, reconnect } = quietReconnect()
      const send = await openWith(client, (command) => {
        if (command.method === 'session.open') return refused(command, -32014)
        return result === 'missing' ? refused(command, -32602) : Promise.resolve(accepted(command))
      })
      expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
      await act(async () => {
        await reconnect()
      })
      const close = screen.getByRole('button', { name: 'Close session' })
      expect(close).toBeEnabled()
      fireEvent.click(close)
      expect(await screen.findByText('No sessions.')).toBeInTheDocument()
      expect(send.mock.lastCall?.[0].method).toBe('session.close')
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    },
  )

  it('keeps a failed setup closable when a reconnect finds its close still pending', async () => {
    const client = createFakeCoreClient(CATALOG)
    const send = await openWith(client, (command) =>
      command.method === 'session.open'
        ? refused(command, -32014)
        : Promise.resolve(accepted(command)),
    )
    const id = send.mock.calls[0]?.[0].params.session_id as string
    act(() => {
      client.disconnect()
    })
    await act(async () => {
      await client.connect()
    })
    // Durante o fechamento automático, uma assinatura nova recebe o mesmo código de uma sessão que já saiu.
    act(() => {
      client.end(`session/${id}`, -32004)
    })
    expect(screen.getByRole('button', { name: /Failed to start/ })).toBeInTheDocument()
    const close = screen.getByRole('button', { name: 'Close session' })
    expect(close).toBeEnabled()
    fireEvent.click(close)
    expect(await screen.findByText('No sessions.')).toBeInTheDocument()
  })

  /** Uma abertura aceita cuja conexão cai antes de `session.created`, já reconectada. */
  async function openWithoutCreation(whileDown?: (client: FakeCoreClient, id: string) => void) {
    const client = createFakeCoreClient(CATALOG)
    const send = await openWith(client, (command) => Promise.resolve(accepted(command)))
    const id = send.mock.calls[0]?.[0].params.session_id as string
    act(() => {
      client.disconnect()
    })
    whileDown?.(client, id)
    await act(async () => {
      await client.connect()
    })
    act(() => {
      client.end(`session/${id}`, -32004)
    })
    return { send, id }
  }

  it('keeps an accepted open closable when its creation was lost in a drop', async () => {
    const { send, id } = await openWithoutCreation()
    expect(screen.getByRole('button', { name: /Unnamed session/ })).toHaveTextContent('Ended')
    const close = screen.getByRole('button', { name: 'Close session' })
    expect(close).toBeEnabled()
    fireEvent.click(close)
    expect(await screen.findByText('No sessions.')).toBeInTheDocument()
    expect(send.mock.lastCall?.[0]).toMatchObject({
      method: 'session.close',
      params: { session_id: id },
    })
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
  })

  it('does not list a session without creation whose end is confirmed', async () => {
    await openWithoutCreation(exited)
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
  })

  it('does not lose the connection again after an open above the session limit', async () => {
    const client = createFakeCoreClient(CATALOG)
    const original = client.subscribe.bind(client)
    const refusedStreams: string[] = []
    const subscribed = new Set<string>()
    let connections = 0
    client.onStateChange((state) => {
      if (state === 'connected') connections += 1
      else subscribed.clear()
    })
    // Como o cliente real: a assinatura acima do limite do núcleo derruba a conexão e o que está pendente.
    let lose: (error: Error) => void = () => undefined
    vi.spyOn(client, 'subscribe').mockImplementation((stream, ...rest) => {
      const stop = original(stream, ...rest)
      subscribed.add(stream)
      if (subscribed.size > 1) {
        refusedStreams.push(stream)
        queueMicrotask(() => {
          client.disconnect()
          lose(new CoreClientError('not_connected', 'core disconnected'))
        })
      }
      return stop
    })
    vi.spyOn(client, 'send')
      .mockImplementationOnce((command) => Promise.resolve(accepted(command)))
      .mockImplementationOnce(
        () =>
          new Promise((_, reject) => {
            lose = reject
          }),
      )
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    const openOne = async () => {
      const button = await screen.findByRole('button', { name: 'Open claude' })
      await waitFor(() => {
        expect(button).toBeEnabled()
      })
      await act(async () => {
        fireEvent.click(button)
        await Promise.resolve()
      })
    }
    await openOne()
    const [first = ''] = subscribed
    act(() => {
      created(client, first.slice('session/'.length), 'Kept')
    })
    await openOne()
    await waitFor(() => {
      expect(client.getState()).toBe('disconnected')
    })
    expect(refusedStreams).toHaveLength(1)
    await act(async () => {
      await client.connect()
    })
    expect(client.getState()).toBe('connected')
    expect(connections).toBe(2)
    expect(refusedStreams).toHaveLength(1)
    expect(screen.getByRole('button', { name: /Kept/ })).toHaveTextContent('Active')
    expect(screen.getByRole('alert')).toHaveTextContent('Could not execute the session command.')
  })

  it('removes a pending close when the session no longer exists', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    await renderClosing(client, ends, ['session-a'], [0])
    vi.spyOn(client, 'send').mockImplementation((command) => refused(command, -32602))
    fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
    expect(await screen.findByText('No sessions.')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it.each([-32004, -32013] as const)(
    'keeps a failed setup until its final result %s arrives',
    async (code) => {
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await openWith(client, (command) => refused(command, -32014))
      expect(screen.getByRole('button', { name: /Unnamed session/ })).toHaveTextContent(
        'Failed to start',
      )
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
      act(() => {
        expect(ends[0]?.end(code)).toBe(true)
      })
      if (code === -32004) {
        expect(screen.getByText('No sessions.')).toBeInTheDocument()
      } else {
        expect(screen.getByRole('button', { name: /Unnamed session/ })).toHaveTextContent('Closing')
        expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
      }
    },
  )

  it('releases the subscription of a refused open', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { stopped } = trackSubscriptions(client)
    await openWith(client, (command) => refused(command, -32603))
    expect(stopped).toHaveLength(1)
    expect(screen.getByRole('alert')).toHaveTextContent('Could not execute the session command.')
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
  })

  it('offers cleanup of a failed setup whose stream is also configured', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    const t = createTranslator('en')
    const answer = deferred()
    const send = vi.spyOn(client, 'send').mockReturnValue(answer.promise)
    const { rerender } = render(
      <I18nContext value={t}>
        <App client={client} live harnesses={['claude']} />
      </I18nContext>,
    )
    const open = await screen.findByRole('button', { name: 'Open claude' })
    await waitFor(() => {
      expect(open).toBeEnabled()
    })
    fireEvent.click(open)
    const command = send.mock.calls[0]?.[0]
    const id = command?.params.session_id as string
    rerender(
      <I18nContext value={t}>
        <App client={client} live harnesses={['claude']} sessionStreams={[`session/${id}`]} />
      </I18nContext>,
    )
    expect(ends).toHaveLength(2)
    await act(async () => {
      answer.resolve({
        ...refusal(command),
        error: { code: -32014, message: 'session setup failed' },
      })
      await answer.promise
    })
    expect(screen.getByRole('button', { name: /Failed to start/ })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
    // Cada assinatura recebe o próprio resultado final, em qualquer ordem.
    act(() => {
      expect(ends[1]?.end(-32013)).toBe(true)
      expect(ends[0]?.end(-32013)).toBe(true)
    })
    expect(screen.getByRole('button', { name: /Closing/ })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
  })

  it('shows a new session that reuses the id of a closed one', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    const { rerender } = await renderClosing(client, ends, ['session-a', 'session-a'], [0])
    fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
    await waitFor(() => {
      expect(screen.getByText('No sessions.')).toBeInTheDocument()
    })
    act(() => {
      expect(ends[1]?.end(-32013)).toBe(true)
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    rerender(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live sessionStreams={['session/session-a']} />
      </I18nContext>,
    )
    act(() => {
      created(client, 'session-a', 'Session A again')
    })
    expect(screen.getByRole('button', { name: /Session A again/ })).toHaveTextContent('Active')
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
  })

  describe('with a controlled clock', () => {
    afterEach(() => {
      vi.useRealTimers()
    })

    const closes = (send: { mock: { calls: [CommandRequestV1][] } }) =>
      send.mock.calls.map(([command]) => command).filter((c) => c.method === 'session.close')

    it('completes a close confirmed after the deadline without a stale warning', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await renderClosing(client, ends, ['session-a'], [0])
      const answer = deferred()
      const send = vi.spyOn(client, 'send').mockImplementation(() => answer.promise)
      fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
      await act(() => vi.advanceTimersByTimeAsync(50))
      expect(screen.getByRole('alert')).toBeInTheDocument()
      expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
      await act(async () => {
        answer.resolve(accepted(closes(send)[0]))
        await Promise.resolve()
      })
      expect(screen.getByText('No sessions.')).toBeInTheDocument()
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    })

    it('reuses the key and ignores a stale refusal after the retry confirms', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await renderClosing(client, ends, ['session-a'], [0])
      const answers = [deferred(), deferred()]
      let call = 0
      const send = vi
        .spyOn(client, 'send')
        .mockImplementation(() => (answers[call++] ?? deferred()).promise)
      fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
      await act(() => vi.advanceTimersByTimeAsync(50))
      fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
      const [first, retry] = closes(send)
      expect(retry?.params._meta.idempotency_key).toBe(first?.params._meta.idempotency_key)
      expect(retry?.id).not.toBe(first?.id)
      await act(async () => {
        answers[1]?.resolve(accepted(retry))
        await Promise.resolve()
      })
      expect(screen.getByText('No sessions.')).toBeInTheDocument()
      await act(async () => {
        answers[0]?.resolve(refusal(first))
        await vi.advanceTimersByTimeAsync(100)
      })
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
      expect(screen.getByText('No sessions.')).toBeInTheDocument()
    })

    it('ignores a stale refusal while a retry is pending', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await renderClosing(client, ends, ['session-a'], [0])
      const firstAnswer = deferred()
      const retryAnswer = deferred()
      const send = vi
        .spyOn(client, 'send')
        .mockReturnValueOnce(firstAnswer.promise)
        .mockReturnValueOnce(retryAnswer.promise)
      const close = screen.getByRole('button', { name: 'Close session' })
      fireEvent.click(close)
      await act(() => vi.advanceTimersByTimeAsync(50))
      fireEvent.click(close)
      const [first, retry] = closes(send)
      await act(async () => {
        firstAnswer.resolve(refusal(first))
        await firstAnswer.promise
      })
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
      expect(close).toBeEnabled()
      expect(close).toHaveAttribute('aria-disabled', 'true')
      await act(async () => {
        retryAnswer.resolve(accepted(retry))
        await retryAnswer.promise
      })
      expect(screen.getByText('No sessions.')).toBeInTheDocument()
    })

    it('preserves another session warning when closing succeeds', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await renderClosing(client, ends, ['session-a', 'session-b'], [0, 1])
      const answerA = deferred()
      const answerB = deferred()
      const send = vi
        .spyOn(client, 'send')
        .mockReturnValueOnce(answerA.promise)
        .mockReturnValueOnce(answerB.promise)
      fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
      await act(() => vi.advanceTimersByTimeAsync(50))
      expect(screen.getByRole('alert')).toHaveTextContent('Could not close Session A.')
      fireEvent.click(screen.getByRole('button', { name: /Session B/ }))
      fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
      expect(screen.getByRole('alert')).toHaveTextContent('Could not close Session A.')
      await act(() => vi.advanceTimersByTimeAsync(50))
      await act(async () => {
        answerB.resolve(accepted(closes(send)[1]))
        await answerB.promise
      })
      expect(screen.queryByRole('button', { name: /Session B/ })).not.toBeInTheDocument()
      expect(screen.getByRole('alert')).toHaveTextContent('Could not close Session A.')
      await act(async () => {
        answerA.resolve(accepted(closes(send)[0]))
        await answerA.promise
      })
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    })

    it('sends one close per session while it waits and keeps other sessions closable', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await renderClosing(client, ends, ['session-a', 'session-b'], [0, 1])
      const send = vi.spyOn(client, 'send').mockImplementation(() => new Promise(() => undefined))
      const closeA = screen.getByRole('button', { name: 'Close session' })
      // Os dois cliques chegam antes de a tela atualizar o botão.
      act(() => {
        closeA.click()
        closeA.click()
      })
      fireEvent.click(screen.getByRole('button', { name: /Session B/ }))
      const closeB = screen.getByRole('button', { name: 'Close session' })
      expect(closeB).toBeEnabled()
      fireEvent.click(closeB)
      expect(closes(send).map((c) => c.params.session_id)).toEqual(['session-a', 'session-b'])
      await act(() => vi.advanceTimersByTimeAsync(50))
      expect(screen.getByRole('alert')).toHaveTextContent('Could not close Session A.')
      fireEvent.click(screen.getByRole('button', { name: /Session A/ }))
      expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
    })

    it('keeps focus on another session when a pending close completes', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const client = createFakeCoreClient(CATALOG)
      const { ends } = trackSubscriptions(client)
      await renderClosing(client, ends, ['session-a', 'session-b'], [0, 1])
      const answer = deferred()
      const send = vi.spyOn(client, 'send').mockImplementation(() => answer.promise)
      fireEvent.click(screen.getByRole('button', { name: 'Close session' }))
      fireEvent.click(screen.getByRole('button', { name: /Session B/ }))
      const closeB = screen.getByRole('button', { name: 'Close session' })
      closeB.focus()
      await act(async () => {
        answer.resolve(accepted(closes(send)[0]))
        await Promise.resolve()
      })
      expect(screen.queryByRole('button', { name: /Session A/ })).not.toBeInTheDocument()
      expect(document.activeElement).toBe(closeB)
    })
  })

  it('moves focus to the terminal when the focused sidebar session exits', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    await renderClosing(client, ends, ['session-a'], [])
    screen.getByRole('button', { name: /Session A/ }).focus()
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.ended:1',
        stream: 'session/session-a',
        data: { session_id: 'session-a', reason: 'exit', exit_code: 0 },
      })
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    expect(document.activeElement).toBe(document.getElementById('terminal'))
  })

  it('announces the notice in a live region and moves focus after closing', async () => {
    const client = createFakeCoreClient(CATALOG)
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live sessionStreams={['session/session-a']} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(client.getState()).toBe('connected')
    })
    const region = screen.getByRole('status', { name: 'Session state' })
    expect(region).toBeEmptyDOMElement()
    act(() => {
      created(client, 'session-a', 'Session A')
      client.end('session/session-a', -32013)
    })
    expect(screen.getByRole('status', { name: 'Session state' })).toBe(region)
    expect(region).toHaveTextContent(t('session.notice.closing'))
    const button = screen.getByRole('button', { name: 'Close session' })
    expect(region).not.toContainElement(button)
    button.focus()
    fireEvent.click(button)
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
    })
    expect(document.activeElement).toBe(document.getElementById('terminal'))
    expect(region).toBeEmptyDOMElement()
  })

  it('shows a session that timed out while starting', async () => {
    const client = createFakeCoreClient(CATALOG)
    vi.spyOn(client, 'send').mockImplementation((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -32014, message: 'session setup failed' },
      }),
    )
    const t = createTranslator('pt-BR')
    render(
      <I18nContext value={t}>
        <App client={client} live harnesses={['claude']} />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Abrir claude' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    expect(await screen.findByText(t('session.notice.setupFailed'))).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /Falhou ao iniciar/ })).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})

describe('session streams across connections', () => {
  it('subscribes the session streams again after a reconnect the screen did not see', async () => {
    const { client, reconnect } = quietReconnect()
    const t = createTranslator('en')
    render(
      <I18nContext value={t}>
        <App client={client} live sessionStreams={['session/session-a']} />
      </I18nContext>,
    )
    await screen.findByRole('button', { name: 'Open claude' })
    await act(async () => {
      await reconnect()
    })
    act(() => {
      for (const draft of sampleSessionEvents(t)) {
        if (draft.stream === 'session/session-a') client.emit(draft)
      }
    })
    expect(
      screen.getByRole('region', { name: t('terminal.label', { name: t('sample.session.a') }) }),
    ).toBeInTheDocument()
  })
  /** Abre uma sessão pelo botão e entrega o evento de criação dela. */
  async function openSession(client: FakeCoreClient) {
    const send = vi.spyOn(client, 'send')
    const view = render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    const button = await screen.findByRole('button', { name: 'Open claude' })
    await waitFor(() => {
      expect(button).toBeEnabled()
    })
    fireEvent.click(button)
    await waitFor(() => {
      expect(button).toHaveAttribute('aria-disabled', 'false')
    })
    const opened = send.mock.calls.find(([command]) => command.method === 'session.open')
    const id = opened?.[0].params.session_id as string
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.created:1',
        stream: `session/${id}`,
        data: { session_id: id, harness: 'claude', display_name: 'Opened here' },
      })
    })
    const emitActivity = (activity: 'active' | 'idle') =>
      client.emit({
        type: 'urn:ads:event:session.activity_changed:1',
        stream: `session/${id}`,
        data: { session_id: id, activity },
      })
    const emitEnded = () =>
      client.emit({
        type: 'urn:ads:event:session.ended:1',
        stream: `session/${id}`,
        data: { session_id: id, reason: 'exit', exit_code: 0 },
      })
    return { ...view, id, emitActivity, emitEnded }
  }

  const drop = (client: FakeCoreClient) => {
    act(() => {
      client.disconnect()
    })
  }

  const comeBack = (client: FakeCoreClient) =>
    act(async () => {
      await client.connect()
    })

  it('keeps receiving the events of a session opened here after a reconnect', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { emitActivity, emitEnded } = await openSession(client)
    for (const activity of ['idle', 'active'] as const) {
      drop(client)
      await comeBack(client)
      act(() => {
        emitActivity(activity)
      })
      expect(screen.getAllByRole('button', { name: /Opened here/ })).toHaveLength(1)
      expect(screen.getByRole('button', { name: /Opened here/ })).toHaveTextContent(
        activity === 'idle' ? 'Idle' : 'Active',
      )
    }
    act(() => {
      emitEnded()
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
  })

  it('follows a session opened here after a reconnect the screen did not see', async () => {
    const { client, reconnect } = quietReconnect()
    const { emitEnded } = await openSession(client)
    await act(async () => {
      await reconnect()
    })
    act(() => {
      emitEnded()
    })
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
  })

  it('removes a session that ended while the connection was down, without repeating events', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { id, emitActivity, emitEnded } = await openSession(client)
    drop(client)
    emitActivity('idle')
    emitEnded()
    const subscribe = vi.spyOn(client, 'subscribe')
    await comeBack(client)
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
    expect(screen.getByText('Opened here: session ended.')).toBeInTheDocument()

    // Encerrada, a sessão não é assinada outra vez nem volta pela repetição dos eventos.
    subscribe.mockClear()
    drop(client)
    await comeBack(client)
    expect(subscribe.mock.calls.filter(([stream]) => stream === `session/${id}`)).toEqual([])
    expect(screen.getByText('No sessions.')).toBeInTheDocument()
  })

  it('keeps a session closable when its events are gone after a reconnect', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { id } = await openSession(client)
    drop(client)
    await comeBack(client)
    act(() => {
      client.end(`session/${id}`, -32004)
    })
    expect(screen.getByRole('button', { name: /Opened here/ })).toHaveTextContent('Ended')
    const close = screen.getByRole('button', { name: 'Close session' })
    const send = vi.spyOn(client, 'send').mockImplementationOnce((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -32603, message: 'service unavailable' },
      }),
    )
    fireEvent.click(close)
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not close Opened here.')

    // O núcleo já não conhece a sessão: não há mais o que fechar.
    send.mockImplementationOnce((command) =>
      Promise.resolve({
        jsonrpc: '2.0',
        id: command.id,
        error: { code: -32602, message: 'unknown session' },
      }),
    )
    fireEvent.click(close)
    expect(await screen.findByText('No sessions.')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  /** Como o cliente real diante de um buraco na sequência: a próxima assinatura de sessão encerra a conexão. */
  function dropOnNextSubscription(client: FakeCoreClient) {
    const original = client.subscribe.bind(client)
    const followed: string[] = []
    let armed = true
    vi.spyOn(client, 'subscribe').mockImplementation((stream, afterSeq, onEvent, onEnd) => {
      const stop = original(stream, afterSeq, onEvent, onEnd)
      // Só a lista de sessões informa `onEnd`; o terminal confere a conexão por conta própria.
      if (!onEnd) return stop
      followed.push(stream)
      if (armed) {
        armed = false
        client.disconnect()
      }
      return stop
    })
    return followed
  }

  it('follows every opened session again after a subscription ends the connection', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { id: first } = await openSession(client)
    const send = vi.spyOn(client, 'send')
    const button = screen.getByRole('button', { name: 'Open claude' })
    fireEvent.click(button)
    await waitFor(() => {
      expect(button).toHaveAttribute('aria-disabled', 'false')
    })
    const opened = send.mock.calls.filter(([command]) => command.method === 'session.open')
    const streams = opened.map(([command]) => `session/${command.params.session_id as string}`)
    expect(streams).toHaveLength(2)
    expect(streams[0]).toBe(`session/${first}`)
    drop(client)
    const followed = dropOnNextSubscription(client)
    await comeBack(client)
    expect(client.getState()).toBe('disconnected')
    expect(followed).toEqual([streams[0]])
    expect(screen.getByRole('button', { name: /Opened here/ })).toHaveTextContent('No connection')

    followed.length = 0
    await comeBack(client)
    expect(followed).toEqual(streams)
    expect(screen.getByRole('button', { name: /Opened here/ })).toHaveTextContent('Active')
  })

  it('follows every configured stream again after a subscription ends the connection', async () => {
    const client = createFakeCoreClient(CATALOG)
    const streams = ['session/session-a', 'session/session-b']
    const followed = dropOnNextSubscription(client)
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live sessionStreams={streams} />
      </I18nContext>,
    )
    await waitFor(() => {
      expect(followed).toEqual([streams[0]])
    })
    expect(client.getState()).toBe('disconnected')
    expect(screen.getByText('No sessions.')).toBeInTheDocument()

    followed.length = 0
    await comeBack(client)
    expect(followed).toEqual(streams)
  })

  /** Uma sessão aberta aqui com fim não confirmado, cujo fluxo passa a ser também configurado. */
  async function configureUnconfirmed(closeFirst: boolean) {
    const client = createFakeCoreClient(CATALOG)
    const { id, rerender } = await openSession(client)
    drop(client)
    await comeBack(client)
    act(() => {
      client.end(`session/${id}`, -32004)
    })
    const close = screen.getByRole('button', { name: 'Close session' })
    if (closeFirst) {
      fireEvent.click(close)
      expect(await screen.findByText('No sessions.')).toBeInTheDocument()
    }
    rerender(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live sessionStreams={[`session/${id}`]} />
      </I18nContext>,
    )
    return { client, id }
  }

  it('forgets an unconfirmed end once its session is closed', async () => {
    const { client, id } = await configureUnconfirmed(true)
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.created:1',
        stream: `session/${id}`,
        data: { session_id: id, harness: 'claude', display_name: 'Same id' },
      })
    })
    expect(screen.getByRole('button', { name: /Same id/ })).toHaveTextContent('Active')
    act(() => {
      client.end(`session/${id}`, -32004)
    })
    expect(screen.getByRole('button', { name: /Same id/ })).toHaveTextContent('Ended')
    expect(screen.queryByRole('button', { name: 'Close session' })).not.toBeInTheDocument()
  })

  it('keeps an unconfirmed end closable when another subscription of it ends', async () => {
    const { client, id } = await configureUnconfirmed(false)
    act(() => {
      client.end(`session/${id}`, -32004)
    })
    expect(screen.getByRole('button', { name: /Opened here/ })).toHaveTextContent('Ended')
    expect(screen.getByRole('button', { name: 'Close session' })).toBeEnabled()
  })

  it('stops following the opened sessions when the screen goes away', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { id, unmount } = await openSession(client)
    unmount()
    const subscribe = vi.spyOn(client, 'subscribe')
    await client.connect()
    expect(subscribe.mock.calls.filter(([stream]) => stream === `session/${id}`)).toEqual([])
  })

  it.each([
    ['en', 'Active', 'No connection'],
    ['pt-BR', 'Ativa', 'Sem conexão'],
  ] as const)(
    'does not present a session as active while disconnected (%s)',
    async (locale, active, unknown) => {
      const client = createFakeCoreClient(CATALOG)
      render(
        <I18nContext value={createTranslator(locale)}>
          <App client={client} live sessionStreams={['session/session-a']} />
        </I18nContext>,
      )
      await waitFor(() => {
        expect(client.getState()).toBe('connected')
      })
      act(() => {
        client.emit({
          type: 'urn:ads:event:session.created:1',
          stream: 'session/session-a',
          data: { session_id: 'session-a', harness: 'claude', display_name: 'Kept' },
        })
      })
      const session = screen.getByRole('button', { name: /Kept/ })
      expect(session).toHaveTextContent(active)
      drop(client)
      expect(session).toHaveTextContent(unknown)
      expect(screen.queryByText(active)).not.toBeInTheDocument()
      await comeBack(client)
      expect(session).toHaveTextContent(active)
    },
  )

  it.each([
    ['en', 'No tasks.', 'Task inbox'],
    ['pt-BR', 'Nenhuma tarefa.', 'Caixa de tarefas'],
  ] as const)('does not claim there are no tasks (%s)', async (locale, empty, heading) => {
    const client = createFakeCoreClient(CATALOG)
    const t = createTranslator(locale)
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    expect(await screen.findByText(t('queue.heading'))).toBeInTheDocument()
    expect(screen.queryByText(empty)).not.toBeInTheDocument()
    expect(screen.queryByText(heading)).not.toBeInTheDocument()
  })

  it('does not open from a button of a connection that was already replaced', async () => {
    const { client, reconnect } = quietReconnect()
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
    const subscribe = vi.spyOn(client, 'subscribe')
    const send = vi.spyOn(client, 'send')
    await reconnect(false)
    fireEvent.click(button)
    await act(async () => {
      await Promise.resolve()
    })
    expect(subscribe).not.toHaveBeenCalled()
    expect(send).not.toHaveBeenCalled()
  })
})

describe('usage panel', () => {
  const result = {
    tools: [
      {
        harness: 'claude',
        profiles: [
          {
            account_alias: 'acct-01',
            logged_in: true,
            quota: { five_hour_pct: 25, weekly_pct: null },
          },
        ],
      },
    ],
    budget: {
      month: '2026-12',
      enabled: true,
      monthly_cap_micro_usd: 5_000_000,
      spent_micro_usd: 0,
    },
  }

  function withUsage(reply: (command: CommandRequestV1) => unknown) {
    const base = createFakeCoreClient(CATALOG)
    return {
      ...base,
      send: (command: CommandRequestV1) =>
        command.method === 'usage.get'
          ? Promise.resolve(reply(command) as CommandResponseV2)
          : base.send(command),
    }
  }

  async function openPanel() {
    fireEvent.click(await screen.findByText('Usage and accounts'))
  }

  it('replaces the connected notice with the usage the core serves', async () => {
    const client = withUsage((command) => ({ jsonrpc: '2.0', id: command.id, result }))
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    expect(await screen.findByText('25% observed usage · 75% quota remaining')).toBeVisible()
    expect(screen.getByText('Spend for 2026-12 — $0.00 of $5.00')).toBeVisible()
    expect(screen.queryByText(/not yet available from the local API/)).toBeNull()
  })

  it('keeps the unavailable notice when the core refuses the command', async () => {
    const client = withUsage((command) => ({
      jsonrpc: '2.0',
      id: command.id,
      error: { code: -32601, message: 'method not found' },
    }))
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    expect(await screen.findByText(/not yet available from the local API/)).toBeVisible()
  })

  /** Cliente cujas respostas de `usage.get` o teste entrega, na ordem dos pedidos. */
  function withPendingUsage() {
    const base = createFakeCoreClient(CATALOG)
    const queries: {
      answer: (reply: object) => Promise<void>
      reject: () => Promise<void>
    }[] = []
    const client: FakeCoreClient = {
      ...base,
      send: (command) => {
        if (command.method !== 'usage.get') return base.send(command)
        return new Promise((resolve, reject) => {
          queries.push({
            answer: (reply) =>
              act(async () => {
                resolve({ jsonrpc: '2.0', id: command.id, ...reply })
                await Promise.resolve()
              }),
            reject: () =>
              act(async () => {
                reject(new Error('lost'))
                await Promise.resolve()
              }),
          })
        })
      },
    }
    return { client, queries }
  }

  const served = '25% observed usage · 75% quota remaining'

  it.each(['en', 'pt-BR'] as const)(
    'tells a pending and a failed usage query apart from an unsupported one (%s)',
    async (locale) => {
      const { client, queries } = withPendingUsage()
      const t = createTranslator(locale)
      render(
        <I18nContext value={t}>
          <App client={client} live />
        </I18nContext>,
      )
      await screen.findByText(t('queue.heading'))
      fireEvent.click(screen.getByText(t('usage.heading')))
      const panel = within(screen.getByRole('region', { name: t('usage.heading') }))
      await waitFor(() => {
        expect(queries).toHaveLength(1)
      })
      expect(panel.getByText(t('controls.loading'))).toBeVisible()
      expect(panel.queryByText(t('usage.unavailable'))).toBeNull()

      await queries[0]?.reject()
      expect(panel.getByText(t('controls.failed'))).toBeVisible()
      expect(panel.queryByText(t('controls.loading'))).toBeNull()
      expect(panel.queryByText(t('usage.unavailable'))).toBeNull()
    },
  )

  it('shows the failure text when the core refuses with another error', async () => {
    const { client, queries } = withPendingUsage()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(1)
    })
    await queries[0]?.answer({ error: { code: -32603, message: 'service unavailable' } })
    expect(screen.getByText('Could not complete the request.')).toBeVisible()
    expect(screen.queryByText(/not yet available from the local API/)).toBeNull()
  })

  it('keeps the previous usage and says a new query is running when reopened', async () => {
    const { client, queries } = withPendingUsage()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(1)
    })
    await queries[0]?.answer({ result })
    expect(screen.getByText(served)).toBeVisible()
    expect(screen.queryByText('Contacting the core…')).toBeNull()

    await openPanel()
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(2)
    })
    expect(screen.getByText(served)).toBeVisible()
    expect(screen.getByText('Contacting the core…')).toBeVisible()
    await queries[1]?.answer({ result })
    expect(screen.queryByText('Contacting the core…')).toBeNull()
  })

  it('does not blame the local API while disconnected', async () => {
    const { client, queries } = withPendingUsage()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(1)
    })
    await queries[0]?.answer({ result })
    act(() => {
      client.disconnect()
    })
    expect(screen.getByText('Could not complete the request.')).toBeVisible()
    expect(screen.queryByText(served)).toBeNull()
    expect(screen.queryByText(/not yet available from the local API/)).toBeNull()
  })
})

describe('typing stays in the chosen terminal', () => {
  function created(client: FakeCoreClient, id: string, name: string) {
    client.emit({
      type: 'urn:ads:event:session.created:1',
      stream: `session/${id}`,
      data: { session_id: id, harness: 'claude', display_name: name },
    })
  }

  function exited(client: FakeCoreClient, id: string) {
    client.emit({
      type: 'urn:ads:event:session.ended:1',
      stream: `session/${id}`,
      data: { session_id: id, reason: 'exit', exit_code: 0 },
    })
  }

  const region = (name: string) =>
    screen.getByRole('region', { name: `Terminal of session ${name}` })

  const input = () => {
    const textarea = document.querySelector<HTMLTextAreaElement>('.xterm-helper-textarea')
    if (!textarea) throw new Error('missing terminal input')
    return textarea
  }

  const main = () => screen.getByRole('main')

  async function renderTwo(props: Partial<Parameters<typeof App>[0]> = {}) {
    const client = createFakeCoreClient(CATALOG)
    const send = vi.spyOn(client, 'send')
    render(
      <I18nContext value={createTranslator('en')}>
        <App
          client={client}
          live
          sessionStreams={['session/session-a', 'session/session-b']}
          {...props}
        />
      </I18nContext>,
    )
    const open = await screen.findByRole('button', { name: 'Open claude' })
    act(() => {
      created(client, 'session-a', 'Session A')
      created(client, 'session-b', 'Session B')
    })
    const writes = () =>
      send.mock.calls.map(([command]) => command).filter((c) => c.method === 'session.write')
    return { client, send, open, writes }
  }

  function choose(name: RegExp) {
    fireEvent.click(screen.getByRole('button', { name }))
  }

  function typeKeys() {
    const target = document.activeElement ?? document.body
    fireEvent.keyDown(target, { key: 'Enter', keyCode: 13 })
    fireEvent.keyDown(target, { key: 'c', keyCode: 67, ctrlKey: true })
  }

  it('does not focus a session nobody chose', async () => {
    await renderTwo()
    expect(region('Session A')).toBeInTheDocument()
    expect(input()).not.toHaveFocus()
  })

  it('focuses the terminal of a session chosen while it was only the fallback', async () => {
    await renderTwo()
    choose(/Session A/)
    expect(input()).toHaveFocus()
  })

  it('moves the focus to the main area and sends nothing when the chosen session ends', async () => {
    const { client, writes } = await renderTwo()
    choose(/Session B/)
    expect(input()).toHaveFocus()
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.output:1',
        stream: 'session/session-b',
        // Asks the terminal to report focus changes as input.
        data: { session_id: 'session-b', offset: 0, length: 8, payload: btoa('\x1b[?1004h') },
      })
    })
    // The terminal confirms the mode by reporting that it has the focus now.
    await waitFor(() => {
      expect(writes()).toHaveLength(1)
    })
    act(() => {
      exited(client, 'session-b')
      typeKeys()
    })
    expect(region('Session A')).toBeInTheDocument()
    expect(main()).toHaveFocus()
    expect(screen.getByRole('status', { name: 'Session state' })).toHaveTextContent(
      'Session B: session ended.',
    )
    typeKeys()
    await act(() => Promise.resolve())
    expect(writes()).toHaveLength(1)
  })

  it('drops the end notice once a session is chosen', async () => {
    const { client } = await renderTwo()
    choose(/Session B/)
    act(() => {
      exited(client, 'session-b')
    })
    choose(/Session A/)
    expect(input()).toHaveFocus()
    expect(screen.getByRole('status', { name: 'Session state' })).toBeEmptyDOMElement()
  })

  it('treats typing in the fallback terminal as choosing it', async () => {
    const { client } = await renderTwo()
    act(() => {
      input().focus()
    })
    act(() => {
      exited(client, 'session-a')
    })
    expect(region('Session B')).toBeInTheDocument()
    expect(main()).toHaveFocus()
  })

  it('leaves the focus alone when it is outside the session that ended', async () => {
    const { client, open } = await renderTwo()
    choose(/Session B/)
    open.focus()
    act(() => {
      exited(client, 'session-b')
    })
    expect(open).toHaveFocus()
  })

  async function openPending() {
    const view = await renderTwo()
    choose(/Session B/)
    const answer = deferred<CommandResponseV2>()
    view.send.mockReturnValueOnce(answer.promise)
    act(() => {
      view.open.focus()
    })
    fireEvent.click(view.open)
    const command = view.send.mock.calls.at(-1)?.[0]
    const id = command?.params.session_id as string
    const settle = (response: Partial<CommandResponseV2>) =>
      act(async () => {
        answer.resolve({ jsonrpc: '2.0', id: command?.id, ...response } as CommandResponseV2)
        await answer.promise
      })
    return { ...view, id, settle }
  }

  it('keeps the previous choice while a session opens, then focuses the new one', async () => {
    const { client, id, settle } = await openPending()
    expect(region('Session B')).toBeInTheDocument()
    expect(input()).not.toHaveFocus()
    await settle({ result: { accepted: true, replayed: false } })
    expect(region('Session B')).toBeInTheDocument()
    act(() => {
      created(client, id, 'Session C')
    })
    expect(region('Session C')).toBeInTheDocument()
    expect(input()).toHaveFocus()
  })

  it('keeps the previous choice when the open is refused', async () => {
    const { settle } = await openPending()
    await settle({ error: { code: -1, message: 'refused' } })
    expect(region('Session B')).toBeInTheDocument()
  })

  it('does not take over a terminal the user went back to while a session opened', async () => {
    const { client, id, settle } = await openPending()
    act(() => {
      input().focus()
    })
    const typing = input()
    await settle({ result: { accepted: true, replayed: false } })
    act(() => {
      created(client, id, 'Session C')
    })
    expect(region('Session B')).toBeInTheDocument()
    expect(typing).toHaveFocus()
    expect(screen.getByRole('button', { name: /Session C/ })).toBeInTheDocument()
  })

  it.each([
    [undefined, { key: 'X', keyCode: 88, ctrlKey: true, shiftKey: true }],
    ['Alt+F6', { key: 'F6', keyCode: 117, altKey: true }],
  ])('leaves the terminal for the main area with the key %s', async (leaveKey, event) => {
    const { writes } = await renderTwo(leaveKey === undefined ? {} : { leaveKey })
    choose(/Session B/)
    expect(fireEvent.keyDown(input(), event)).toBe(false)
    expect(main()).toHaveFocus()
    await act(() => Promise.resolve())
    expect(writes()).toEqual([])
  })
})
