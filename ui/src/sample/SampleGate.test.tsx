import { act, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import { createTranslator, I18nContext } from '../i18n'
import { SampleGate } from './SampleGate'

const { fetchSample } = vi.hoisted(() => ({ fetchSample: vi.fn<() => Promise<unknown>>() }))

vi.mock('./piece', async () => {
  const { createPiece } = await import('../pwa/piece')
  return { samplePiece: createPiece(fetchSample) }
})

it('shows a message instead of a blank page and opens after a new attempt', async () => {
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('offline')))
  try {
    fetchSample.mockRejectedValue(new Error('missing file'))
    render(
      <I18nContext value={createTranslator('en')}>
        <SampleGate>{(client) => <p>{client.getState()}</p>}</SampleGate>
      </I18nContext>,
    )
    expect(await screen.findByRole('alert')).toHaveTextContent('Part of the screen did not load')
    const again = screen.getByRole('button', { name: 'Try again' })
    await userEvent.click(again)
    expect(fetchSample).toHaveBeenCalledTimes(2)
    expect(again).toHaveFocus()

    fetchSample.mockImplementation(() => import('./sample'))
    await act(() => Promise.resolve())
    await userEvent.click(again)
    expect(await screen.findByText('disconnected')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  } finally {
    vi.unstubAllGlobals()
  }
})
