import { expect, it, vi } from 'vitest'
import { createPiece, retryPiece } from './piece'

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
  const page = { fetchPage: vi.fn(), reload: vi.fn() }
  await retryPiece(piece, page)
  expect(piece.getState().status).toBe('ready')
  expect(page.fetchPage).not.toHaveBeenCalled()
  expect(page.reload).not.toHaveBeenCalled()
})

it.each([
  ['reloads when the page answers', () => Promise.resolve(new Response()), 1],
  ['stays when the page fails', () => Promise.resolve(new Response(null, { status: 503 })), 0],
  ['stays without a network', () => Promise.reject(new TypeError('offline')), 0],
])('%s and the file is still missing', async (_name, fetchPage, reloads) => {
  const reload = vi.fn()
  await retryPiece(createPiece(missing), { fetchPage, reload })
  expect(reload).toHaveBeenCalledTimes(reloads)
})
