import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { createFakeCoreClient, type FakeCoreClient } from '../api'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { sampleSessionEvents } from '../sample/data'
import { spyOnSend } from '../test/send'
import { CATALOG, quietReconnect } from './helpers'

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
    const send = spyOnSend(client)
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
    const send = spyOnSend(client).mockImplementationOnce((command) =>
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
    const send = spyOnSend(client)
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
    const send = spyOnSend(client)
    await reconnect(false)
    fireEvent.click(button)
    await act(async () => {
      await Promise.resolve()
    })
    expect(subscribe).not.toHaveBeenCalled()
    expect(send).not.toHaveBeenCalled()
  })
})
