import { useSyncExternalStore } from 'react'
import { useT } from '../i18n'
import { InstallButton } from '../pwa/InstallButton'
import { PairingPanel } from './PairingPanel'
import { PanelFrame } from './Panel'

function subscribeNetwork(onChange: () => void) {
  window.addEventListener('online', onChange)
  window.addEventListener('offline', onChange)
  return () => {
    window.removeEventListener('online', onChange)
    window.removeEventListener('offline', onChange)
  }
}

function isOnline() {
  return navigator.onLine
}

/** O estado de rede é o do aparelho; a conexão com o núcleo já aparece no cabeçalho. */
export function RemoteAccessPanel() {
  const t = useT()
  const online = useSyncExternalStore(subscribeNetwork, isOnline)

  return (
    <PanelFrame heading={t('pairing.heading')}>
      <PairingPanel state={{ kind: 'unavailable' }} online={online} />
      <InstallButton />
    </PanelFrame>
  )
}
