import { act, render, waitFor } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import { createFakeCoreClient } from '../api'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import type * as Sample from './sample'

const samples = vi.hoisted(() => {
  let arrive: (value: unknown) => void = () => undefined
  const answer = new Promise((resolve) => (arrive = resolve))
  return { answer, arrive }
})

vi.mock('./piece', async () => {
  const { createPiece } = await import('../pwa/piece')
  return { samplePiece: createPiece(() => samples.answer as Promise<typeof Sample>) }
})

it('keeps the connected terminal when the samples arrive late', async () => {
  const { samplePiece } = await import('./piece')
  void samplePiece.load()
  const client = createFakeCoreClient()
  render(
    <I18nContext value={createTranslator('en')}>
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
      data: { session_id: 'session-a', harness: 'claude', display_name: 'Session' },
    })
  })
  const terminal = document.querySelector('.xterm')
  expect(terminal).toBeInTheDocument()

  const sample = await import('./sample')
  await act(async () => {
    samples.arrive(sample)
    await samplePiece.load()
  })
  expect(samplePiece.getState().status).toBe('ready')
  expect(document.querySelector('.xterm')).toBe(terminal)
})
