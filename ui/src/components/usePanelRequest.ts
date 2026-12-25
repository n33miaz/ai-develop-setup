import { useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react'
import { CommandRefusal } from '../api/queueApprovals'
import type { MessageKey } from '../i18n'

export type Refusals = Partial<Record<number, MessageKey>>

/** `code` é 0 se o núcleo não respondeu; `null` não mostra aviso e `undefined` mostra o geral. */
type Explain = (code: number, saved: boolean) => MessageKey | null | undefined

/** Tecla mantida apertada não repete clique nem envio: só a digitação se repete. */
export function ignoreHeldPress(event: KeyboardEvent) {
  const press =
    event.key === 'Enter' || (event.key === ' ' && event.target instanceof HTMLButtonElement)
  if (event.repeat && press) event.preventDefault()
}

/** Um pedido por vez: trava, aviso do resultado e foco, que não se perde com o que sai da tela. */
export function usePanelRequest() {
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState<MessageKey | null>(null)
  const lock = useRef(false)
  const content = useRef<HTMLDivElement>(null)
  const refresh = useRef<HTMLButtonElement>(null)
  const focused = useRef(false)

  // The request or its answer can remove the focused button; Refresh is the one that stays.
  useLayoutEffect(() => {
    // Not :focus, which matches nothing while the window is in the background.
    const active = document.activeElement
    if (focused.current && (!content.current?.contains(active) || active?.matches(':disabled')))
      refresh.current?.focus()
  }, [busy])

  function hold(locked: boolean) {
    lock.current = locked
    focused.current = content.current?.contains(document.activeElement) ?? false
    setBusy(locked)
  }

  async function run(
    action: (() => Promise<unknown>) | undefined,
    load: () => Promise<void>,
    explain: Explain,
  ) {
    if (lock.current) return
    hold(true)
    setMessage(null)
    let saved = false
    try {
      await action?.()
      saved = action !== undefined
      await load()
      if (saved) setMessage('controls.saved')
    } catch (error) {
      const code = error instanceof CommandRefusal ? error.code : 0
      const text = explain(code, saved)
      setMessage(text === undefined ? (code ? 'controls.refused' : 'controls.failed') : text)
    } finally {
      hold(false)
    }
  }

  return { busy, message, setMessage, content, refresh, run }
}
