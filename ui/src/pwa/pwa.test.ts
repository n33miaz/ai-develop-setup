import { act, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cachedFiles } from '../../scripts/pwa.mjs'
import { createTranslator, I18nContext } from '../i18n'
import { registerPwa } from './register'
import { UpdateNotice } from './UpdateNotice'
import { previousResponse, releasePrevious, staticResponse } from './worker.js'

const base = 'https://app.example.test/ui/'

it('defines a standalone installation within the build directory', async () => {
  const { default: source } = await import('../../public/manifest.webmanifest?raw')
  const manifest: unknown = JSON.parse(source)
  expect(manifest).toMatchObject({
    name: 'ai-develop-setup',
    short_name: 'ai-develop-setup',
    display: 'standalone',
    start_url: './',
    scope: './',
    theme_color: expect.stringMatching(/^#[0-9a-f]{6}$/i) as string,
    background_color: expect.stringMatching(/^#[0-9a-f]{6}$/i) as string,
    icons: [
      { src: './icon-192.png', sizes: '192x192', type: 'image/png' },
      { src: './icon-512.png', sizes: '512x512', type: 'image/png' },
    ],
  })
})

describe('static worker requests', () => {
  const asset = base + 'assets/index-hash.js'
  const allowed = new Set([asset])

  it('reads an allowlisted asset from the build cache', async () => {
    const response = new Response('static content')
    const match = vi.fn().mockResolvedValue(response)
    await expect(staticResponse(new Request(asset), allowed, { match }, 'build')).resolves.toBe(
      response,
    )
    expect(match).toHaveBeenCalledExactlyOnceWith(asset, { cacheName: 'build' })
  })

  it.each([
    { url: base + 'api/session' },
    { url: base + 'assets/other.js' },
    { url: 'https://other.example.test/ui/assets/index-hash.js' },
    { url: 'ws://127.0.0.1:8000/' },
    { url: 'wss://app.example.test/socket' },
    { url: asset + '?token=example' },
    { url: asset + '#token=example' },
    { url: base + '#core=example&token=example', mode: 'navigate' },
    { url: asset, mode: 'navigate' },
    { url: asset, method: 'POST' },
  ] as const)('ignores $url outside the static request policy', (input) => {
    const match = vi.fn()
    const request = { method: 'GET', mode: 'cors', ...input } as const
    expect(staticResponse(request, allowed, { match }, 'build')).toBeUndefined()
    expect(match).not.toHaveBeenCalled()
  })
})

describe('service worker registration', () => {
  function browser() {
    const worker = new EventTarget()
    const postMessage = vi.fn()
    const getRegistration = vi.fn().mockResolvedValue({ waiting: { postMessage } })
    const register = vi.fn().mockResolvedValue(worker)
    const serviceWorker = {
      getRegistration,
      register,
      controller: null,
    } as unknown as ServiceWorkerContainer
    return { getRegistration, register, serviceWorker, postMessage }
  }

  it.each([
    [false, true],
    [true, false],
    [false, false],
  ])('skips registration with production=%s and secure=%s', async (production, secure) => {
    const { getRegistration, register, serviceWorker } = browser()
    await registerPwa(production, secure, serviceWorker, base, vi.fn())
    expect(getRegistration).not.toHaveBeenCalled()
    expect(register).not.toHaveBeenCalled()
  })

  it('registers in the build directory and activates a previously waiting update', async () => {
    const { register, serviceWorker, postMessage } = browser()
    await registerPwa(true, true, serviceWorker, base, vi.fn())
    expect(register).toHaveBeenCalledExactlyOnceWith(new URL('service-worker.js', base), {
      type: 'module',
    })
    expect(postMessage).toHaveBeenCalledExactlyOnceWith('activate-update')
  })

  it('announces a newly installed update without activating it on the same page', async () => {
    const installing = Object.assign(new EventTarget(), { state: 'installing' })
    const registration = Object.assign(new EventTarget(), { installing: null })
    const onUpdate = vi.fn()
    const serviceWorker = {
      getRegistration: vi.fn().mockResolvedValue(undefined),
      register: vi.fn().mockResolvedValue(registration),
      controller: {},
    } as unknown as ServiceWorkerContainer
    await registerPwa(true, true, serviceWorker, base, onUpdate)
    Object.assign(registration, { installing })
    registration.dispatchEvent(new Event('updatefound'))
    expect(onUpdate).not.toHaveBeenCalled()
    installing.state = 'installed'
    installing.dispatchEvent(new Event('statechange'))
    expect(onUpdate).toHaveBeenCalledOnce()
  })
})

describe('waiting update', () => {
  afterEach(() => {
    vi.unstubAllEnvs()
    vi.unstubAllGlobals()
    Reflect.deleteProperty(navigator, 'serviceWorker')
  })

  it('keeps the notice and activates nothing on a new connection', async () => {
    const installing = Object.assign(new EventTarget(), {
      state: 'installing',
      postMessage: vi.fn(),
    })
    const registration = Object.assign(new EventTarget(), {
      installing: null as object | null,
      waiting: null as object | null,
      active: { postMessage: vi.fn() },
    })
    const register = vi.fn().mockResolvedValue(registration)
    vi.stubEnv('PROD', true)
    vi.stubGlobal('isSecureContext', true)
    Object.defineProperty(navigator, 'serviceWorker', {
      configurable: true,
      value: {
        getRegistration: vi.fn().mockResolvedValue(registration),
        register,
        controller: {},
      },
    })
    const connection = (key: number) =>
      createElement(
        I18nContext,
        { value: createTranslator('en') },
        createElement(UpdateNotice, { key, className: undefined }),
      )
    const { rerender } = render(connection(0))
    await vi.waitFor(() => {
      expect(register).toHaveBeenCalledOnce()
    })
    await act(() => Promise.resolve())
    act(() => {
      registration.installing = installing
      registration.dispatchEvent(new Event('updatefound'))
      installing.state = 'installed'
      registration.installing = null
      registration.waiting = installing
      installing.dispatchEvent(new Event('statechange'))
    })
    expect(screen.getByRole('status')).toHaveTextContent('An update is available')

    rerender(connection(1))
    await act(() => new Promise((done) => setTimeout(done)))
    expect(installing.postMessage).not.toHaveBeenCalled()
    expect(screen.getByRole('status')).toHaveTextContent('An update is available')
    expect(register).toHaveBeenCalledOnce()
  })

  it('announces an update that finished installing before the page could listen', async () => {
    const postMessage = vi.fn()
    const onUpdate = vi.fn()
    const registration = Object.assign(new EventTarget(), {
      installing: null,
      waiting: { postMessage },
    })
    const serviceWorker = {
      getRegistration: vi.fn().mockResolvedValue(undefined),
      register: vi.fn().mockResolvedValue(registration),
      controller: {},
    } as unknown as ServiceWorkerContainer
    await registerPwa(true, true, serviceWorker, base, onUpdate)
    expect(onUpdate).toHaveBeenCalledOnce()
    expect(postMessage).not.toHaveBeenCalled()
  })
})

describe('files of the previous version', () => {
  const prefix = 'ads-static:ui:'
  const old = base + 'assets/xterm-old.js'

  function storage() {
    const stored = new Map([
      [prefix + 'old', new Map([[old, 'old terminal']])],
      [prefix + 'new', new Map([[base + 'assets/xterm-new.js', 'new terminal']])],
      ['other-app', new Map([[base + 'assets/other.js', 'other']])],
    ])
    return {
      stored,
      caches: {
        keys: () => Promise.resolve([...stored.keys()]),
        delete: (name: string) => Promise.resolve(stored.delete(name)),
        match: (url: string, { cacheName }: { cacheName: string }) => {
          const body = stored.get(cacheName)?.get(url)
          return Promise.resolve(body === undefined ? undefined : new Response(body))
        },
      } as unknown as CacheStorage,
    }
  }

  const worker = (caches: CacheStorage, windows: string[], waiting: unknown = null) => ({
    caches,
    clients: { matchAll: () => Promise.resolve(windows.map((url) => ({ url }))) },
    registration: { scope: base, installing: null, waiting: waiting as ServiceWorker | null },
  })

  it('stay available while another page is open and go away with the last one', async () => {
    const { caches, stored } = storage()
    await releasePrevious(worker(caches, [base, base + '?view=a']), prefix, prefix + 'new')
    const response = await previousResponse(new Request(old), base, caches, prefix)
    await expect(response?.text()).resolves.toBe('old terminal')

    await releasePrevious(
      worker(caches, [base, 'https://app.example.test/']),
      prefix,
      prefix + 'new',
    )
    expect([...stored.keys()]).toEqual([prefix + 'new', 'other-app'])
  })

  it('never removes the files of a version that waits', async () => {
    const { caches, stored } = storage()
    await releasePrevious(worker(caches, [base], {}), prefix, prefix + 'old')
    expect(stored.size).toBe(3)
  })

  it('reads no cache of another application', async () => {
    const { caches } = storage()
    const network = vi.fn().mockResolvedValue(new Response('network'))
    vi.stubGlobal('fetch', network)
    try {
      const request = new Request(base + 'assets/other.js')
      const response = await previousResponse(request, base, caches, prefix)
      await expect(response?.text()).resolves.toBe('network')
      expect(network).toHaveBeenCalledExactlyOnceWith(request)
    } finally {
      vi.unstubAllGlobals()
    }
  })

  it.each([
    { url: base + 'api/session' },
    { url: base + 'assets/a/b.js' },
    { url: 'https://other.example.test/ui/assets/xterm-old.js' },
    { url: old + '?token=example' },
    { url: old + '#token=example' },
    { url: old, mode: 'navigate' },
    { url: old, method: 'POST' },
  ] as const)('ignores $url outside the static request policy', (input) => {
    const { caches } = storage()
    const request = { method: 'GET', mode: 'cors', ...input } as const
    expect(previousResponse(request, base, caches, prefix)).toBeUndefined()
  })
})

it('keeps every script and stylesheet of the build, also those loaded on demand', () => {
  const files = [
    'assets/index-a.js',
    'assets/sample-b.js',
    'assets/xterm-c.css',
    'assets/xterm-d.js',
  ]
  const bundle = Object.fromEntries(['index.html', ...files].map((file) => [file, {}]))
  expect(cachedFiles(bundle)).toEqual(files)
})
