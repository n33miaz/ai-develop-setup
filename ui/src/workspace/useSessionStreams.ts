import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  SESSION_CLOSE_PENDING,
  type ConnectionState,
  type CoreClient,
  type EventEnvelopeV1,
  type SessionEvent,
} from '../api'
import { SESSION_STREAM_PREFIX, SessionReplay } from '../model/sessionReplay'
import { applySessionEvent, type SessionStatus, type SessionView } from '../model/views'

/**
 * `endUnconfirmed` aparece como `ended`, com o botão de fechar: a assinatura refeita foi recusada,
 * mas a sessão ainda pode ocupar uma vaga.
 */
type LocalStatus = SessionStatus | 'endUnconfirmed'

type SessionStatuses = Readonly<Record<string, LocalStatus>>

interface OpenSubscription {
  stop: () => void
  // Até a resposta de `session.open`; com falha na preparação, até o resultado final da assinatura.
  preparing: boolean
}

/**
 * Assina só com a conexão ativa: ela pode cair entre a renderização e o efeito, ou dentro da
 * assinatura anterior do mesmo laço, e assinar sem ela é um erro. A reconexão refaz as que faltaram.
 */
function subscribeLive(
  client: CoreClient,
  ...subscription: Parameters<CoreClient['subscribe']>
): ReturnType<CoreClient['subscribe']> {
  return client.getState() === 'connected' ? client.subscribe(...subscription) : () => undefined
}

function without(statuses: SessionStatuses, id: string): SessionStatuses {
  return Object.fromEntries(Object.entries(statuses).filter(([key]) => key !== id))
}

/** Junta o estado local às sessões dos eventos; sem `session.created`, só um fim confirmado não aparece. */
function withStatuses(sessions: SessionView[], statuses: SessionStatuses): SessionView[] {
  const views: SessionView[] = []
  const shown = (status: LocalStatus) => (status === 'endUnconfirmed' ? 'ended' : status)
  for (const session of sessions) {
    const status = statuses[session.id]
    views.push(status ? { ...session, status: shown(status) } : session)
  }
  for (const [id, status] of Object.entries(statuses)) {
    if (status === 'ended' || sessions.some((session) => session.id === id)) continue
    views.push({ id, activity: 'idle', status: shown(status) })
  }
  return views
}

/** A abertura de uma sessão, acompanhada desde antes do envio de `session.open`. */
export interface OpeningSession {
  /** Falso quando a assinatura já terminou ou a sessão acabou. */
  isCurrent: () => boolean
  confirm: () => void
  /** O terminal chegou a abrir: a assinatura fica para o resultado do fechamento automático. */
  failSetup: () => void
  release: () => void
}

interface SessionStreamsOptions {
  client: CoreClient
  live: boolean
  connection: ConnectionState
  generation: number
  /** Os fluxos configurados; os das sessões abertas aqui entram por `startOpening`. */
  streams: readonly string[]
  /** Chamado antes de a sessão sair da lista; `exited` quando o fim veio de um evento. Estável. */
  onFinish: (id: string, exited: boolean) => void
}

