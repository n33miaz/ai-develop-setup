import { act, screen } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import type * as Sample from '../sample/sample'

const samples = vi.hoisted(() => {
  let arrive: (value: unknown) => void = () => undefined
  const answer = new Promise((resolve) => (arrive = resolve))
  return { answer, arrive }
})

vi.mock('../sample/piece', async () => {
  const { createPiece } = await import('../pwa/piece')
  return { samplePiece: createPiece(() => samples.answer as Promise<typeof Sample>) }
})

const settle = () => act(() => new Promise((done) => setTimeout(done)))

it('announces an update that finishes while the samples load', async () => {
  const update = Object.assign(new EventTarget(), { state: 'installing', postMessage: vi.fn() })
  const registration = Object.assign(new EventTarget(), {
    installing: null as object | null,
    waiting: null as object | null,
    active: { postMessage: vi.fn() },
  })
  const serviceWorker = Object.assign(new EventTarget(), {
    getRegistration: () => Promise.resolve(registration),
    register: () => Promise.resolve(registration),
    controller: {},
  })
  vi.stubEnv('PROD', true)
  vi.stubGlobal('isSecureContext', true)
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: serviceWorker })
  document.body.innerHTML = '<div id="root"></div>'
  try {
    await act(() => import('../main'))
    await settle()
    registration.installing = update
    registration.dispatchEvent(new Event('updatefound'))
    update.state = 'installed'
    Object.assign(registration, { installing: null, waiting: update })
    update.dispatchEvent(new Event('statechange'))

    samples.arrive(await import('../sample/sample'))
    await settle()
    expect(await screen.findByText('An update is available. Reload to apply it.')).toBeVisible()
    expect(update.postMessage).not.toHaveBeenCalled()
  } finally {
    vi.unstubAllEnvs()
    vi.unstubAllGlobals()
    Reflect.deleteProperty(navigator, 'serviceWorker')
  }
})
