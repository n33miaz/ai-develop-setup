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

interface PageAccess {
  fetchPage: () => Promise<Response>
  reload: () => void
}

const page: PageAccess = {
  fetchPage: () => fetch(window.location.pathname, { cache: 'no-store' }),
  reload: () => {
    window.location.reload()
  },
}

/**
 * Tenta de novo a pedido do usuário. Se a parte continua faltando e a página responde, o arquivo é
 * de uma versão que saiu do servidor: só recarregar traz os nomes novos. Sem rede, não recarrega,
 * porque trocaria a tela por uma página de erro.
 */
export async function retryPiece<T>(
  piece: Piece<T>,
  { fetchPage, reload }: PageAccess = page,
): Promise<void> {
  await piece.load()
  if (piece.getState().status !== 'failed') return
  const reachable = await fetchPage().then(
    (response) => response.ok,
    () => false,
  )
  if (reachable) reload()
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
