import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext } from '../../i18n'
import { createPiece, type Piece } from '../../pwa/piece'
import { html, openPage, serves } from '../../test/page'
import { staticByteSource } from './byteSource'
import type * as Xterm from './xterm'

type Engine = typeof Xterm

const engine = vi.hoisted((): { current: unknown } => ({ current: undefined }))

vi.mock('./engine', () => ({
  get terminalEngine() {
    return engine.current
  },
}))

const { Terminal } = await import('./Terminal')
const source = staticByteSource('')
const onInput = () => undefined

let answer: { resolve: (value: Engine) => void; reject: (reason: Error) => void }
const fetchEngine = vi.fn(
  () =>
    new Promise<Engine>((resolve, reject) => {
      answer = { resolve, reject }
    }),
)

beforeEach(() => {
  fetchEngine.mockClear()
  engine.current = createPiece(fetchEngine) satisfies Piece<Engine>
})

afterEach(() => {
  vi.unstubAllGlobals()
  document.head.innerHTML = ''
})

function tree(sessionId?: string, autoFocus = true) {
  return (
    <I18nContext value={createTranslator('en')}>
      <button>elsewhere</button>
      <Terminal
        source={source}
        label="terminal"
        sessionId={sessionId}
        onInput={onInput}
        autoFocus={autoFocus}
        preloadTimeoutMs={50}
      />
    </I18nContext>
  )
}

const arrive = async () => {
  const module = await import('./xterm')
  await act(async () => {
    answer.resolve(module)
    await Promise.resolve()
  })
}
const fail = () =>
  act(async () => {
    answer.reject(new Error('missing file'))
    await Promise.resolve()
  })
const input = () => document.querySelector('.xterm-helper-textarea')

it('asks for the engine in advance only after the first screen', () => {
  vi.useFakeTimers()
  try {
    render(tree())
    expect(fetchEngine).not.toHaveBeenCalled()
    vi.advanceTimersByTime(50)
    expect(fetchEngine).toHaveBeenCalledOnce()
  } finally {
    vi.useRealTimers()
  }
})

it('keeps the same frame while the engine arrives and then takes the focus', async () => {
  render(tree('session-a'))
  expect(fetchEngine).toHaveBeenCalledOnce()
  const region = screen.getByRole('region', { name: 'terminal' })
  expect(region).toHaveAttribute('aria-busy', 'true')
  expect(screen.getByRole('switch')).toBeInTheDocument()

  await arrive()
  expect(screen.getByRole('region', { name: 'terminal' })).toBe(region)
  expect(region).toHaveAttribute('aria-busy', 'false')
  expect(input()).toHaveFocus()
})

it('does not take the focus from a control the user moved to meanwhile', async () => {
  render(tree('session-a'))
  const elsewhere = screen.getByRole('button', { name: 'elsewhere' })
  elsewhere.focus()
  await arrive()
  expect(input()).toBeInTheDocument()
  expect(elsewhere).toHaveFocus()
})

it('offers a new attempt when the engine does not arrive', async () => {
  render(tree('session-a'))
  await fail()
  expect(await screen.findByRole('alert')).toHaveTextContent('Part of the screen did not load')
  const again = screen.getByRole('button', { name: 'Try again' })
  again.focus()
  fireEvent.click(again)
  expect(fetchEngine).toHaveBeenCalledTimes(2)
  expect(again).toHaveFocus()

  await arrive()
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  expect(input()).toHaveFocus()
})

it('tries again by itself when a session opens after a failed request in advance', async () => {
  vi.useFakeTimers()
  const { rerender } = render(tree())
  vi.advanceTimersByTime(50)
  vi.useRealTimers()
  await fail()
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  rerender(tree('session-a'))
  expect(fetchEngine).toHaveBeenCalledTimes(2)
  await arrive()
  expect(input()).toBeInTheDocument()
})

it('stays through a lasting failure of the engine in the same version', async () => {
  const { fetchPage, reload } = openPage(serves('index-a.js'))
  render(tree('session-a'))
  await fail()
  const again = screen.getByRole('button', { name: 'Try again' })
  for (const attempt of [1, 2]) {
    fireEvent.click(again)
    await fail()
    await waitFor(() => {
      expect(again).toHaveAttribute('aria-disabled', 'false')
    })
    expect(fetchPage).toHaveBeenCalledTimes(attempt)
  }
  expect(fetchEngine).toHaveBeenCalledTimes(3)
  expect(reload).not.toHaveBeenCalled()
})

it('does not reload after the terminal left while the attempt was pending', async () => {
  let reply: (response: Response) => void = () => undefined
  const { fetchPage, reload } = openPage(() => new Promise((resolve) => (reply = resolve)))
  const { rerender } = render(tree('session-a'))
  await fail()
  fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  await fail()
  await waitFor(() => {
    expect(fetchPage).toHaveBeenCalledOnce()
  })
  rerender(<p>another connection</p>)
  reply(new Response(html('index-b.js')))
  await act(() => new Promise((done) => setTimeout(done)))
  expect(reload).not.toHaveBeenCalled()
})

it('ends the attempt of a session when another one is shown', async () => {
  let reply: (response: Response) => void = () => undefined
  const { fetchPage, reload } = openPage(() => new Promise((resolve) => (reply = resolve)))
  const { rerender } = render(tree('session-a'))
  await fail()
  fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  await fail()
  await waitFor(() => {
    expect(fetchPage).toHaveBeenCalledOnce()
  })
  rerender(tree('session-b'))
  await fail()
  reply(new Response(html('index-b.js')))
  await act(() => new Promise((done) => setTimeout(done)))
  expect(reload).not.toHaveBeenCalled()

  const again = screen.getByRole('button', { name: 'Try again' })
  expect(again).toHaveAttribute('aria-disabled', 'false')
  fireEvent.click(again)
  expect(fetchEngine).toHaveBeenCalledTimes(4)
})

it('does not take the focus in a session for an attempt made in another one', async () => {
  const { rerender } = render(tree('session-a', false))
  await fail()
  fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  rerender(tree('session-b', false))
  await arrive()
  expect(input()).toBeInTheDocument()
  expect(input()).not.toHaveFocus()
})
