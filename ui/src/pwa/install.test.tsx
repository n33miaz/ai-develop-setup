import { act, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext, type Locale } from '../i18n'
import { createInstallOffer, type InstallOffer } from './install'
import { InstallButton } from './InstallButton'

const stops: (() => void)[] = []

afterEach(() => {
  for (const stop of stops.splice(0)) stop()
  Reflect.deleteProperty(window, '__TAURI__')
})

function listening() {
  const offer = createInstallOffer()
  stops.push(offer.listen(window))
  return offer
}

function offerInstall(prompt: () => Promise<unknown> = () => Promise.resolve()) {
  const event = Object.assign(new Event('beforeinstallprompt', { cancelable: true }), {
    prompt: vi.fn(prompt),
  })
  act(() => {
    window.dispatchEvent(event)
  })
  return event
}

function show(offer: InstallOffer, locale: Locale = 'en') {
  return render(
    <I18nContext value={createTranslator(locale)}>
      <InstallButton offer={offer} />
    </I18nContext>,
  )
}

describe('InstallButton', () => {
  it.each<[Locale, string]>([
    ['en', 'Install app'],
    ['pt-BR', 'Instalar aplicativo'],
  ])('appears when the browser offers the installation (%s)', (locale, name) => {
    show(listening(), locale)
    expect(screen.queryByRole('button')).toBeNull()

    const event = offerInstall()

    expect(screen.getByRole('button', { name })).toBeVisible()
    expect(event.defaultPrevented).toBe(true)
    expect(event.prompt).not.toHaveBeenCalled()
  })

  it('keeps an offer that arrives before the screen', () => {
    const offer = listening()
    offerInstall()
    show(offer)

    expect(screen.getByRole('button', { name: 'Install app' })).toBeVisible()
  })

  it('opens the browser prompt once and waits for a new offer', async () => {
    show(listening())
    const event = offerInstall()

    await userEvent.click(screen.getByRole('button'))
    expect(event.prompt).toHaveBeenCalledOnce()
    expect(screen.queryByRole('button')).toBeNull()

    offerInstall()
    expect(screen.getByRole('button')).toBeVisible()
  })

  it('handles a prompt the browser refuses', async () => {
    const offer = listening()
    const event = offerInstall(() => Promise.reject(new Error('no user gesture')))

    await expect(offer.prompt()).resolves.toBeUndefined()
    expect(event.prompt).toHaveBeenCalledOnce()
  })

  it('leaves the screen when the app is installed from the browser menu', () => {
    show(listening())
    offerInstall()

    act(() => {
      window.dispatchEvent(new Event('appinstalled'))
    })

    expect(screen.queryByRole('button')).toBeNull()
  })

  it('never appears in the desktop window', () => {
    Object.assign(window, { __TAURI__: {} })
    show(listening())
    const event = offerInstall()

    expect(screen.queryByRole('button')).toBeNull()
    expect(event.defaultPrevented).toBe(false)
  })

  it('ignores an event without a prompt and stops listening when asked', () => {
    const offer = createInstallOffer()
    const stop = offer.listen(window)
    window.dispatchEvent(new Event('beforeinstallprompt'))
    expect(offer.isAvailable()).toBe(false)

    stop()
    offerInstall()
    expect(offer.isAvailable()).toBe(false)
  })
})
