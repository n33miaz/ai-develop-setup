import { act, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext, type Locale } from '../i18n'
import { PieceNotice } from './PieceNotice'
import { createPiece } from './piece'

afterEach(() => {
  vi.unstubAllGlobals()
  document.head.innerHTML = ''
})

function notice(
  locale: Locale,
  piece: ReturnType<typeof createPiece<string>>,
  onRetry?: () => void,
) {
  return render(
    <I18nContext value={createTranslator(locale)}>
      <PieceNotice piece={piece} onRetry={onRetry} />
    </I18nContext>,
  )
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}

it.each([
  ['en', 'Try again'],
  ['pt-BR', 'Tentar de novo'],
] as const)('renders the failed piece notice in %s', (locale, retryText) => {
  const piece = createPiece(() => Promise.reject(new Error('missing file')))
  notice(locale, piece)

  expect(screen.getByRole('alert')).toHaveTextContent(createTranslator(locale)('piece.failed'))
  expect(screen.getByRole('button', { name: retryText })).toBeInTheDocument()
})

it('retries the piece and clears the busy state when the retry settles', async () => {
  const retryLoad = deferred<string>()
  const fetchPiece = vi
    .fn<() => Promise<string>>()
    .mockRejectedValueOnce(new Error('missing file'))
    .mockImplementationOnce(() => retryLoad.promise)
  const piece = createPiece(fetchPiece)
  await piece.load()
  const fetchPage = vi.fn().mockResolvedValue(new Response('<p>same version</p>'))
  vi.stubGlobal('fetch', fetchPage)
  vi.stubGlobal('location', { pathname: '/ui/', reload: vi.fn() })
  const onRetry = vi.fn()
  notice('en', piece, onRetry)

  fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  expect(onRetry).toHaveBeenCalledOnce()
  expect(fetchPiece).toHaveBeenCalledTimes(2)
  expect(screen.getByRole('button', { name: 'Try again' })).toHaveAttribute('aria-disabled', 'true')

  await act(async () => {
    retryLoad.reject(new Error('still missing'))
    await retryLoad.promise.catch(() => undefined)
  })

  expect(fetchPage).toHaveBeenCalledOnce()
  expect(screen.getByRole('button', { name: 'Try again' })).toHaveAttribute(
    'aria-disabled',
    'false',
  )
})

it('ignores a second click while a retry is pending', async () => {
  const retryLoad = deferred<string>()
  const fetchPiece = vi
    .fn<() => Promise<string>>()
    .mockRejectedValueOnce(new Error('missing file'))
    .mockImplementationOnce(() => retryLoad.promise)
  const piece = createPiece(fetchPiece)
  await piece.load()
  const onRetry = vi.fn()
  notice('en', piece, onRetry)
  const button = screen.getByRole('button', { name: 'Try again' })

  fireEvent.click(button)
  fireEvent.click(button)

  expect(onRetry).toHaveBeenCalledOnce()
  expect(fetchPiece).toHaveBeenCalledTimes(2)
  await act(async () => {
    retryLoad.resolve('ready')
    await retryLoad.promise
  })
})

it('aborts the version check when unmounted during a retry', async () => {
  const fetchPiece = vi
    .fn<() => Promise<string>>()
    .mockRejectedValueOnce(new Error('missing file'))
    .mockRejectedValueOnce(new Error('still missing'))
  const piece = createPiece(fetchPiece)
  await piece.load()
  let requestSignal: AbortSignal | undefined
  const fetchPage = vi.fn((_input: RequestInfo | URL, init?: RequestInit) => {
    requestSignal = init?.signal ?? undefined
    return new Promise<Response>((_resolve, reject) => {
      requestSignal?.addEventListener('abort', () => {
        reject(new DOMException('Aborted', 'AbortError'))
      })
    })
  })
  vi.stubGlobal('fetch', fetchPage)
  vi.stubGlobal('location', { pathname: '/ui/', reload: vi.fn() })
  const { unmount } = notice('en', piece)

  fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  await vi.waitFor(() => {
    expect(requestSignal).toBeDefined()
  })

  expect(() => {
    unmount()
  }).not.toThrow()
  expect(requestSignal?.aborted).toBe(true)
  await act(async () => {
    await Promise.resolve()
  })
})
