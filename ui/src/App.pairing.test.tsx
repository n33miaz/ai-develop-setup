import { act, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { App } from './App'
import { createTranslator, I18nContext, type Locale } from './i18n'
import { createFakeCoreClient } from './api'

function setNetwork(online: boolean) {
  vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(online)
  act(() => {
    window.dispatchEvent(new Event(online ? 'online' : 'offline'))
  })
}

afterEach(() => {
  vi.restoreAllMocks()
})

describe('App: remote access', () => {
  it.each<[Locale, string, string, string]>([
    [
      'en',
      'Remote access',
      'Pairing with the PC is not available yet.',
      'This device has no network connection.',
    ],
    [
      'pt-BR',
      'Acesso remoto',
      'O pareamento com o PC ainda não está disponível.',
      'Este aparelho está sem rede.',
    ],
  ])(
    'says pairing is unavailable and follows the network (%s)',
    async (locale, heading, unavailable, noNetwork) => {
      render(
        <I18nContext value={createTranslator(locale)}>
          <App client={createFakeCoreClient()} />
        </I18nContext>,
      )
      await userEvent.click(screen.getByText(heading, { selector: 'summary' }))
      const panel = within(screen.getByRole('region', { name: heading }))
      expect(panel.getByText(unavailable)).toBeVisible()
      expect(panel.queryByRole('textbox')).toBeNull()
      expect(panel.queryByRole('button')).toBeNull()
      expect(panel.queryByText(noNetwork)).toBeNull()

      setNetwork(false)
      expect(panel.getByRole('status')).toHaveTextContent(noNetwork)

      setNetwork(true)
      expect(panel.queryByText(noNetwork)).toBeNull()
    },
  )
})
