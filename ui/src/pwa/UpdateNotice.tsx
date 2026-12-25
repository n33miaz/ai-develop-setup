import { useSyncExternalStore } from 'react'
import { useT } from '../i18n'
import { isUpdateAvailable, subscribeToUpdate } from './updates'

export function UpdateNotice({ className }: { className: string | undefined }) {
  const t = useT()
  const available = useSyncExternalStore(subscribeToUpdate, isUpdateAvailable)

  return available ? (
    <p className={className} role="status">
      {t('pwa.update')}
    </p>
  ) : null
}
