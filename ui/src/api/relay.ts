import type { RelayEnvelopeV1 } from '../../../contracts/generated/ts/relay.envelope.v1'
import { decodeBase64, encodeBase64 } from './base64'
import type { CoreClient } from './client'
import type { CommandRequestV1 } from './contracts'
import { readOnlyRemoteClient } from './remoteReadOnly'
import { newUlid } from './ulid'
import { createCoreClient, type CoreSocket, type WsClientOptions } from './ws'

/** Prova de origem que o contrato exige de todo comando remoto, consulta inclusive. */
export type RemoteProof = NonNullable<CommandRequestV1['params']['_meta']['remote']>

/**
 * Canal com o handshake já concluído. Assinatura, cifra e transporte são de quem o fornece: este
 * módulo não guarda chave nem faz criptografia.
 */
export interface SealedChannel {
  /** Assina o comando, que já chega com `origin: "remote"` e ainda sem o bloco `remote`. */
  sign(command: CommandRequestV1): Promise<RemoteProof>
  seal(text: Uint8Array): Uint8Array
  /**
   * Lança se o quadro for adulterado, repetido ou de outra sessão. O cliente descarta o quadro e
   * segue; se a sessão não puder mais continuar, quem fornece o canal chama `onClose`.
   */
  open(frame: Uint8Array): Uint8Array
  send(envelope: RelayEnvelopeV1): Promise<void>
  close(): void
}

export interface ChannelEvents {
  /** Envelope vindo do relé, ainda não conferido. Só vale depois que o canal abriu. */
  onEnvelope(envelope: unknown): void
  onClose(): void
}

export interface RelayClientOptions extends Pick<
  WsClientOptions,
  'answerTimeoutMs' | 'replayEvents' | 'replayBytes'
> {
  /** Deixa o aparelho responder aprovações; o resto segue só leitura (padrão `false`). */
  allowApprovals?: boolean
  /** Reconecta com uma sessão nova após a queda do canal (padrão `true`). */
  reconnectOnDrop?: boolean
  /** Abre um canal com sessão nova; chamado a cada `connect`. Rejeita quando não há rede. */
  openChannel: (events: ChannelEvents) => Promise<SealedChannel>
  /** Identificador opaco deste aparelho no relé. */
  device: string
  /** Identificador opaco do PC pareado no relé. */
  peer: string
  /** Validade de cada envelope enviado (padrão 60000), a mesma proposta para o comando remoto. */
  envelopeTtlMs?: number
}

const EXPIRING = new Set([
  'auth.hello',
  'harness.list',
  'queue.get',
  'queue.configured',
  'approval.list',
  'usage.get',
  'inbox.get',
])
const MAX_TIMER_MS = 2_147_483_647

/**
 * Cliente do núcleo pelo relé, só leitura por padrão. Uma queda reconecta com uma
 * sessão nova; `reconnectOnDrop: false` deixa a decisão de chamar `connect` de novo para quem
 * usa.
 */
export function createRelayCoreClient({
  openChannel,
  device,
  peer,
  envelopeTtlMs = 60_000,
  reconnectOnDrop = true,
  allowApprovals = false,
  ...settings
}: RelayClientOptions): CoreClient {
  const maxEnvelopeTtlMs = 8_640_000_000_000_000 - Date.now()
  const validEnvelopeTtlMs =
    Number.isSafeInteger(envelopeTtlMs) && envelopeTtlMs >= 1 && envelopeTtlMs <= maxEnvelopeTtlMs
      ? envelopeTtlMs
      : 60_000
  const answerTimeoutMs = settings.answerTimeoutMs ?? 10_000
  const route = { device, peer, envelopeTtlMs: validEnvelopeTtlMs }
  return readOnlyRemoteClient(
    createCoreClient(() => new RelaySocket(openChannel, route, answerTimeoutMs), {
      ...settings,
      reconnectOnDrop,
    }),
    { allowApprovals },
  )
}

type Route = Required<Pick<RelayClientOptions, 'device' | 'peer' | 'envelopeTtlMs'>>

class RelaySocket extends EventTarget implements CoreSocket {
  private readonly route: Route
  private readonly answerTimeoutMs: number
  private channel: SealedChannel | undefined
  private closed = false
  // Um comando por vez: o contador da assinatura e a sequência da cifra têm de sair em ordem.
  private outgoing = Promise.resolve()

  constructor(
    openChannel: RelayClientOptions['openChannel'],
    route: Route,
    answerTimeoutMs: number,
  ) {
    super()
    this.route = route
    this.answerTimeoutMs = Math.min(answerTimeoutMs, MAX_TIMER_MS)
    const events: ChannelEvents = {
      onEnvelope: (envelope) => {
        this.receive(envelope)
      },
      onClose: () => {
        if (!this.closed) this.dispatchEvent(new Event('close'))
      },
    }
    // Adiado para um `openChannel` que lance de forma síncrona também virar falha de conexão.
    void Promise.resolve()
      .then(() => openChannel(events))
      .then(
        (channel) => {
          if (this.closed) {
            channel.close()
            return
          }
          this.channel = channel
          this.dispatchEvent(new Event('open'))
        },
        () => {
          this.fail()
        },
      )
  }

  send(text: string) {
    const command = JSON.parse(text) as CommandRequestV1
    const deadline = EXPIRING.has(command.method) ? Date.now() + this.answerTimeoutMs : undefined
    this.outgoing = this.outgoing
      .then(() => this.transmit(command, deadline))
      .catch(() => {
        this.fail()
      })
  }

  close() {
    if (this.closed) return
    this.closed = true
    this.channel?.close()
  }

  private fail() {
    if (!this.closed) this.dispatchEvent(new CustomEvent('error', { detail: 'terminal' }))
  }

  private async transmit(command: CommandRequestV1, deadline?: number) {
    if (this.closed || !this.channel || this.isExpired(deadline)) return
    const { idempotency_key } = command.params._meta
    const withMeta = (_meta: CommandRequestV1['params']['_meta']): CommandRequestV1 => ({
      ...command,
      params: { ...command.params, _meta },
    })
    const remote = await this.channel.sign(withMeta({ idempotency_key, origin: 'remote' }))
    if (this.isClosed() || this.isExpired(deadline)) return
    const signed = withMeta({ idempotency_key, origin: 'remote', remote })
    const frame = this.channel.seal(new TextEncoder().encode(JSON.stringify(signed)))
    const now = Date.now()
    await this.channel.send({
      id: newUlid(now),
      from: this.route.device,
      to: this.route.peer,
      expires_at: new Date(now + this.route.envelopeTtlMs).toISOString(),
      ciphertext: encodeBase64(frame),
    })
  }

  private isClosed() {
    return this.closed
  }

  private isExpired(deadline?: number) {
    return deadline !== undefined && Date.now() >= deadline
  }

  private receive(envelope: unknown) {
    if (this.closed || !this.channel || !this.isFromPeer(envelope)) return
    let text: string
    try {
      const opened = this.channel.open(decodeBase64(envelope.ciphertext))
      text = new TextDecoder('utf-8', { fatal: true }).decode(opened)
    } catch {
      return
    }
    this.dispatchEvent(new MessageEvent('message', { data: text }))
  }

  /** Só poupa trabalho: o endereço não é autenticado, quem prova a origem é `open`. */
  private isFromPeer(value: unknown): value is RelayEnvelopeV1 {
    if (typeof value !== 'object' || value === null) return false
    const { from, to, ciphertext } = value as Partial<Record<keyof RelayEnvelopeV1, unknown>>
    return from === this.route.peer && to === this.route.device && typeof ciphertext === 'string'
  }
}
