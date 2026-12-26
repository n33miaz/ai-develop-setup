import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { en, ptBR } from '../src/i18n/messages.ts'

/** O worker não importa o catálogo da interface: a compilação copia o que o aviso usa. */
const offlineTexts = Object.fromEntries(
  Object.entries({ 'pt-BR': ptBR, en }).map(([locale, messages]) => [
    locale,
    {
      title: messages['offline.title'],
      body: messages['offline.body'],
      retry: messages['offline.retry'],
    },
  ]),
)

/** Tudo o que a página pode pedir depois de aberta, inclusive o que ela só carrega sob demanda. */
export function cachedFiles(bundle) {
  return Object.keys(bundle)
    .filter((file) => /^assets\/[^/]+\.(?:js|css)$/.test(file))
    .sort()
}

/** O arquivo publicado: a lista, a versão e os textos da compilação, seguidos do worker. */
export function workerSource(assets, worker) {
  const version = createHash('sha256')
    .update(JSON.stringify(assets))
    .update(worker)
    .update(JSON.stringify(offlineTexts))
    .digest('hex')
  return `const assets = ${JSON.stringify(assets)}
const version = ${JSON.stringify(version)}
const offlineTexts = ${JSON.stringify(offlineTexts)}
${worker}`
}

export function pwa() {
  return {
    name: 'ads-service-worker',
    apply: 'build',
    generateBundle: {
      order: 'post',
      handler(_options, bundle) {
        const assets = cachedFiles(bundle)
        const worker = readFileSync(new URL('../src/pwa/worker.js', import.meta.url), 'utf8')
        this.emitFile({
          type: 'asset',
          fileName: 'service-worker.js',
          source: workerSource(assets, worker),
        })
      },
    },
  }
}
