import { entryScript } from './piece'

export async function registerPwa(
  production: boolean,
  secure: boolean,
  serviceWorker: ServiceWorkerContainer | undefined,
  base: string,
  onUpdate: () => void,
): Promise<void> {
  if (!production || !secure || !serviceWorker) return

  const previous = await serviceWorker.getRegistration(base)
  const waiting = previous?.waiting
  waiting?.postMessage('activate-update')

  const hadController = Boolean(serviceWorker.controller)
  const registration = await serviceWorker.register(new URL('service-worker.js', base), {
    type: 'module',
  })

  // Terminou de instalar antes de haver quem ouvisse; a que já esperava acabou de ser ativada.
  if (hadController && registration.waiting && registration.waiting !== waiting) {
    onUpdate()
  }
  // O worker só libera os arquivos antigos para a versão dele: pede de novo a cada troca de worker.
  const release = () => registration.active?.postMessage({ releasePrevious: entryScript() })
  serviceWorker.addEventListener('controllerchange', release)
  release()

  const observeInstallation = () => {
    const worker = registration.installing
    if (!hadController || !worker) return
    const notifyIfReady = () => {
      if (worker.state === 'installed') onUpdate()
    }
    worker.addEventListener('statechange', notifyIfReady)
    notifyIfReady()
  }
  registration.addEventListener('updatefound', observeInstallation)
  observeInstallation()
}
