import { desktopBridge } from '../api/bootstrap'
import { createPiece } from './piece'
import { registerPwa } from './register'

/**
 * Fica pronta quando há uma atualização instalada. Pedida ao abrir a página e uma vez só: registrar
 * mais tarde ativaria, por baixo da tela aberta, a versão que chegou nesse meio tempo.
 */
export const update = createPiece(
  () =>
    new Promise<true>((resolve, reject) => {
      if (desktopBridge(window)) return
      registerPwa(
        import.meta.env.PROD,
        window.isSecureContext,
        navigator.serviceWorker,
        new URL(import.meta.env.BASE_URL, document.baseURI).href,
        () => {
          resolve(true)
        },
      ).catch(reject)
    }),
)
