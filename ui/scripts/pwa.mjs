import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'

/** Tudo o que a página pode pedir depois de aberta, inclusive o que ela só carrega sob demanda. */
export function cachedFiles(bundle) {
  return Object.keys(bundle)
    .filter((file) => /^assets\/[^/]+\.(?:js|css)$/.test(file))
    .sort()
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
        const version = createHash('sha256')
          .update(JSON.stringify(assets))
          .update(worker)
          .digest('hex')
        this.emitFile({
          type: 'asset',
          fileName: 'service-worker.js',
          source: `const assets = ${JSON.stringify(assets)}
const version = ${JSON.stringify(version)}
${worker}`,
        })
      },
    },
  }
}
