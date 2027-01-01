import { useCallback, useMemo, type RefObject } from 'react'
import { decodeBase64, newCommand, type CoreClient } from '../api'
import { sessionInput } from '../api/session'
import styles from '../App.module.css'
import { Sidebar } from '../components/Sidebar/Sidebar'
import { eventByteSource, staticByteSource } from '../components/Terminal/byteSource'
import { Terminal } from '../components/Terminal/Terminal'
import { useT } from '../i18n'
import type { SessionView, TaskView } from '../model/views'
import type { sampleOutput } from '../sample/data'
import { TERMINAL_ID } from './terminalId'

interface WorkspaceViewProps {
  client: CoreClient
  /** A conexão autenticada da fonte e da entrada (0: nenhuma); uma reconexão as refaz. */
  generation: number
  connected: boolean
  readOnly: boolean
  sample: { sampleOutput: typeof sampleOutput } | undefined
  tasks: readonly TaskView[] | undefined
  sessions: readonly SessionView[]
  session: SessionView | undefined
  /** Se a sessão ainda é a da tela; deixa de ser assim que ela acaba, antes da renderização. */
  isShown: (id: string) => boolean
  onChooseSession: (id: string) => void
  sidebarId: string
  compact: boolean
  menuOpen: boolean
  onCloseMenu: () => void
  mainRef: RefObject<HTMLElement | null>
  autoFocus: boolean
  /** O tamanho do terminal, já dentro do limite do contrato, mesmo sem sessão. */
  onSize: (cols: number, rows: number) => void
  onCommandError: () => void
  onCommandSuccess: () => void
  browserClipboard: boolean
  resizeDebounceMs: number
  leaveKey: string
  minimumContrastRatio: number
}

/** A barra lateral e o terminal da sessão escolhida, com a entrada e o tamanho enviados ao núcleo. */
export function WorkspaceView({
  client,
  generation,
  connected,
  readOnly,
  sample,
  tasks,
  sessions,
  session,
  isShown,
  onChooseSession,
  sidebarId,
  compact,
  menuOpen,
  onCloseMenu,
  mainRef,
  autoFocus,
  onSize,
  onCommandError,
  onCommandSuccess,
  browserClipboard,
  resizeDebounceMs,
  leaveKey,
  minimumContrastRatio,
}: WorkspaceViewProps) {
  const t = useT()
  const sessionId = session?.id
  const sessionName = session ? (session.displayName ?? t('session.unnamed')) : ''
  const source = useMemo(
    () =>
      generation > 0 && sessionId !== undefined
        ? eventByteSource(client, `session/${sessionId}`)
        : staticByteSource(
            sessionId === undefined || !sample
              ? ''
              : decodeBase64(sample.sampleOutput(t, sessionId, sessionName).data.payload),
          ),
    [t, sample, sessionId, sessionName, client, generation],
  )

  const input = useMemo(() => {
    if (readOnly || generation === 0 || !sessionId) return undefined
    const write = sessionInput(client, sessionId, onCommandError, onCommandSuccess)
    return (bytes: Uint8Array) => {
      if (isShown(sessionId)) write(bytes)
    }
  }, [readOnly, generation, sessionId, client, isShown, onCommandError, onCommandSuccess])

  const leaveTerminal = useCallback(() => {
    mainRef.current?.focus()
  }, [mainRef])

  const resize = useCallback(
    (cols: number, rows: number) => {
      const size = { cols: Math.min(1000, cols), rows: Math.min(1000, rows) }
      onSize(size.cols, size.rows)

      if (!input || !sessionId) return

      void client
        .send(newCommand('session.resize', { session_id: sessionId, ...size }))

        .then((response) => {
          if (response.error) onCommandError()
          else onCommandSuccess()
        }, onCommandError)
    },
    [client, input, sessionId, onSize, onCommandError, onCommandSuccess],
  )

  return (
    <div className={styles.body}>
      <Sidebar
        id={sidebarId}
        open={menuOpen}
        hidden={compact && !menuOpen}
        connected={connected}
        tasks={tasks}
        sessions={sessions}
        selectedSessionId={sessionId ?? null}
        onSelectSession={(id) => {
          onChooseSession(id)
          onCloseMenu()
          if (compact) document.getElementById(TERMINAL_ID)?.focus()
        }}
      />
      <main
        ref={mainRef}
        id={TERMINAL_ID}
        className={styles.main}
        tabIndex={-1}
        // O menu cobre esta área: com o foco aqui, ele fecha.
        onFocus={() => {
          onCloseMenu()
        }}
      >
        <Terminal
          source={source}
          label={t('terminal.label', { name: sessionName })}
          onInput={input}
          onResize={resize}
          resizeDebounceMs={resizeDebounceMs}
          browserClipboard={browserClipboard}
          sessionId={sessionId}
          autoFocus={autoFocus}
          onFocus={() => {
            if (sessionId !== undefined) onChooseSession(sessionId)
          }}
          leaveKey={leaveKey}
          onLeave={leaveTerminal}
          minimumContrastRatio={minimumContrastRatio}
        />
      </main>
    </div>
  )
}
