import { useT } from '../i18n'
import { usePiece } from './piece'
import { update } from './updates'

export function UpdateNotice({ className }: { className: string | undefined }) {
  const t = useT()
  return usePiece(update).value ? (
    <p className={className} role="status">
      {t('pwa.update')}
    </p>
  ) : null
}
