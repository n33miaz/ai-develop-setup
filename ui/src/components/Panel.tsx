import type { ComponentProps, ReactNode } from 'react'
import { useT } from '../i18n'
import styles from './Panel.module.css'
import { ignoreHeldPress, type usePanelRequest } from './usePanelRequest'

interface FrameProps extends ComponentProps<'div'> {
  heading: string
  /** Chamado a cada abertura do painel. */
  onOpen?: (() => void) | undefined
}

/** A moldura de todo painel; as outras propriedades vão para o conteúdo. */
export function PanelFrame({ heading, onOpen, ...content }: FrameProps) {
  return (
    <details
      className={styles.panel}
      onToggle={(event) => {
        if (event.currentTarget.open) onOpen?.()
      }}
    >
      <summary
        onKeyDown={(event) => {
          if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault()
            if (event.key === 'Enter' && !event.repeat) event.currentTarget.click()
          }
        }}
        onKeyUp={(event) => {
          if (event.key === ' ') {
            event.preventDefault()
            event.currentTarget.click()
          }
        }}
      >
        {heading}
      </summary>
      <div
        {...content}
        className={styles.content}
        onClickCapture={(event) => {
          // Only the first click of a double click counts, whatever button is now under it.
          if (event.detail < 2) return
          event.preventDefault()
          event.stopPropagation()
        }}
        onKeyDownCapture={ignoreHeldPress}
      />
    </details>
  )
}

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
    <PanelFrame heading={props.heading} onOpen={props.onOpen} ref={content}>
      <form
        className={styles.picker}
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
        <p role={message === 'controls.saved' ? 'status' : 'alert'}>{props.notice ?? t(message)}</p>
      )}
      {props.children}
    </PanelFrame>
  )
}
