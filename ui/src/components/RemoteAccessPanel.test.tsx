import { act, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext, type Locale } from '../i18n'
import { RemoteAccessPanel } from './RemoteAccessPanel'

const originalOnline = navigator.onLine

function setOnline(online: boolean) {
  Object.defineProperty(navigator, 'onLine', { configurable: true, value: online })
}

function setup(locale: Locale = 'en') {
  return render(
    <I18nContext value={createTranslator(locale)}>
      <RemoteAccessPanel />
    </I18nContext>,
  )
}

afterEach(() => {
  setOnline(originalOnline)
  vi.restoreAllMocks()
})

describe('RemoteAccessPanel', () => {
  it.each<[Locale, string, string]>([
    ['en', 'Remote access', 'Pairing with the PC is not available yet.'],
    ['pt-BR', 'Acesso remoto', 'O pareamento com o PC ainda não está disponível.'],
  ])('renders the unavailable pairing state in %s', (locale, heading, unavailable) => {
    setup(locale)

    expect(screen.getByText(heading)).toBeInTheDocument()
    expect(screen.getByText(unavailable)).toBeInTheDocument()
  })

  it('reflects navigator.onLine on mount and tracks network events', async () => {
    setOnline(false)
    setup()

    expect(screen.getByRole('status')).toHaveTextContent('This device has no network connection.')
    expect(screen.getByRole('region', { name: 'Remote access' })).toHaveAttribute(
      'data-online',
      'false',
    )

    setOnline(true)
    await act(() => window.dispatchEvent(new Event('online')))

    expect(screen.queryByRole('status')).toBeNull()
    expect(screen.getByRole('region', { name: 'Remote access' })).toHaveAttribute(
      'data-online',
      'true',
    )

    setOnline(false)
    await act(() => window.dispatchEvent(new Event('offline')))

    expect(screen.getByRole('status')).toHaveTextContent('This device has no network connection.')
  })

  it('removes online and offline listeners on unmount', () => {
    const removeListener = vi.spyOn(window, 'removeEventListener')
    const { unmount } = setup()

    unmount()

    expect(removeListener).toHaveBeenCalledWith('online', expect.any(Function))
    expect(removeListener).toHaveBeenCalledWith('offline', expect.any(Function))
  })
})
