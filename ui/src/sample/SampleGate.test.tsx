import { act, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext } from '../i18n'
import { createPiece } from '../pwa/piece'
import { html, openPage, serves } from '../test/page'
import { SampleGate } from './SampleGate'

const { fetchSample } = vi.hoisted(() => ({ fetchSample: vi.fn<() => Promise<unknown>>() }))

const piece = vi.hoisted((): { current: unknown } => ({ current: undefined }))

vi.mock('./piece', () => ({
  get samplePiece() {
    return piece.current
  },
}))

beforeEach(() => {
  fetchSample.mockReset().mockRejectedValue(new Error('missing file'))
  piece.current = createPiece(fetchSample)
})

afterEach(() => {
  vi.unstubAllGlobals()
  document.head.innerHTML = ''
})

const gate = () => (
  <I18nContext value={createTranslator('en')}>
    <SampleGate>{(client) => <p>{client.getState()}</p>}</SampleGate>
  </I18nContext>
)

it('shows a message instead of a blank page and opens after a new attempt', async () => {
  openPage(() => Promise.reject(new TypeError('offline')))
  render(gate())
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
})

it('stays through a lasting failure of the samples in the same version', async () => {
  const { fetchPage, reload } = openPage(serves('index-a.js'))
  render(gate())
  const again = await screen.findByRole('button', { name: 'Try again' })
  for (const attempt of [1, 2]) {
    await userEvent.click(again)
    await waitFor(() => {
      expect(again).toHaveAttribute('aria-disabled', 'false')
    })
    expect(fetchPage).toHaveBeenCalledTimes(attempt)
  }
  expect(fetchSample).toHaveBeenCalledTimes(3)
  expect(reload).not.toHaveBeenCalled()
})

it('does not reload a connection opened while the attempt was pending', async () => {
  let answer: (response: Response) => void = () => undefined
  const { fetchPage, reload } = openPage(() => new Promise((resolve) => (answer = resolve)))
  const { rerender } = render(gate())
  await userEvent.click(await screen.findByRole('button', { name: 'Try again' }))
  await waitFor(() => {
    expect(fetchPage).toHaveBeenCalledOnce()
  })
  rerender(<p>connected</p>)
  answer(new Response(html('index-b.js')))
  await act(() => new Promise((done) => setTimeout(done)))
  expect(reload).not.toHaveBeenCalled()
})
