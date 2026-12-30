import {
  CoreClientError,
  HarnessListError,
  isSubscriptionEndCode,
  type ConnectionState,
  type CoreClient,
  type LocalCommandReply,
  type SubscriptionEndCode,
} from './client'
import { newCommand } from './command'
import {
  METHOD_NOT_FOUND,
  SUBSCRIPTION_REPLAY_UNAVAILABLE,
  type CommandHarnessListResponseV2,
  type CommandRequestV1,
  type EventEnvelopeV1,
} from './contracts'
import {
  covers,
  DEFAULT_REPLAY_BYTES,
  DEFAULT_REPLAY_EVENTS,
  remember,
  replayLimit,
  type ReplayBuffer,
} from './replay'
import { isHarnessList, isLocalCommand, isResponseTo, isServerMessage } from './wire'

export type Reply = LocalCommandReply | CommandHarnessListResponseV2

export type CoreSocket = Pick<WebSocket, 'send' | 'close' | 'addEventListener'>

export interface WsClientOptions {
  url: string
  token: string
  socketFactory?: (url: string) => CoreSocket
  /**
   * Prazo de cada leitura e de `auth.hello` (padrão 10000). Ao vencer, a leitura falha e a resposta
   * tardia é descartada; sem resposta ao `auth.hello`, a tentativa de conexão falha. Um valor acima de
   * 2147483647 vale 2147483647.
   */
  answerTimeoutMs?: number
  /** Nome anterior de `answerTimeoutMs`, usado quando ele falta. */
  listTimeoutMs?: number
  /**
   * Eventos recentes guardados por stream para quem assina depois, sem nova assinatura no núcleo.
   * Deve andar junto com `events_per_stream` do daemon (padrão 256 nos dois). Mínimo 1: um valor
   * abaixo disso, ou que não seja inteiro, volta ao padrão.
   */
  replayEvents?: number
  /**
   * Teto do que fica guardado por stream, contado em unidades UTF-16 das mensagens recebidas
   * (igual a bytes para texto ASCII). Mínimo 1, como `replayEvents`.
   */
  replayBytes?: number
}

function accepted(response: Reply): boolean {
  return response.result !== undefined && 'accepted' in response.result
}

/**
 * Pedidos com prazo. Um comando que muda algo fica fora: a resposta pode chegar tarde e valer, e a
 * tela esconderia, por exemplo, uma sessão aberta. `events.subscribe` também: o núcleo responde na
 * ordem, então a confirmação espera um comando lento à frente dela; vencê-la daria por encerrada uma
 * sessão viva, e a assinatura, que o protocolo não cancela, continuaria no núcleo.
 */
const EXPIRING = new Set([
  'auth.hello',
  'harness.list',
  'queue.get',
  'queue.configured',
  'approval.list',
  'usage.get',
  'inbox.get',
])

/** Acima disto, o temporizador do navegador dispara quase sem intervalo. */
const MAX_TIMER_MS = 2_147_483_647

/** Quantos ids vencidos são lembrados para descartar a resposta tardia. */
const EXPIRED_IDS = 32

export function createWsCoreClient({
  url,
  token,
  socketFactory = (url) => new WebSocket(url),
  ...settings
}: WsClientOptions): CoreClient {
  let endpoint: URL
  try {
    endpoint = new URL(url)
  } catch {
    throw new Error('invalid local endpoint')
  }
  if (
    endpoint.protocol !== 'ws:' ||
    !['127.0.0.1', 'localhost'].includes(endpoint.hostname) ||
    endpoint.search ||
    endpoint.hash ||
    endpoint.username ||
    endpoint.password
  ) {
    throw new Error('invalid local endpoint')
  }
  return createCoreClient(() => socketFactory(endpoint.href), settings, token)
}

