import { act, render, screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { createFakeCoreClient } from '../api'
import { App } from '../App'
import { createTranslator, I18nContext, type Locale } from '../i18n'

async function setup(readOnly: boolean, locale: Locale = 'en') {
  const core = createFakeCoreClient()
  render(
    <I18nContext value={createTranslator(locale)}>
      <App client={core} live readOnly={readOnly} />
    </I18nContext>,
  )
  await act(() => core.connect())
  return core
}

describe('OfflineNotice', () => {
  it.each<[Locale, string]>([
    ['en', 'The connection with the PC was lost. What is on screen may be out of date.'],
    ['pt-BR', 'A conexão com o PC caiu. O que está na tela pode estar desatualizado.'],
  ])('appears on a drop and leaves on reconnect (%s)', async (locale, notice) => {
    const core = await setup(true, locale)
    expect(screen.queryByText(notice)).toBeNull()

    act(() => {
      core.disconnect()
    })
    expect(screen.getByText(notice).closest('[role="status"]')).not.toBeNull()

    await act(() => core.connect())
    expect(screen.queryByText(notice)).toBeNull()
  })

  it('stays out of the local app', async () => {
    const core = await setup(false)
    act(() => {
      core.disconnect()
    })
    expect(screen.queryByText(/connection with the PC was lost/)).toBeNull()
  })

  it('does not report a loss before the first connection', () => {
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={createFakeCoreClient()} readOnly />
      </I18nContext>,
    )
    expect(screen.queryByText(/connection with the PC was lost/)).toBeNull()
  })
})
