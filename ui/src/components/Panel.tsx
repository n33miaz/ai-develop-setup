import type { ReactNode } from 'react'
import { useT } from '../i18n'
import styles from './Panel.module.css'
import layout from './UsagePanel/UsagePanel.module.css'
import type { usePanelRequest } from './usePanelRequest'

interface PanelProps {
  panel: ReturnType<typeof usePanelRequest>
  heading: string
  /** Há uma resposta anterior na tela. */
  stale: boolean
  /** Substitui o texto de `message`. */
  notice?: string | undefined
  /** Campo ao lado de Consultar. */
  field?: ReactNode
  onOpen: () => void
  onRefresh: () => void
  children: ReactNode
}

export function Panel({ panel, ...props }: PanelProps) {
  const t = useT()
  const { busy, message, content, refresh } = panel
  return (
    <details
      className={layout.panel}
      onToggle={(event) => {
        if (event.currentTarget.open) props.onOpen()
      }}
    >
      <summary>{props.heading}</summary>
      <div
        ref={content}
        className={`${layout.content ?? ''} ${styles.controls ?? ''}`}
        onClickCapture={(event) => {
          // Only the first click of a double click counts, whatever button is now under it.
          if (event.detail > 1) event.stopPropagation()
        }}
        onKeyDownCapture={(event) => {
          const held = event.repeat && event.target instanceof HTMLButtonElement
          if (held && (event.key === 'Enter' || event.key === ' ')) event.preventDefault()
        }}
      >
        <form
          className={layout.picker}
          onSubmit={(event) => {
            event.preventDefault()
            props.onRefresh()
          }}
        >
          {props.field}
          <button ref={refresh} aria-disabled={busy}>
            {t('controls.refresh')}
          </button>
        </form>
        {busy && <p role="status">{t(props.stale ? 'controls.updating' : 'controls.loading')}</p>}
        {message && (
          <p role={message === 'controls.saved' ? 'status' : 'alert'}>
            {props.notice ?? t(message)}
          </p>
        )}
        {props.children}
      </div>
    </details>
  )
}
