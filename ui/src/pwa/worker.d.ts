export function staticResponse(
  request: Pick<Request, 'url' | 'method' | 'mode'>,
  allowed: ReadonlySet<string>,
  caches: Pick<CacheStorage, 'match'>,
  cacheName: string,
): Promise<Response> | undefined

export function previousResponse(
  request: Pick<Request, 'url' | 'method' | 'mode'>,
  scope: string,
  caches: Pick<CacheStorage, 'keys' | 'match'>,
  prefix: string,
): Promise<Response> | undefined

export function releasePrevious(
  worker: {
    caches: Pick<CacheStorage, 'keys' | 'delete'>
    clients: {
      matchAll(options: {
        type: 'window'
        includeUncontrolled: boolean
      }): Promise<readonly { url: string }[]>
    }
    registration: Pick<ServiceWorkerRegistration, 'scope' | 'installing' | 'waiting'>
  },
  prefix: string,
  cacheName: string,
): Promise<void>
