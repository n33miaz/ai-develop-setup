import { vi } from 'vitest'

/**
 * A page opened from the build whose first script is `entry`. The server answers `answer` when asked
 * for its HTML; `reload` tells whether the page reloaded. Undo with `vi.unstubAllGlobals`.
 */
export function openPage(answer: () => Promise<Response>, entry = 'index-a.js') {
  document.head.innerHTML = html(entry)
  const reload = vi.fn()
  const fetchPage = vi.fn(answer)
  vi.stubGlobal('fetch', fetchPage)
  vi.stubGlobal('location', { pathname: '/ui/', reload })
  return { fetchPage, reload }
}

export const html = (entry: string, manifest = './manifest.webmanifest') =>
  `<link rel="manifest" href="${manifest}" />
   <script type="module" crossorigin src="./assets/${entry}"></script>`

export const serves = (entry: string, manifest?: string) => () =>
  Promise.resolve(new Response(html(entry, manifest)))
