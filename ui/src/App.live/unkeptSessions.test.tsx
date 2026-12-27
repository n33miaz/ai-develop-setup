import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import {
  CoreClientError,
  createFakeCoreClient,
  type CommandRequestV1,
  type CommandResponseV2,
  type FakeCoreClient,
} from '../api'
import { isLocalCommand } from '../api/wire'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { spyOnSend } from '../test/send'
import {
  accepted,
  CATALOG,
  created,
  exited,
  quietReconnect,
  renderClosing,
  trackSubscriptions,
} from './helpers'

describe('sessions the core cannot keep', () => {
  it('shows a pending close and sends session.close from its button', async () => {
    const client = createFakeCoreClient(CATALOG)
    const send = spyOnSend(client)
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
    spyOnSend(client).mockImplementation((command) =>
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
    spyOnSend(client).mockImplementation((command) =>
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
    spyOnSend(client).mockImplementation((command) =>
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

  async function openWith(
    client: FakeCoreClient,
    answer: (command: CommandRequestV1) => Promise<CommandResponseV2>,
    t = createTranslator('en'),
    props: Partial<Parameters<typeof App>[0]> = {},
  ) {
    const send = spyOnSend(client).mockImplementation(answer)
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
    spyOnSend(client)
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
    spyOnSend(client).mockImplementation((command) => refused(command, -32602))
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
})
