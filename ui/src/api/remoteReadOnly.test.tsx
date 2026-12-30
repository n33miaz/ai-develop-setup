import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { REMOTE_ORIGIN_REFUSED } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { App } from '../App'
import { createTranslator, I18nContext, type Locale } from '../i18n'
import { newCommand } from './command'
import { createFakeCoreClient } from './fake'
import { readOnlyRemoteClient } from './remoteReadOnly'

async function connected() {
  const core = createFakeCoreClient({ harnesses: ['tool-a'], workdir_aliases: ['docs'] })
  const send = vi.spyOn(core, 'send')
  const client = readOnlyRemoteClient(core)
  await client.connect()
  return { client, send }
}

describe('read-only remote client', () => {
  it.each(['inbox.get', 'usage.get', 'queue.get', 'queue.configured', 'approval.list'])(
    'forwards the query %s',
    async (method) => {
      const { client, send } = await connected()
      const command = newCommand(method)
      await client.send(command)
      expect(send).toHaveBeenCalledExactlyOnceWith(command)
    },
  )

  it.each([
    'approval.answer',
    'organize.apply',
    'organize.plan',
    'queue.add',
    'queue.create',
    'queue.start',
    'queue.stop',
    'session.close',
    'session.open',
    'session.resize',
    'session.write',
    'future.method',
  ])('refuses %s without sending it', async (method) => {
    const { client, send } = await connected()
    const command = newCommand(method)
    await expect(client.send(command)).resolves.toMatchObject({
      id: command.id,
      error: { code: REMOTE_ORIGIN_REFUSED },
    })
    expect(send).not.toHaveBeenCalled()
  })

  it.each<[Locale, string, string]>([
    ['en', 'Open tool-a', 'Could not execute the session command.'],
    ['pt-BR', 'Abrir tool-a', 'Não foi possível executar o comando da sessão.'],
  ])('keeps the app from opening a session (%s)', async (locale, button, notice) => {
    const { client, send } = await connected()
    const t = createTranslator(locale)
    render(
      <I18nContext value={t}>
        <App client={client} live />
      </I18nContext>,
    )
    await userEvent.click(await screen.findByRole('button', { name: button }))
    expect(await screen.findByText(notice, { exact: false })).toBeVisible()
    expect(send.mock.calls.map(([command]) => command.method)).not.toContain('session.open')
  })
})
