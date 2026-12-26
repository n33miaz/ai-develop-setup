import { useEffect, useRef, useState } from 'react'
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
  const attempt = useRef<AbortController>(null)
  // Quem saiu desta tela já está em outra: a resposta atrasada não pode recarregá-la.
  useEffect(() => () => attempt.current?.abort(), [])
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
          attempt.current = new AbortController()
          void retryPiece(piece, attempt.current.signal).finally(() => {
            setBusy(false)
          })
        }}
      >
        {t('piece.retry')}
      </button>
    </div>
  )
}
