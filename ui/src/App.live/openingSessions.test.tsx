import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { createFakeCoreClient } from '../api'
import { isLocalCommand } from '../api/wire'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { spyOnSend } from '../test/send'
import { CATALOG } from './helpers'

describe('opening sessions', () => {
  it('opens a schema-valid session and observes creation after the response', async () => {
    const client = createFakeCoreClient(CATALOG)
    const send = spyOnSend(client).mockImplementation((command) => {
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
    spyOnSend(client).mockImplementation((command) =>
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
    const send = spyOnSend(client).mockImplementation(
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
