import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react'
import { flushSync } from 'react-dom'

import {
  newCommand,
  newUlid,
  SESSION_SETUP_FAILED,
  type CommandRequestV1,
  type CoreClient,
  type HarnessListFailure,
  type HarnessCatalog,
} from './api'

import { INVALID_PARAMS, METHOD_NOT_FOUND } from './api/contracts'
import { readOnlyRemoteClient } from './api/remoteReadOnly'

import styles from './App.module.css'
import { ConnectionStatus } from './components/ConnectionStatus'
import { OfflineNotice } from './components/OfflineNotice'
import { CommandRefusal, queueApprovals } from './api/queueApprovals'
import { usageApi } from './api/usage'
import { QueuePanel } from './components/QueuePanel'
import { RemoteAccessPanel } from './components/RemoteAccessPanel'
import { GraphPanel } from './graph/GraphPanel'
import { ApprovalsPanel } from './components/ApprovalsPanel'
import panel from './components/Panel.module.css'
import { ignoreHeldPress } from './components/usePanelRequest'
import { InboxCounts } from './components/InboxCounts/InboxCounts'
import { useInboxCounts } from './components/InboxCounts/useInboxCounts'
import { UsagePanel, type UsageQueryState } from './components/UsagePanel/UsagePanel'
import { servedUsage } from './components/UsagePanel/served'
import { DEFAULT_LEAVE_KEY } from './components/Terminal/leaveKey'
import { useT, type MessageKey, type Translate } from './i18n'
import { sessionsFrom, tasksFrom, type SessionStatus, type SessionView } from './model/views'
import type { SampleEvents } from './sample/data'
import { samplePiece } from './sample/piece'
import type { ThemePreference } from './theme/theme'
import { useTheme } from './theme/useTheme'
import { usePiece } from './pwa/piece'
import { UpdateNotice } from './pwa/UpdateNotice'
import { TERMINAL_ID } from './workspace/terminalId'
import { useCoreConnection } from './workspace/useCoreConnection'
import { useSessionStreams, type OpeningSession } from './workspace/useSessionStreams'
import { WorkspaceView } from './workspace/WorkspaceView'

function QueueAndApprovals({
  api,
  catalog,
  readOnly,
  allowApprovals,
}: {
  api: ReturnType<typeof queueApprovals>
  catalog: HarnessCatalog | null
  readOnly: boolean
  allowApprovals: boolean
}) {
  return (
    <>
      <QueuePanel api={api} catalog={catalog} readOnly={readOnly} />
      <ApprovalsPanel api={api} readOnly={readOnly && !allowApprovals} />
    </>
  )
}

/** Um botão que espera resposta mantém o foco: usa `aria-disabled`, não `disabled`. */
const WAITING_BUTTON = [styles.button, panel.action].join(' ')

const NO_STREAMS: readonly string[] = []

const THEME_LABEL: Record<ThemePreference, MessageKey> = {
  system: 'theme.system',
  light: 'theme.light',
  dark: 'theme.dark',
}

const FAILURE_NOTICE: Record<HarnessListFailure, MessageKey> = {
  timeout: 'harness.timeout',
  unsupported: 'harness.unsupported',
  refused: 'harness.failed',
}
const FAILURE_NOTICES = new Set<MessageKey>(Object.values(FAILURE_NOTICE))

const SESSION_NOTICE: Record<SessionStatus, MessageKey> = {
  closing: 'session.notice.closing',
  ended: 'session.notice.ended',
  setupFailed: 'session.notice.setupFailed',
}

const COMPACT_QUERY = '(width < 48rem)'

function subscribeCompact(onChange: () => void) {
  const media = window.matchMedia(COMPACT_QUERY)
  media.addEventListener('change', onChange)
  return () => {
    media.removeEventListener('change', onChange)
  }
}

function isCompact() {
  return window.matchMedia(COMPACT_QUERY).matches
}

