import { desktopBridge } from '../api/bootstrap'

/** Só o Chromium tem este evento, e os tipos do DOM não o trazem. */
interface InstallPromptEvent extends Event {
  prompt: () => Promise<unknown>
}

function canPrompt(event: Event): event is InstallPromptEvent {
  return 'prompt' in event && typeof event.prompt === 'function'
}

/** A oferta do navegador para instalar o aplicativo, guardada até o usuário a pedir. */
export interface InstallOffer {
  isAvailable: () => boolean
  subscribe: (listener: () => void) => () => void
  /** O evento pode chegar antes da tela. A janela do desktop já é o aplicativo instalado. */
  listen: (browser: Window) => () => void
  /** Cada oferta vale uma vez; depois de uma recusa, o navegador decide quando faz outra. */
  prompt: () => Promise<void>
}

export function createInstallOffer(): InstallOffer {
  let offer: InstallPromptEvent | undefined
  const listeners = new Set<() => void>()
  const set = (next: InstallPromptEvent | undefined) => {
    offer = next
    for (const listener of [...listeners]) listener()
  }
  return {
    isAvailable: () => offer !== undefined,
    subscribe(listener) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    listen(browser) {
      if (desktopBridge(browser)) return () => undefined
      const keep = (event: Event) => {
        if (!canPrompt(event)) return
        event.preventDefault()
        set(event)
      }
      const drop = () => {
        set(undefined)
      }
      browser.addEventListener('beforeinstallprompt', keep)
      browser.addEventListener('appinstalled', drop)
      return () => {
        browser.removeEventListener('beforeinstallprompt', keep)
        browser.removeEventListener('appinstalled', drop)
      }
    },
    async prompt() {
      const current = offer
      if (!current) return
      set(undefined)
      await current.prompt().catch(() => undefined)
    },
  }
}

export const installOffer = createInstallOffer()
