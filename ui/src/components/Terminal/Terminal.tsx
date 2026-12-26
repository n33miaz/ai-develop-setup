import type { Terminal as XTerm } from '@xterm/xterm'
import { useEffect, useId, useImperativeHandle, useMemo, useRef, useState, type Ref } from 'react'
import { useT } from '../../i18n'
import { usePiece, whenIdle } from '../../pwa/piece'
import { PieceNotice } from '../../pwa/PieceNotice'
import type { ByteSource } from './byteSource'
import { terminalEngine } from './engine'
import { isMacPlatform } from './isMacPlatform'
import { DEFAULT_LEAVE_KEY, parseLeaveKey } from './leaveKey'
import { loadScreenReaderMode, saveScreenReaderMode } from './screenReaderMode'
import styles from './Terminal.module.css'
import { readTerminalTheme, watchTheme } from './terminalTheme'

export interface TerminalHandle {
  /** Texto hoje na tela do terminal (linhas sem espaço sobrando no fim). Serve a testes. */
  readScreen(): string
}

interface TerminalProps {
  source: ByteSource
  label: string

  onInput?: ((bytes: Uint8Array) => void) | undefined

  onResize?: ((cols: number, rows: number) => void) | undefined

  resizeDebounceMs?: number
  browserClipboard?: boolean

  /** Sessão mostrada; marca o terminal para quem precisa saber se o foco está nela. */
  sessionId?: string | undefined

  /** Se o terminal pode tomar o foco sozinho ao receber entrada. */
  autoFocus?: boolean

  /** O foco entrou no terminal, por escolha do usuário ou por `autoFocus`. */
  onFocus?: (() => void) | undefined

  /** Combinação que tira o teclado do terminal, como `Ctrl+Shift+X`; não vai para o programa. */
  leaveKey?: string

  /** Para onde levar o foco; sem isto, o terminal só o perde. */
  onLeave?: (() => void) | undefined

  /** Contraste mínimo entre texto e fundo, de 1 (não ajusta as cores) a 21. */
  minimumContrastRatio?: number

  /** Sem sessão na tela, o prazo máximo para pedir o xterm.js depois da primeira tela. */
  preloadTimeoutMs?: number

  ref?: Ref<TerminalHandle>
}

/** Mostra bytes da fonte e encaminha a entrada quando há um consumidor. */