/** Reconstrói as sessões dos eventos assinados e refaz as assinaturas a cada conexão. */
export function useSessionStreams({
  client,
  live,
  connection,
  generation,
  streams,
  onFinish,
}: SessionStreamsOptions) {
  // Assinaturas abertas por `startOpening`, por sessão, até terminarem ou a sessão acabar; uma
  // reconexão as refaz.
  const openedSubscriptions = useRef(new Map<string, OpenSubscription>())

  const releaseOpened = useCallback((id: string) => {
    const entry = openedSubscriptions.current.get(id)
    openedSubscriptions.current.delete(id)
    entry?.stop()
  }, [])

  // Um cursor por sessão visível ou fluxo configurado, inclusive após seu encerramento.
  const replay = useRef(new SessionReplay())

  const [liveSessions, setLiveSessions] = useState<ReadonlyMap<string, SessionView>>(new Map())
  const [setupGenerations, setSetupGenerations] = useState<ReadonlyMap<string, number>>(new Map())
  const [statuses, setStatuses] = useState<SessionStatuses>({})

  const markSession = useCallback((id: string, status: LocalStatus) => {
    if (replay.current.isFinished(id)) return
    setStatuses((previous) => {
      // Um resultado de outra assinatura não remove a ação de fechamento já disponível.
      if (previous[id] === 'closing' || previous[id] === status) return previous
      if (previous[id] === 'endUnconfirmed' && status === 'ended') return previous
      return { ...previous, [id]: status }
    })
  }, [])

  const finish = useCallback(
    (id: string, exited = false) => {
      onFinish(id, exited)
      replay.current.finish(id, exited)
      releaseOpened(id)
      setStatuses((previous) => (id in previous ? without(previous, id) : previous))
      setSetupGenerations((previous) => {
        if (!previous.has(id)) return previous
        const next = new Map(previous)
        next.delete(id)
        return next
      })
      setLiveSessions((previous) => {
        if (!previous.has(id)) return previous
        const next = new Map(previous)
        next.delete(id)
        return next
      })
    },
    [onFinish, releaseOpened],
  )

  const receiveSession = useCallback(
    (event: EventEnvelopeV1) => {
      if (
        ![
          'urn:ads:event:session.created:1',
          'urn:ads:event:session.activity_changed:1',
          'urn:ads:event:session.ended:1',
        ].includes(event.type)
      )
        return

      const session = event as SessionEvent
      const id = session.data.session_id
      const wasFinished = replay.current.isFinished(id)
      if (!replay.current.receive(session)) return
      if (session.type === 'urn:ads:event:session.ended:1') {
        finish(id, true)
        return
      }
      if (wasFinished) setStatuses((previous) => without(previous, id))
      setLiveSessions((previous) => {
        const next = new Map(previous)
        applySessionEvent(next, session)
        return next
      })
    },
    [finish],
  )

  /** Assina uma sessão aberta aqui desde o começo; `SessionReplay` descarta o que já foi visto. */
  const followOpened = useCallback(
    (id: string, entry: OpenSubscription, resumed = false) => {
      const stop = subscribeLive(client, SESSION_STREAM_PREFIX + id, 0, receiveSession, (code) => {
        if (openedSubscriptions.current.get(id) !== entry) return
        releaseOpened(id)
        if (code === SESSION_CLOSE_PENDING) {
          markSession(id, 'closing')
        } else if (entry.preparing) {
          // Refeita, a assinatura recebe este código também com o fechamento automático em curso:
          // a sessão fica na lista, com o botão de fechar.
          if (resumed) markSession(id, 'setupFailed')
          else finish(id)
        } else {
          markSession(id, resumed ? 'endUnconfirmed' : 'ended')
        }
      })
      // O fim da sessão pode chegar dentro de `subscribe`, antes de haver o que desligar.
      if (openedSubscriptions.current.get(id) === entry) entry.stop = stop
      else stop()
    },
    [client, receiveSession, releaseOpened, markSession, finish],
  )

  useEffect(() => {
    const opened = openedSubscriptions.current
    if (connection === 'connected') {
      for (const [id, entry] of [...opened]) followOpened(id, entry, true)
    }
    return () => {
      for (const entry of opened.values()) entry.stop()
    }
    // A geração refaz tudo numa reconexão que a tela não chegou a ver.
  }, [client, connection, generation, followOpened])

  useEffect(() => {
    const opened = openedSubscriptions.current
    return () => {
      opened.clear()
    }
  }, [client])

  useEffect(() => {
    replay.current.configure(streams)
    if (!live || connection !== 'connected') return

    // A resposta final pertence à instância vista por esta assinatura.
    const unsubscribe = streams.map((stream) => {
      const id = stream.slice(SESSION_STREAM_PREFIX.length)
      let creation: string | undefined
      return subscribeLive(
        client,
        stream,
        0,
        (event) => {
          if (event.type === 'urn:ads:event:session.created:1') creation = event.id
          receiveSession(event)
        },
        (code) => {
          if (!stream.startsWith(SESSION_STREAM_PREFIX)) return
          if (creation !== undefined && creation !== replay.current.creationOf(id)) return
          if (code === SESSION_CLOSE_PENDING && creation !== undefined) {
            replay.current.resumeCleanup(id)
          }
          markSession(id, code === SESSION_CLOSE_PENDING ? 'closing' : 'ended')
        },
      )
    })
    return () => {
      for (const stop of unsubscribe) stop()
    }
  }, [client, live, connection, generation, streams, receiveSession, markSession])

  const startOpening = (id: string): OpeningSession => {
    const entry: OpenSubscription = { stop: () => undefined, preparing: true }
    openedSubscriptions.current.set(id, entry)
    try {
      followOpened(id, entry)
    } catch (error) {
      releaseOpened(id)
      throw error
    }
    return {
      isCurrent: () => openedSubscriptions.current.get(id) === entry,
      confirm: () => {
        entry.preparing = false
      },
      failSetup: () => {
        setSetupGenerations((previous) => new Map(previous).set(id, generation))
        markSession(id, 'setupFailed')
      },
      release: () => {
        releaseOpened(id)
      },
    }
  }

  const sessions = useMemo(
    () => withStatuses([...liveSessions.values()], statuses),
    [liveSessions, statuses],
  )

  /** Se a sessão ainda pode ocupar uma vaga e o núcleo não a está fechando nesta conexão. */
  const isClosable = ({ id, status }: SessionView) =>
    status === 'closing' ||
    statuses[id] === 'endUnconfirmed' ||
    (status === 'setupFailed' && generation !== setupGenerations.get(id))

  const isFinished = useCallback((id: string) => replay.current.isFinished(id), [])

  return { sessions, isClosable, isFinished, startOpening, finish }
}
