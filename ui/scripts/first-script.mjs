/** Limite padrão do primeiro script, em kB (1000 bytes) antes da compressão. */
export const DEFAULT_LIMIT_KB = 900

/** Reprova o build quando a entrada, com tudo o que ela importa de saída, passa do limite. */
export function firstScriptLimit(configured = process.env.UI_FIRST_SCRIPT_LIMIT_KB) {
  const value = Number(configured)
  const limitKb =
    configured !== undefined && configured !== '' && Number.isFinite(value) && value > 0
      ? value
      : DEFAULT_LIMIT_KB
  return {
    name: 'ads-first-script-limit',
    apply: 'build',
    // O aviso do Vite vale por arquivo; com um limite que reprova, os dois usam o mesmo número.
    config: () => ({ build: { chunkSizeWarningLimit: limitKb } }),
    generateBundle: {
      order: 'post',
      handler(_options, bundle) {
        const first = new Set()
        const add = (file) => {
          const chunk = bundle[file]
          if (chunk?.type !== 'chunk' || first.has(file)) return
          first.add(file)
          chunk.imports.forEach(add)
        }
        for (const [file, chunk] of Object.entries(bundle)) if (chunk.isEntry) add(file)
        let bytes = 0
        for (const file of first) bytes += Buffer.byteLength(bundle[file].code)
        if (bytes > limitKb * 1000) {
          this.error(
            `O primeiro script tem ${(bytes / 1000).toFixed(1)} kB e o limite é ${limitKb} kB ` +
              '(UI_FIRST_SCRIPT_LIMIT_KB). Carregue sob demanda o que a primeira tela não usa.',
          )
        }
      },
    },
  }
}
