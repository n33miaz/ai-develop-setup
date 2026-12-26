export function staticResponse(request, allowed, caches, cacheName) {
  const url = new URL(request.url)
  if (
    request.method !== 'GET' ||
    request.mode === 'navigate' ||
    !['http:', 'https:'].includes(url.protocol) ||
    !allowed.has(url.href)
  ) {
    return undefined
  }
  return caches.match(url.href, { cacheName }).then((response) => response ?? fetch(request))
}

/** Arquivo de uma versão anterior, pedido por uma página que ainda a mostra. Só lê caches deste escopo. */
export function previousResponse(request, scope, caches, prefix) {
  const { method, mode, url } = request
  if (method !== 'GET' || mode === 'navigate' || !url.startsWith(scope)) return undefined
  if (!/^assets\/[^/?#]+\.(?:js|css)$/.test(url.slice(scope.length))) return undefined
  return (async () => {
    for (const name of await caches.keys()) {
      if (!name.startsWith(prefix)) continue
      const response = await caches.match(url, { cacheName: name })
      if (response) return response
    }
    return fetch(request)
  })()
}

if (typeof ServiceWorkerGlobalScope !== 'undefined' && self instanceof ServiceWorkerGlobalScope) {
  const scope = self.registration.scope
  const prefix = 'ads-static:' + encodeURIComponent(scope) + ':'
  const cacheName = prefix + version
  const allowed = new Set(assets.map((asset) => new URL(asset, scope).href))

  self.addEventListener('install', (event) => {
    const requests = [...allowed].map(
      (url) => new Request(url, { cache: 'reload', credentials: 'omit', redirect: 'error' }),
    )
    event.waitUntil(caches.open(cacheName).then((cache) => cache.addAll(requests)))
  })

  /**
   * Apaga os caches das versões anteriores a pedido de uma página desta versão, se ela é a única
   * janela aberta. Outra janela, mesmo a última que restou, pode ainda pedir um arquivo antigo.
   */
  async function releasePrevious(page) {
    const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true })
    if (windows.some(({ id, url }) => id !== page.id && url.startsWith(scope))) return
    const names = await caches.keys()
    // O cache de uma versão em instalação ou à espera também tem o prefixo.
    if (self.registration.installing || self.registration.waiting) return
    const previous = names.filter((name) => name.startsWith(prefix) && name !== cacheName)
    await Promise.all(previous.map((name) => caches.delete(name)))
  }

  self.addEventListener('message', (event) => {
    if (event.data === 'activate-update') event.waitUntil(self.skipWaiting())
    if (allowed.has(event.data?.releasePrevious)) event.waitUntil(releasePrevious(event.source))
  })

  self.addEventListener('fetch', (event) => {
    const response =
      staticResponse(event.request, allowed, caches, cacheName) ??
      previousResponse(event.request, scope, caches, prefix)
    if (response) event.respondWith(response)
  })
}
