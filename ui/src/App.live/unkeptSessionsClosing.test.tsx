import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createFakeCoreClient, type CommandRequestV1, type CommandResponseV2 } from '../api'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { spyOnSend } from '../test/send'
import { accepted, CATALOG, created, renderClosing, trackSubscriptions } from './helpers'

describe('sessions the core cannot keep', () => {
  function deferred() {
    let resolve: (response: CommandResponseV2) => void = () => undefined
    const promise = new Promise<CommandResponseV2>((done) => {
      resolve = done
    })
    return { promise, resolve }
  }

  const refusal = (command: CommandRequestV1 | undefined): CommandResponseV2 => ({
    jsonrpc: '2.0',
    id: command?.id ?? '',
    error: { code: -32603, message: 'service unavailable' },
  })

  it('offers cleanup of a failed setup whose stream is also configured', async () => {
    const client = createFakeCoreClient(CATALOG)
    const { ends } = trackSubscriptions(client)
    const t = createTranslator('en')
    const answer = deferred()
    const send = spyOnSend(client).mockReturnValue(answer.promise)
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
      const send = spyOnSend(client).mockImplementation(() => answer.promise)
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
      const send = spyOnSend(client).mockImplementation(
        () => (answers[call++] ?? deferred()).promise,
      )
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
      const send = spyOnSend(client)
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
      const send = spyOnSend(client)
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
      const send = spyOnSend(client).mockImplementation(() => new Promise(() => undefined))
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
      const send = spyOnSend(client).mockImplementation(() => answer.promise)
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
    spyOnSend(client).mockImplementation((command) =>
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
