import { afterEach, expect, it, vi } from 'vitest'
import { openPage, serves } from '../test/page'
import { createPiece, retryPiece } from './piece'

afterEach(() => {
  vi.unstubAllGlobals()
  document.head.innerHTML = ''
})

const missing = () => Promise.reject(new Error('missing file'))

it('asks once for a piece and shares the answer', async () => {
  const fetchPiece = vi.fn().mockResolvedValue('content')
  const piece = createPiece(fetchPiece)
  await Promise.all([piece.load(), piece.load()])
  await piece.load()
  expect(fetchPiece).toHaveBeenCalledOnce()
  expect(piece.getState()).toEqual({ status: 'ready', value: 'content' })
})

it('uses a piece that arrives on the second attempt without reloading', async () => {
  const piece = createPiece(vi.fn().mockImplementationOnce(missing).mockResolvedValue('content'))
  await piece.load()
  expect(piece.getState().status).toBe('failed')
  const page = openPage(serves('index-b.js'))
  await retryPiece(piece, new AbortController().signal)
  expect(piece.getState().status).toBe('ready')
  expect(page.fetchPage).not.toHaveBeenCalled()
  expect(page.reload).not.toHaveBeenCalled()
})

it.each([
  ['reloads for another version', serves('index-b.js'), 1],
  ['stays on the same version', serves('index-a.js'), 0],
  ['stays when another page answers', () => Promise.resolve(new Response('<p>sign in</p>')), 0],
  [
    'stays when a sign-in page with its own script answers',
    () => Promise.resolve(new Response('<script type="module" src="/sign-in.js"></script>')),
    0,
  ],
  [
    'stays when a sign-in page with its own manifest answers',
    serves('sign-in.js', '/sign-in.webmanifest'),
    0,
  ],
  ['stays when the page fails', () => Promise.resolve(new Response(null, { status: 503 })), 0],
  ['stays without a network', () => Promise.reject(new TypeError('offline')), 0],
])('%s when the file is still missing', async (_name, answer, reloads) => {
  const { reload } = openPage(answer)
  await retryPiece(createPiece(missing), new AbortController().signal)
  expect(reload).toHaveBeenCalledTimes(reloads)
})