interface AppProps {
  client: CoreClient
  live?: boolean
  /** Aparelho remoto só de leitura: sem controles de escrita, e o cliente só envia consultas. */
  readOnly?: boolean
  /** Deixa o aparelho só de leitura responder aprovações; nada mais passa a escrever. */
  allowApprovals?: boolean
  desktop?: boolean
  /** Reserva do modo de exemplo; conectada, a interface usa a lista do núcleo. */
  harnesses?: readonly string[]

  workdir?: string

  resizeDebounceMs?: number

  /** Intervalo entre as consultas das contagens da caixa de entrada. */
  inboxRefreshMs?: number

  /** Quanto esperar a resposta de `session.close`; depois disso o botão volta e a repetição usa a mesma chave. */
  closeTimeoutMs?: number

  /** Combinação que tira o teclado do terminal, como `Ctrl+Shift+X`. Inválida, vale a padrão. */
  leaveKey?: string

  /** Contraste mínimo do texto do terminal, de 1 (não ajusta as cores) a 21. */
  minimumContrastRatio?: number

  sessionStreams?: readonly string[]
  /** Os eventos que a tela reproduz; enquanto o núcleo não a alimenta, os de exemplo. */
  events?: (t: Translate) => SampleEvents
}

export function App({
  client: given,
  events,
  live = false,
  readOnly = false,
  allowApprovals = false,
  desktop = false,
  sessionStreams = NO_STREAMS,

  harnesses = NO_STREAMS,

  workdir = 'default',

  resizeDebounceMs = 150,

  inboxRefreshMs = 60000,

  closeTimeoutMs = 10000,

  leaveKey = DEFAULT_LEAVE_KEY,

  minimumContrastRatio = 4.5,
}: AppProps) {
  const t = useT()
  const client = useMemo(
    () => (readOnly ? readOnlyRemoteClient(given, { allowApprovals }) : given),
    [given, readOnly, allowApprovals],
  )
  // Quem mostra a tela sem conexão já trouxe os exemplos; conectada, ela os ignora se chegarem.
  const loaded = usePiece(samplePiece).value
  const sample = live ? undefined : loaded
  const sidebarId = useId()
  const { connection, generation, catalog } = useCoreConnection(client, live)
  const controls = useMemo(() => queueApprovals(client), [client])
  const usage = useMemo(() => usageApi(client), [client])
  const { preference, cycle } = useTheme()
  const menuButtonRef = useRef<HTMLButtonElement>(null)
  // Antes de esconder o menu: um elemento focado que recebe `hidden` perde o foco na hora.
  const releaseMenuFocus = useCallback(
    (focused: Node | null = document.activeElement) => {
      if (document.getElementById(sidebarId)?.contains(focused)) menuButtonRef.current?.focus()
    },
    [sidebarId],
  )
  const subscribeWidth = useCallback(
    (onChange: () => void) => {
      // O que a nova largura esconde pode perder o foco antes do aviso da mudança. O `onBlur` do
      // React não serve: ele não recebe o que acontece enquanto o próprio React esconde o menu.
      let heard = isCompact()
      let dropped: Node | null = null
      const noteDropped = (event: FocusEvent) => {
        const target = event.target as Element
        // Quem ainda aparece na tela perdeu o foco por outro motivo.
        dropped = isCompact() === heard || target.getClientRects().length ? null : target
      }
      document.addEventListener('focusout', noteDropped)
      const stop = subscribeCompact(() => {
        const { activeElement, body } = document
        const focused = activeElement === body ? dropped : activeElement
        heard = isCompact()
        dropped = null
        if (heard) releaseMenuFocus(focused)
        // O menu só aceita o foco depois de aparecer.
        flushSync(onChange)
        if (!heard && focused === menuButtonRef.current) document.getElementById(sidebarId)?.focus()
      })
      return () => {
        document.removeEventListener('focusout', noteDropped)
        stop()
      }
    },
    [releaseMenuFocus, sidebarId],
  )
  const compact = useSyncExternalStore(subscribeWidth, isCompact)
  const [menuOpen, setMenuOpen] = useState(false)
  const [menuCompact, setMenuCompact] = useState(compact)
  // Ao mudar de largura o menu fecha: reaberto na volta, tomaria o foco.
  if (menuCompact !== compact) {
    setMenuCompact(compact)
    setMenuOpen(false)
  }

  // Quem levantou o aviso: o fechamento de uma sessão só apaga o aviso que ele mesmo levantou.
  const [warnings, setWarnings] = useState<ReadonlySet<string>>(new Set())

  const clearWarning = useCallback((key: string) => {
    setWarnings((current) => {
      if (!current.has(key)) return current
      const next = new Set(current)
      next.delete(key)
      return next
    })
  }, [])

  const reportError = useCallback(() => {
    setWarnings((current) => new Set(current).add('command'))
  }, [])

  // O aviso genérico vale até o próximo comando concluído com sucesso.
  const reportSuccess = useCallback(() => {
    clearWarning('command')
  }, [clearWarning])

  const mainRef = useRef<HTMLElement>(null)
  const closeButtonRef = useRef<HTMLButtonElement>(null)

  // A tentativa de fechamento em curso, por sessão (trava síncrona), e o comando cujo resultado
  // ainda é incerto: repetir usa a mesma chave de idempotência.
  const closeLocks = useRef(new Map<string, CommandRequestV1>())
  const closeCommands = useRef(new Map<string, CommandRequestV1>())

  const size = useRef({ cols: 80, rows: 24 })

  const [opening, setOpening] = useState(false)

  const [closingIds, setClosingIds] = useState<ReadonlySet<string>>(new Set())

  const unlockClose = useCallback((id: string, command?: CommandRequestV1) => {
    if (command && closeLocks.current.get(id) !== command) return
    if (!closeLocks.current.delete(id)) return
    setClosingIds(new Set(closeLocks.current.keys()))
  }, [])

  const [chosenSessionId, setChosenSessionId] = useState<string | null>(null)
  // A sessão que o usuário mandou abrir; só vira a escolhida quando aparece.
  const [openingSessionId, setOpeningSessionId] = useState<string | null>(null)
  const [endedSession, setEndedSession] = useState<{ displayName?: string | undefined } | null>(
    null,
  )

  const chooseSession = useCallback((id: string) => {
    setChosenSessionId(id)
    setOpeningSessionId(null)
    setEndedSession(null)
  }, [])

  // A sessão na tela, legível fora da renderização; vazia assim que ela acaba.
  const shownSession = useRef<SessionView | undefined>(undefined)

  const releaseSession = useCallback(
    (id: string, exited: boolean) => {
      // Antes de mover o foco: o terminal pode informar a perda de foco como entrada.
      if (shownSession.current?.id === id) {
        if (exited) setEndedSession({ displayName: shownSession.current.displayName })
        shownSession.current = undefined
      }
      const button = closeButtonRef.current
      const active = document.activeElement
      if (
        active?.closest<HTMLElement>('[data-session]')?.dataset.session === id ||
        (button?.dataset.session === id && (active === null || active === document.body))
      )
        mainRef.current?.focus()
      closeCommands.current.delete(id)
      unlockClose(id)
      clearWarning('close:' + id)
    },
    [clearWarning, unlockClose],
  )

  const inboxCounts = useInboxCounts(client, live, connection, generation, inboxRefreshMs)

  const [usageOpened, setUsageOpened] = useState(0)
  const [usageAnswer, setUsageAnswer] = useState<{
    generation: number
    opened: number
    value: ReturnType<typeof servedUsage> | 'failed' | 'unavailable'
  } | null>(null)
  useEffect(() => {
    if (!live || connection !== 'connected' || usageOpened === 0) return
    let current = true
    const answer = (value: NonNullable<typeof usageAnswer>['value']) => {
      if (current) setUsageAnswer({ generation, opened: usageOpened, value })
    }
    usage.get().then(
      (result) => {
        answer(servedUsage(result))
      },
      (error: unknown) => {
        const unsupported = error instanceof CommandRefusal && error.code === METHOD_NOT_FOUND
        answer(unsupported ? 'unavailable' : 'failed')
      },
    )
    return () => {
      current = false
    }
  }, [usage, live, connection, generation, usageOpened])
  const currentUsage =
    live && connection === 'connected' && usageAnswer?.generation === generation
      ? usageAnswer
      : null
  // Ao reabrir, os valores anteriores ficam à vista enquanto a nova consulta corre.
  const liveUsage = typeof currentUsage?.value === 'object' ? currentUsage.value : null
  const usageState: UsageQueryState =
    connection !== 'connected' && connection !== 'connecting'
      ? 'failed'
      : currentUsage?.opened !== usageOpened
        ? 'loading'
        : typeof currentUsage.value === 'string'
          ? currentUsage.value
          : 'ready'

  const listed = typeof catalog === 'object' ? catalog : null
  const unavailableWorkdirs = listed?.missing_workdir_aliases
  const available = live ? (listed?.harnesses ?? NO_STREAMS) : harnesses
  // Conectada, só abre com um apelido que o núcleo anunciou.
  const workdirAlias = !live
    ? workdir
    : listed?.workdir_aliases.includes(workdir)
      ? workdir
      : listed?.workdir_aliases[0]
  const catalogNotice: MessageKey | null =
    readOnly || !live || connection !== 'connected'
      ? null
      : catalog === null
        ? 'harness.loading'
        : typeof catalog === 'string'
          ? FAILURE_NOTICE[catalog]
          : catalog.harnesses.length === 0
            ? 'harness.none'
            : workdirAlias === undefined && !unavailableWorkdirs
              ? 'harness.noWorkdir'
              : null

  const {
    sessions: liveSessions,
    isClosable,
    isFinished,
    startOpening,
    finish: finishSession,
  } = useSessionStreams({
    client,
    live,
    connection,
    generation,
    streams: sessionStreams,
    onFinish: releaseSession,
  })

  const { tasks, sessions } = useMemo(() => {
    if (live) return { sessions: liveSessions }
    const replayed = (events ?? sample?.sampleEvents)?.(t) ?? { tasks: [], sessions: [] }
    return { tasks: tasksFrom(replayed.tasks), sessions: sessionsFrom(replayed.sessions) }
  }, [events, sample, t, live, liveSessions])

  const menuCovers = compact && menuOpen
  useEffect(() => {
    if (!menuCovers) return
    // O foco prende o menu à parte visível; fora dele, o menu não cobre nada.
    document.getElementById(sidebarId)?.focus()
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      releaseMenuFocus()
      setMenuOpen(false)
    }
    document.addEventListener('keydown', closeOnEscape)
    return () => {
      document.removeEventListener('keydown', closeOnEscape)
    }
  }, [menuCovers, sidebarId, releaseMenuFocus])

  if (openingSessionId !== null && sessions.some((item) => item.id === openingSessionId))
    chooseSession(openingSessionId)

  // Seleção sempre válida: a escolhida enquanto existir, senão a primeira, senão nenhuma.
  const session = sessions.find((item) => item.id === chosenSessionId) ?? sessions[0]
  const sessionId = session?.id
  // Uma sessão que só entrou no lugar de outra não recebe o teclado sem o usuário escolher.
  const mayTakeFocus = sessionId === chosenSessionId && endedSession === null
  useLayoutEffect(() => {
    shownSession.current = session
  })
  const liveGeneration = live && connection === 'connected' ? generation : 0
  const isShown = useCallback((id: string) => shownSession.current?.id === id, [])
  const closeMenu = useCallback(() => {
    setMenuOpen(false)
  }, [])
  const noteSize = useCallback((cols: number, rows: number) => {
    size.current = { cols, rows }
  }, [])

  const open = async (harness: string) => {
    // A lista e o apelido são da conexão em que o botão apareceu.
    if (opening || workdirAlias === undefined || client.getGeneration() !== generation) return
    setOpening(true)

    clearWarning('command')

    const id = `s-${newUlid()}`

    // Assina antes da abertura para receber o resultado final de uma preparação que falhe. Nesta
    // conexão os eventos da sessão só chegam depois da resposta; numa falha, nenhum chega.

    setOpeningSessionId(id)
    const cancelOpening = () => {
      setOpeningSessionId((current) => (current === id ? null : current))
    }

    let opened: OpeningSession | undefined
    try {
      opened = startOpening(id)

      const response = await client.send(
        newCommand('session.open', {
          session_id: id,
          harness,
          workdir_alias: workdirAlias,
          ...size.current,
        }),
      )

      if (!opened.isCurrent()) return
      if (response.error) {
        if (response.error.code === SESSION_SETUP_FAILED) {
          opened.failSetup()
        } else {
          opened.release()
          cancelOpening()
          reportError()
        }
      } else {
        opened.confirm()
        reportSuccess()
      }
    } catch {
      // Não a segue após a queda: acima do limite de sessões, a própria assinatura derruba a conexão,
      // e repeti-la derrubaria todas as seguintes.
      opened?.release()
      cancelOpening()
      reportError()
    } finally {
      setOpening(false)
    }
  }

  const close = (id: string) => {
    if (closeLocks.current.has(id) || isFinished(id)) return

    // Depois de um prazo sem resposta o resultado é incerto: repete com a mesma chave e outro id.
    const previous = closeCommands.current.get(id)
    const command = previous
      ? { ...previous, id: newUlid() }
      : newCommand('session.close', { session_id: id })
    closeCommands.current.set(id, command)
    closeLocks.current.set(id, command)
    setClosingIds(new Set(closeLocks.current.keys()))
    clearWarning('close:' + id)

    const fail = (definitive: boolean) => {
      // Outra tentativa da mesma chave ainda pode confirmar: só a última decide o aviso.
      if (closeLocks.current.get(id) !== command) return
      if (definitive) closeCommands.current.delete(id)
      unlockClose(id, command)
      setWarnings((current) => new Set(current).add('close:' + id))
    }

    // O prazo só devolve o botão; a resposta, quando vier, ainda conclui o fechamento.
    const timer = setTimeout(() => {
      fail(false)
    }, closeTimeoutMs)

    client.send(command).then(
      (response) => {
        clearTimeout(timer)
        if (response.error && response.error.code !== INVALID_PARAMS) {
          fail(true)
          return
        }
        if (!response.error) reportSuccess()
        if (
          closeCommands.current.get(id)?.params._meta.idempotency_key ===
          command.params._meta.idempotency_key
        )
          finishSession(id)
      },
      () => {
        clearTimeout(timer)
        fail(false)
      },
    )
  }

  const warningMessages = sessions
    .filter(({ id, status }) => status && warnings.has('close:' + id))
    .map(({ displayName }) =>
      t('session.closeFailed', { name: displayName ?? t('session.unnamed') }),
    )
  const sessionNotices = [
    endedSession &&
      t('session.notice.exited', { name: endedSession.displayName ?? t('session.unnamed') }),
    session?.status && t(SESSION_NOTICE[session.status]),
  ].filter(Boolean)
  if (warnings.has('command')) warningMessages.unshift(t('session.commandFailed'))

  return (
    <div className={styles.app}>
      <a className={styles.skip} href={`#${TERMINAL_ID}`}>
        {t('skip.toTerminal')}
      </a>
      <header className={styles.header}>
        <button
          ref={menuButtonRef}
          type="button"
          className={[styles.button, styles.menu].join(' ')}
          aria-expanded={menuOpen}
          aria-controls={sidebarId}
          onClick={() => {
            releaseMenuFocus()
            setMenuOpen((open) => !open)
          }}
        >
          {t('nav.menu')}
        </button>
        <h1 className={styles.title}>{t('app.title')}</h1>
        <ConnectionStatus state={connection} />
        <button type="button" className={styles.button} onClick={cycle}>
          {t('theme.button', { mode: t(THEME_LABEL[preference]) })}
        </button>
      </header>

      {!readOnly && available.length > 0 && (
        <div className={styles.actions} onKeyDownCapture={ignoreHeldPress}>
          {available.map((harness) => (
            <button
              key={harness}
              type="button"
              className={WAITING_BUTTON}
              disabled={connection !== 'connected' || workdirAlias === undefined}
              aria-disabled={opening}
              onClick={() => {
                void open(harness)
              }}
            >
              {t('session.open', { harness })}
            </button>
          ))}
        </div>
      )}

      {catalogNotice && (
        <p role={FAILURE_NOTICES.has(catalogNotice) ? 'alert' : 'status'}>{t(catalogNotice)}</p>
      )}
      {unavailableWorkdirs && (
        <p role="alert">
          {t('harness.unavailableWorkdirs', { aliases: unavailableWorkdirs.join(', ') })}
        </p>
      )}

      {warningMessages.length > 0 && <p role="alert">{warningMessages.join(' ')}</p>}

      {live && (
        <div className={styles.status} data-active={sessionNotices.length > 0}>
          <p role="status" aria-label={t('session.statusLabel')}>
            {sessionNotices.join(' ')}
          </p>
          {!readOnly && session && isClosable(session) && (
            <button
              ref={closeButtonRef}
              type="button"
              className={WAITING_BUTTON}
              data-session={session.id}
              disabled={connection !== 'connected'}
              aria-disabled={closingIds.has(session.id)}
              onKeyDown={ignoreHeldPress}
              onClick={() => {
                close(session.id)
              }}
            >
              {t('session.close')}
            </button>
          )}
        </div>
      )}

      {!live && (
        <p className={styles.notice}>
          {t('notice.sample', { openLink: t('connection.openLink') })}
        </p>
      )}
      {live && connection === 'connected' && <p className={styles.notice}>{t('notice.live')}</p>}
      {readOnly && (
        <OfflineNotice state={connection} generation={generation} className={styles.notice} />
      )}
      <UpdateNotice className={styles.notice} />
      <InboxCounts counts={live ? inboxCounts : (sample?.sampleInbox ?? null)} />
      <UsagePanel
        tools={live ? (liveUsage?.tools ?? null) : (sample?.sampleUsage ?? null)}
        budget={live ? (liveUsage?.budget ?? null) : null}
        state={live ? usageState : 'ready'}
        onOpen={() => {
          setUsageOpened((count) => count + 1)
        }}
      />
      {live && connection === 'connected' && (
        <QueueAndApprovals
          key={generation}
          api={controls}
          catalog={listed}
          readOnly={readOnly}
          allowApprovals={allowApprovals}
        />
      )}
      <RemoteAccessPanel />
      <GraphPanel />
      <WorkspaceView
        client={client}
        generation={liveGeneration}
        connected={!live || connection === 'connected'}
        readOnly={readOnly}
        sample={sample}
        tasks={tasks}
        sessions={sessions}
        session={session}
        isShown={isShown}
        onChooseSession={chooseSession}
        sidebarId={sidebarId}
        compact={compact}
        menuOpen={menuOpen}
        onCloseMenu={closeMenu}
        mainRef={mainRef}
        autoFocus={mayTakeFocus}
        onSize={noteSize}
        onCommandError={reportError}
        onCommandSuccess={reportSuccess}
        browserClipboard={!desktop}
        resizeDebounceMs={resizeDebounceMs}
        leaveKey={leaveKey}
        minimumContrastRatio={minimumContrastRatio}
      />
    </div>
  )
}