export function Terminal({
  source,
  label,
  ref,
  onInput,
  onResize,
  resizeDebounceMs = 150,
  browserClipboard = true,
  sessionId,
  autoFocus = true,
  onFocus,
  leaveKey = DEFAULT_LEAVE_KEY,
  onLeave,
  minimumContrastRatio = 4.5,
  preloadTimeoutMs = 1000,
}: TerminalProps) {
  const t = useT()
  const hintId = useId()
  const leave = useMemo(() => parseLeaveKey(leaveKey), [leaveKey])
  const [screenReaderMode, setScreenReaderMode] = useState(loadScreenReaderMode)
  const container = useRef<HTMLDivElement>(null)
  const region = useRef<HTMLDivElement>(null)
  const term = useRef<XTerm | null>(null)
  const { status, value: engine } = usePiece(terminalEngine)
  // Onde o foco estava ao pedir o terminal: se saiu dali, o usuário já está em outra coisa.
  const focusBefore = useRef<Element | null>(null)
  const retried = useRef(false)

  useEffect(() => {
    retried.current = false
    if (sessionId === undefined) {
      return whenIdle(() => void terminalEngine.load(), preloadTimeoutMs)
    }
    void terminalEngine.load()
    return undefined
  }, [sessionId, preloadTimeoutMs])

  const callbacks = useRef({ onInput, onResize, onLeave, leave })

  useEffect(() => {
    callbacks.current = { onInput, onResize, onLeave, leave }

    if (term.current) term.current.options.disableStdin = !onInput
  }, [onInput, onResize, onLeave, leave])

  useImperativeHandle(ref, () => ({
    readScreen() {
      const buffer = term.current?.buffer.active
      if (!buffer) return ''
      const lines: string[] = []
      for (let row = 0; row < buffer.length; row += 1) {
        lines.push(buffer.getLine(row)?.translateToString(true) ?? '')
      }
      return lines.join('\n').trimEnd()
    },
  }))

  useEffect(() => {
    const element = container.current
    if (!element || !engine) return
    const xterm = new engine.XTerm({
      disableStdin: !callbacks.current.onInput,

      cursorBlink: false,
      cursorInactiveStyle: 'none',
      convertEol: false,
      fontFamily: 'ui-monospace, "Cascadia Mono", Consolas, "Liberation Mono", monospace',
      fontSize: 13,
      scrollback: 5000,
      theme: readTerminalTheme(document.documentElement),
    })
    const fit = new engine.FitAddon()
    xterm.loadAddon(fit)
    xterm.open(element)
    term.current = xterm
    xterm.textarea?.setAttribute('aria-describedby', hintId)

    const nativeClipboard = browserClipboard && !isMacPlatform(globalThis.navigator)
    xterm.attachCustomKeyEventHandler((event) => {
      if (event.type === 'keydown' && callbacks.current.leave.matches(event)) {
        event.preventDefault()
        event.stopPropagation()
        if (callbacks.current.onLeave) callbacks.current.onLeave()
        else xterm.blur()
        return false
      }
      if (
        !nativeClipboard ||
        event.type !== 'keydown' ||
        !event.ctrlKey ||
        event.altKey ||
        event.metaKey ||
        event.shiftKey
      )
        return true
      let key = event.key.toLowerCase()
      if (/^\p{L}$/u.test(key) && !/^\p{Script=Latin}$/u.test(key)) {
        // eslint-disable-next-line @typescript-eslint/no-deprecated -- O xterm usa esse código virtual para gerar o byte de Ctrl+letra.
        const virtualKey = event.keyCode
        key =
          virtualKey >= 65 && virtualKey <= 90
            ? String.fromCharCode(virtualKey).toLowerCase()
            : event.code.replace(/^Key/, '').toLowerCase()
      }
      // Deixa o navegador disparar os eventos de clipboard que o xterm já trata.
      return key !== 'v' && (key !== 'c' || !xterm.hasSelection())
    })

    const refit = (): void => {
      try {
        fit.fit()
      } catch {
        // contêiner ainda sem tamanho (oculto ou sem layout)
      }
    }

    let resizeTimer: ReturnType<typeof setTimeout> | undefined

    const resized = xterm.onResize(({ cols, rows }) => {
      clearTimeout(resizeTimer)

      resizeTimer = setTimeout(() => callbacks.current.onResize?.(cols, rows), resizeDebounceMs)
    })

    let historical = false

    const input = xterm.onData((data) => {
      if (!historical) callbacks.current.onInput?.(new TextEncoder().encode(data))
    })

    const binary = xterm.onBinary((data) => {
      if (!historical)
        callbacks.current.onInput?.(Uint8Array.from(data, (char) => char.charCodeAt(0)))
    })

    refit()
    const resizeObserver =
      typeof ResizeObserver === 'function' ? new ResizeObserver(refit) : undefined
    resizeObserver?.observe(element)
    const stopWatchingTheme = watchTheme(() => {
      xterm.options.theme = readTerminalTheme(document.documentElement)
    })

    // Serializa a análise assíncrona: cada resposta pertence ao bloco em análise.

    const queue: { bytes: Uint8Array; replay: boolean }[] = []

    let writing = false

    let disposed = false

    const drain = () => {
      if (writing || disposed) return

      const chunk = queue.shift()

      if (!chunk) return

      writing = true

      historical = chunk.replay

      xterm.write(chunk.bytes, () => {
        historical = false

        writing = false

        drain()
      })
    }

    const unsubscribe = source.subscribe((bytes, replay = false) => {
      queue.push({ bytes, replay })

      drain()
    })

    return () => {
      disposed = true

      clearTimeout(resizeTimer)

      resized.dispose()

      input.dispose()

      binary.dispose()

      unsubscribe()
      stopWatchingTheme()
      resizeObserver?.disconnect()
      term.current = null
      xterm.dispose()
    }
  }, [engine, source, resizeDebounceMs, browserClipboard, hintId])

  // Depois da montagem acima e a cada terminal refeito, porque o xterm novo nasce com os padrões.
  useEffect(() => {
    if (!term.current) return
    term.current.options.minimumContrastRatio = minimumContrastRatio
    term.current.options.screenReaderMode = screenReaderMode
  }, [
    engine,
    source,
    resizeDebounceMs,
    browserClipboard,
    hintId,
    minimumContrastRatio,
    screenReaderMode,
  ])

  useEffect(() => {
    const active = document.activeElement
    if (!engine) {
      focusBefore.current = active
      return
    }
    const before = focusBefore.current
    const again = retried.current
    focusBefore.current = null
    retried.current = false
    const moved = before !== null && active !== before && active !== document.body
    if (moved && !region.current?.contains(active)) return
    if (again || (autoFocus && callbacks.current.onInput)) term.current?.focus()
  }, [engine, source, resizeDebounceMs, browserClipboard, hintId, autoFocus])

  // A barra vem antes do terminal: tudo se alcança pelo teclado sem ter de atravessá-lo.
  return (
    <>
      <div className={styles.toolbar}>
        <p id={hintId} className={styles.hint}>
          {t('terminal.leaveHint', { key: leave.label })}
        </p>
        <label className={styles.switch}>
          <input
            type="checkbox"
            role="switch"
            checked={screenReaderMode}
            onChange={(event) => {
              setScreenReaderMode(event.target.checked)
              saveScreenReaderMode(event.target.checked)
            }}
          />
          {t('terminal.screenReaderMode')}
        </label>
      </div>
      <div
        ref={region}
        className={styles.terminal}
        role="region"
        aria-label={label}
        aria-busy={!engine && status !== 'failed'}
        data-session={sessionId}
        onFocus={onFocus}
      >
        {status === 'failed' && sessionId !== undefined && (
          <PieceNotice
            key={sessionId}
            piece={terminalEngine}
            onRetry={() => {
              retried.current = true
            }}
          />
        )}
        <div ref={container} className={styles.screen} />
      </div>
    </>
  )
}