export function createCoreClient(
  socketFactory: (reconnecting: boolean) => CoreSocket,
  {
    listTimeoutMs = 10000,
    answerTimeoutMs = listTimeoutMs,
    replayEvents: configuredEvents,
    replayBytes: configuredBytes,
    reconnectOnDrop = false,
  }: Omit<WsClientOptions, 'url' | 'token' | 'socketFactory'> & { reconnectOnDrop?: boolean },
  token?: string,
): CoreClient {
  const answerDeadline = Math.min(answerTimeoutMs, MAX_TIMER_MS)
  const replayEvents = replayLimit(configuredEvents, DEFAULT_REPLAY_EVENTS)
  const replayBytes = replayLimit(configuredBytes, DEFAULT_REPLAY_BYTES)
  let state: ConnectionState = 'disconnected'
  let socket: CoreSocket | null = null
  let connecting: Promise<void> | null = null
  let rejectConnection: ((error: Error) => void) | null = null
  let generation = 0
  const expired = new Set<string>()
  const listeners = new Set<(state: ConnectionState) => void>()
  const pending = new Map<
    string,
    {
      method: string
      resolve: (response: Reply) => void
      reject: (error: Error) => void
      timer: ReturnType<typeof setTimeout> | undefined
    }
  >()
  interface Listener {
    seq: number
    onEvent: (event: EventEnvelopeV1) => void
    onEnd?: (code: SubscriptionEndCode) => void
  }
  // O protocolo não cancela assinaturas: uma assinatura no núcleo por stream e conexão serve a todos
  // os ouvintes locais e continua depois que o último sai, guardando os eventos recentes para quem
  // vier depois. Um ouvinte que pede eventos que já não estão guardados recebe só o próprio fim.
  interface Shared extends ReplayBuffer {
    stream: string
    listeners: Set<Listener>
  }
  const streams = new Map<string, Shared>()
  // O resultado final de uma assinatura chega como resposta ao id do `events.subscribe`, mesmo
  // depois de ela ter sido aceita; por isso o id continua ligado ao stream enquanto ele vive.
  const subscriptionRequests = new Map<string, Shared>()
  const unavailable = () => new CoreClientError('not_connected', 'core disconnected')
  const failureState = token === undefined ? 'disconnected' : 'link_unavailable'
  const setState = (next: ConnectionState) => {
    if (state === next) return
    state = next
    for (const listener of [...listeners]) listener(next)
  }
  function disconnect(next: ConnectionState = failureState) {
    const previous = socket
    socket = null
    connecting = null
    rejectConnection?.(unavailable())
    rejectConnection = null
    streams.clear()
    subscriptionRequests.clear()
    expired.clear()
    for (const request of pending.values()) {
      clearTimeout(request.timer)
      request.reject(unavailable())
    }
    pending.clear()
    setState(next)
    previous?.close()
  }
  /** Encerra o stream inteiro: o núcleo termina juntas as assinaturas da mesma encarnação. */
  function endStream(shared: Shared, code?: SubscriptionEndCode) {
    if (streams.get(shared.stream) !== shared) return
    streams.delete(shared.stream)
    for (const [id, owner] of subscriptionRequests) {
      if (owner === shared) subscriptionRequests.delete(id)
    }
    const listeners = [...shared.listeners]
    shared.listeners.clear()
    if (code === undefined) return
    for (const listener of listeners) listener.onEnd?.(code)
  }
  /** Entrega um evento a um ouvinte; false quando há buraco na sequência. */
  function deliver(listener: Listener, event: EventEnvelopeV1): boolean {
    if (event.seq <= listener.seq) return true
    // O servidor entrega o replay em ordem; um buraco encerra a conexão sem perder dados silenciosamente.
    if (listener.seq !== 0 && event.seq !== listener.seq + 1) return false
    listener.seq = event.seq
    listener.onEvent(event)
    return true
  }
  function expire(id: string) {
    const request = pending.get(id)
    if (!request) return
    pending.delete(id)
    expired.add(id)
    for (const oldest of expired) {
      if (expired.size <= EXPIRED_IDS) break
      expired.delete(oldest)
    }
    request.reject(new CoreClientError('timeout', 'core timeout'))
  }
  function transmit(command: CommandRequestV1): Promise<Reply> {
    if (!isLocalCommand(command)) return Promise.reject(new Error('invalid local command'))
    // Quem chamou pode mudar o objeto depois do envio; o pedido segue pelo id enviado.
    const { id } = command
    if (pending.has(id)) return Promise.reject(new Error('duplicate request id'))
    // Enviado de novo, o id volta a ter quem espere a resposta.
    expired.delete(id)
    return new Promise((resolve, reject) => {
      const timer = EXPIRING.has(command.method)
        ? setTimeout(() => {
            expire(id)
          }, answerDeadline)
        : undefined
      pending.set(id, { method: command.method, resolve, reject, timer })
      try {
        socket?.send(JSON.stringify(command))
      } catch {
        disconnect()
      }
    })
  }
  const client = {
    getState: () => state,
    getGeneration: () => generation,
    onStateChange(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    connect(reconnecting = false): Promise<void> {
      if (state === 'connected') return Promise.resolve()
      if (connecting) return connecting
      setState('connecting')
      const attempt = new Promise<void>((resolve, reject) => {
        rejectConnection = reject
        let current: CoreSocket
        try {
          current = socketFactory(reconnecting)
          socket = current
        } catch {
          disconnect()
          reject(unavailable())
          return
        }
        const fail = (retry?: boolean) => {
          if (socket !== current) return
          const shouldReconnect = reconnectOnDrop && (retry ?? state === 'connected')
          disconnect()
          if (shouldReconnect) void client.connect(true).catch(() => undefined)
        }
        current.addEventListener('close', () => {
          fail(true)
        })
        current.addEventListener('error', (event) => {
          if (socket !== current) return
          const reason: unknown = event instanceof CustomEvent ? event.detail : undefined
          if (
            reason === 'relaunch_required' ||
            reason === 'proof_missing' ||
            reason === 'retry_exhausted'
          ) {
            disconnect(reason)
          } else if (reason === 'terminal') fail(false)
          else fail()
        })
        current.addEventListener('open', () => {
          if (socket !== current) return
          const connected = () => {
            if (socket !== current) return
            connecting = null
            rejectConnection = null
            generation += 1
            setState('connected')
            resolve()
          }
          if (token === undefined) {
            connected()
            return
          }
          void transmit(newCommand('auth.hello', { token })).then(
            (response) => {
              if (accepted(response)) connected()
              else fail()
            },
            () => {
              fail(false)
            },
          )
        })
        current.addEventListener('message', (message) => {
          if (socket !== current) return
          let value: unknown
          try {
            value = JSON.parse(String(message.data))
          } catch {
            fail(true)
            return
          }
          // A resposta a um pedido vencido não tem mais quem a espere: some sem derrubar a conexão.
          if (
            typeof value === 'object' &&
            value !== null &&
            'jsonrpc' in value &&
            'id' in value &&
            typeof value.id === 'string' &&
            expired.delete(value.id)
          )
            return
          if (!isServerMessage(value)) {
            fail(false)
            return
          }
          if ('jsonrpc' in value) {
            const response = value
            const request = pending.get(response.id)
            if ('error' in response) {
              response.error = { code: response.error.code, message: 'command rejected' }
            } else if (request && !isResponseTo(request.method, response)) {
              fail(false)
              return
            }
            pending.delete(response.id)
            clearTimeout(request?.timer)
            // Uma resposta que encerra a assinatura, inicial ou tardia, afeta só o stream dela;
            // outro erro não tem explicação e derruba a conexão, a menos que ninguém mais ouça o stream.
            const shared = subscriptionRequests.get(response.id)
            if (shared && 'error' in response) {
              const { code } = response.error
              if (shared.listeners.size === 0) {
                endStream(shared)
              } else if (!isSubscriptionEndCode(code)) {
                fail(false)
                return
              } else {
                endStream(shared, code)
              }
            }
            request?.resolve(response)
          } else {
            const event = value
            if (
              !Number.isSafeInteger(event.seq) ||
              event.seq < 1 ||
              typeof event.stream !== 'string'
            ) {
              fail(false)
              return
            }
            const shared = streams.get(event.stream)
            if (!shared) return
            remember(shared, event, String(message.data).length, replayEvents, replayBytes)
            shared.last = Math.max(shared.last, event.seq)
            for (const listener of [...shared.listeners]) {
              if (state !== 'connected' || !shared.listeners.has(listener)) continue
              if (!deliver(listener, event)) {
                fail(false)
                return
              }
            }
          }
        })
      })
      connecting = attempt
      void attempt.catch(() => {
        if (connecting === attempt) connecting = null
      })
      return attempt
    },
    disconnect: () => {
      disconnect('disconnected')
    },
    send(command) {
      if (state !== 'connected') return Promise.reject(unavailable())
      if (command.method === 'harness.list') return Promise.reject(new Error('use listHarnesses'))
      return transmit(command) as ReturnType<CoreClient['send']>
    },
    listHarnesses() {
      if (state !== 'connected') return Promise.reject(unavailable())
      const command = newCommand('harness.list')
      return transmit(command).then(
        (response) => {
          if (isHarnessList(response)) return response.result
          throw new HarnessListError(
            response.error?.code === METHOD_NOT_FOUND ? 'unsupported' : 'refused',
          )
        },
        (error: unknown) => {
          const expired = error instanceof CoreClientError && error.code === 'timeout'
          throw expired ? new HarnessListError('timeout') : error
        },
      )
    },
    subscribe(stream, afterSeq, onEvent, onEnd) {
      if (state !== 'connected') throw unavailable()
      const listener: Listener = { seq: afterSeq, onEvent }
      if (onEnd) listener.onEnd = onEnd
      const existing = streams.get(stream)
      if (existing && covers(existing, afterSeq)) {
        existing.listeners.add(listener)
        for (const { event } of [...existing.events]) {
          if (!existing.listeners.has(listener)) break
          if (!deliver(listener, event)) {
            disconnect()
            break
          }
        }
        return () => existing.listeners.delete(listener)
      }
      if (existing) {
        // Os eventos pedidos já não estão guardados: só este ouvinte termina, como o núcleo faria,
        // mesmo que o núcleo ainda os tenha. Não se pede de novo ao núcleo de propósito: o protocolo
        // não cancela assinaturas, então uma segunda no mesmo stream e conexão ficaria viva para
        // sempre, e o resultado final de cada uma chega pelo id do próprio pedido, o que exigiria
        // ligar vários ids ao mesmo stream no cliente e no daemon. Quem precisa de histórico mais
        // antigo aumenta `replayEvents`/`replayBytes` até `events_per_stream` do daemon.
        let cancelled = false
        queueMicrotask(() => {
          if (!cancelled && streams.get(stream) === existing)
            listener.onEnd?.(SUBSCRIPTION_REPLAY_UNAVAILABLE)
        })
        return () => {
          cancelled = true
        }
      }
      const shared: Shared = {
        stream,
        start: afterSeq,
        last: afterSeq,
        events: [],
        bytes: 0,
        listeners: new Set(),
      }
      streams.set(stream, shared)
      shared.listeners.add(listener)
      const command = newCommand('events.subscribe', { stream, after_seq: afterSeq })
      subscriptionRequests.set(command.id, shared)
      void transmit(command).catch(() => undefined)
      // Sair só desliga este ouvinte; a assinatura no núcleo segue para os demais e para quem vier.
      return () => shared.listeners.delete(listener)
    },
  } satisfies CoreClient
  return client
}
