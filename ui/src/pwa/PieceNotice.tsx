import { useState } from 'react'
import { useT } from '../i18n'
import { retryPiece, type Piece } from './piece'
import styles from './PieceNotice.module.css'

/** Avisa que uma parte da tela não chegou. Fica durante a nova tentativa, para não perder o foco. */
export function PieceNotice<T>({
  piece,
  onRetry,
}: {
  piece: Piece<T>
  onRetry?: (() => void) | undefined
}) {
  const t = useT()
  const [busy, setBusy] = useState(false)
  return (
    <div className={styles.notice}>
      <p role="alert">{t('piece.failed')}</p>
      <button
        type="button"
        aria-disabled={busy}
        onClick={() => {
          if (busy) return
          setBusy(true)
          onRetry?.()
          void retryPiece(piece).finally(() => {
            setBusy(false)
          })
        }}
      >
        {t('piece.retry')}
      </button>
    </div>
  )
}
