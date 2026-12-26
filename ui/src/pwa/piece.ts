import { useSyncExternalStore } from 'react'

type PieceState<T> =
  { status: 'idle' | 'loading' | 'failed'; value?: undefined } | { status: 'ready'; value: T }

/** Uma parte do programa que chega depois da primeira tela, uma vez por carga da página. */
export interface Piece<T> {
  getState: () => PieceState<T>
  subscribe: (listener: () => void) => () => void
  /** Pede a parte, ou a pede de novo depois de uma falha. Nunca rejeita. */
  load: () => Promise<void>
}

export function createPiece<T>(fetchPiece: () => Promise<T>): Piece<T> {
  let state: PieceState<T> = { status: 'idle' }
  let pending: Promise<void> | undefined
  const listeners = new Set<() => void>()
  const set = (next: PieceState<T>) => {
    state = next
    for (const listener of [...listeners]) listener()
  }
  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    load() {
      if (state.status === 'ready') return Promise.resolve()
      if (pending) return pending
      pending = fetchPiece().then(
        (value) => {
          pending = undefined
          set({ status: 'ready', value })
        },
        () => {
          pending = undefined
          set({ status: 'failed' })
        },
      )
      // Depois de uma falha o aviso continua na tela até a resposta, com o foco no botão.
      if (state.status === 'idle') set({ status: 'loading' })
      return pending
    },
  }
}

export function usePiece<T>(piece: Piece<T>): PieceState<T> {
  return useSyncExternalStore(piece.subscribe, piece.getState)
}

/** O primeiro script de uma página do build. O nome muda com qualquer arquivo que ele carrega. */
export function entryScript(page: Document = document): string | undefined {
  return page.querySelector<HTMLScriptElement>('script[type="module"][src]')?.src
}

/** O manifesto diz se uma página é desta interface: a de entrada de um proxy também tem scripts. */
function manifest(page: Document): string | undefined {
  return page.querySelector<HTMLLinkElement>('link[rel="manifest"]')?.href
}

/**
 * Tenta de novo a pedido do usuário. Se a parte continua faltando e o servidor já tem outra versão,
 * só recarregar traz os nomes novos. Na mesma versão ou sem rede, recarregar perderia a tela à toa.
 */
export async function retryPiece<T>(piece: Piece<T>, signal: AbortSignal): Promise<void> {
  const failed = () => !signal.aborted && piece.getState().status === 'failed'
  await piece.load()
  if (!failed()) return
  const html = await fetch(window.location.pathname, { cache: 'no-store', signal })
    .then((response) => (response.ok ? response.text() : ''))
    .catch(() => '')
  const page = new DOMParser().parseFromString(html, 'text/html')
  const served = manifest(page) && manifest(page) === manifest(document) && entryScript(page)
  if (served && served !== entryScript() && failed()) window.location.reload()
}

/** Roda quando o navegador fica livre, no mais tardar em `timeoutMs`; devolve como cancelar. */
export function whenIdle(task: () => void, timeoutMs: number): () => void {
  // O Safari não tem requestIdleCallback.
  if (typeof window.requestIdleCallback !== 'function') {
    const timer = setTimeout(task, timeoutMs)
    return () => {
      clearTimeout(timer)
    }
  }
  const handle = window.requestIdleCallback(task, { timeout: timeoutMs })
  return () => {
    window.cancelIdleCallback(handle)
  }
}
