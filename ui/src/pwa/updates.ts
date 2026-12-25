import { desktopBridge } from '../api/bootstrap'
import { registerPwa } from './register'

// Uma vez por carga da página: registrar de novo ativaria a versão que espera por baixo da tela aberta.
let started = false
let available = false
const listeners = new Set<() => void>()

function start() {
  if (started) return
  started = true
  if (desktopBridge(window)) return
  const base = new URL(import.meta.env.BASE_URL, document.baseURI).href
  void registerPwa(
    import.meta.env.PROD,
    window.isSecureContext,
    navigator.serviceWorker,
    base,
    () => {
      available = true
      for (const listener of [...listeners]) listener()
    },
  ).catch(() => undefined)
}

/** O primeiro interessado registra; trocar de conexão só troca de ouvinte. */
export function subscribeToUpdate(listener: () => void): () => void {
  listeners.add(listener)
  start()
  return () => {
    listeners.delete(listener)
  }
}

export const isUpdateAvailable = () => available
