import { useSyncExternalStore } from 'react'
import { useT } from '../i18n'
import { installOffer, type InstallOffer } from './install'

/** Aparece só enquanto o navegador oferece a instalação; nos outros, ela fica no menu deles. */
export function InstallButton({ offer = installOffer }: { offer?: InstallOffer }) {
  const t = useT()
  const available = useSyncExternalStore(offer.subscribe, offer.isAvailable)
  if (!available) return null
  return (
    <button type="button" onClick={() => void offer.prompt()}>
      {t('pwa.install')}
    </button>
  )
}
