import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { html } from '../test/page'
import { registerPwa } from './register'

const scope = 'https://app.example.test/ui/'
const cacheOf = (version: string) => 'ads-static:' + encodeURIComponent(scope) + ':' + version

type Handler = (event: object) => void

/** The browser side of one scope: its caches, its windows and the workers of each version. */
function browser() {
  const stored = new Set([cacheOf('a'), cacheOf('b'), 'other-app'])
  const windows: { id: string; url: string }[] = []
  const registration = { scope, installing: null, waiting: null as object | null }

  async function start(version: string) {
    const handlers = new Map<string, Handler>()
    class Scope {
      registration = registration
      navigator = { language: 'en-US' }
      clients = { matchAll: () => Promise.resolve([...windows]) }
      addEventListener(type: string, handler: Handler) {
        handlers.set(type, handler)
      }
    }
    vi.stubGlobal('ServiceWorkerGlobalScope', Scope)
    vi.stubGlobal('self', new Scope())
    vi.stubGlobal('caches', {
      keys: () => Promise.resolve([...stored]),
      delete: (name: string) => Promise.resolve(stored.delete(name)),
    })
    vi.stubGlobal('version', version)
    vi.stubGlobal('assets', [`assets/index-${version}.js`])
    vi.stubGlobal('offlineTexts', {
      en: { title: 'Offline', body: 'No connection.', retry: 'Try again' },
      'pt-BR': { title: 'Sem conexão', body: 'Sem rede.', retry: 'Tentar de novo' },
    })
    vi.resetModules()
    await import('./worker.js')
    return async (type: string, event: object = {}) => {
      const work: unknown[] = []
      handlers.get(type)?.({ ...event, waitUntil: (task: unknown) => work.push(task) })
      await Promise.all(work)
    }
  }

  /** Opens a window of a version: it registers and talks to the worker as the page does. */
  async function open(id: string, version: string, worker: Awaited<ReturnType<typeof start>>) {
    const source = { id, url: scope }
    windows.push(source)
    const show = () => {
      document.head.innerHTML = `<base href="${scope}">` + html(`index-${version}.js`)
    }
    show()
    const sent: unknown[] = []
    const page = Object.assign(new EventTarget(), {
      getRegistration: () => Promise.resolve(undefined),
      register: () =>
        Promise.resolve(
          Object.assign(new EventTarget(), {
            installing: null,
            waiting: null,
            active: { postMessage: (data: unknown) => sent.push(data) },
          }),
        ),
      controller: null,
    }) as unknown as ServiceWorkerContainer
    await registerPwa(true, true, page, scope, vi.fn())
    const deliver = async () => {
      for (const data of sent.splice(0)) await worker('message', { data, source })
    }
    return {
      deliver,
      close: () => windows.splice(windows.indexOf(source), 1),
      changeWorker: async () => {
        show()
        page.dispatchEvent(new Event('controllerchange'))
        await deliver()
      },
    }
  }
  return { stored, registration, start, open }
}

let current: ReturnType<typeof browser>
beforeEach(() => {
  current = browser()
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.head.innerHTML = ''
})

it('keeps the files of the only window left when an update is activated', async () => {
  const worker = await current.start('b')
  const old = await current.open('1', 'a', worker)
  const updated = await current.open('2', 'b', worker)
  updated.close()
  await worker('activate')
  await old.changeWorker()
  expect(current.stored).toContain(cacheOf('a'))
})

it('keeps the files of the only window left when a page asks to release them', async () => {
  const worker = await current.start('b')
  await current.open('1', 'a', worker)
  const updated = await current.open('2', 'b', worker)
  updated.close()
  await updated.deliver()
  expect(current.stored).toContain(cacheOf('a'))
})

it('keeps the previous files while another window is open', async () => {
  const worker = await current.start('b')
  await current.open('1', 'a', worker)
  await (await current.open('2', 'b', worker)).deliver()
  expect(current.stored).toContain(cacheOf('a'))
})

it('never removes the files of a version that waits', async () => {
  const worker = await current.start('a')
  current.registration.waiting = {}
  await (await current.open('1', 'a', worker)).deliver()
  expect(current.stored).toContain(cacheOf('b'))
})

it.each(['deliver', 'changeWorker'] as const)(
  'removes the previous files for the only window, already updated (%s)',
  async (moment) => {
    const worker = await current.start('b')
    await (await current.open('1', 'b', worker))[moment]()
    expect([...current.stored]).toEqual([cacheOf('b'), 'other-app'])
  },
)

it('answers a navigation without network with the offline notice', async () => {
  const worker = await current.start('b')
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('offline')))
  const respondWith = vi.fn<(response: Promise<Response>) => void>()
  await worker('fetch', {
    request: { method: 'GET', mode: 'navigate', url: scope },
    respondWith,
  })
  const response = await respondWith.mock.calls[0]?.[0]
  expect(response?.status).toBe(503)
  expect(response?.headers.get('content-security-policy')).toBe("default-src 'none'")
  await expect(response?.text()).resolves.toContain('<h1>Offline</h1>')
})
