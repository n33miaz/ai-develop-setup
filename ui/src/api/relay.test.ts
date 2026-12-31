import Ajv2020, { type AnySchema } from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { REMOTE_ORIGIN_REFUSED } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import type { RelayEnvelopeV1 } from '../../../contracts/generated/ts/relay.envelope.v1'
import { decodeBase64, encodeBase64 } from './base64'
import { newCommand } from './command'
import type { CommandRequestV1 } from './contracts'
import { createRelayCoreClient, type ChannelEvents, type SealedChannel } from './relay'
import { newUlid } from './ulid'
import { event } from './ws.helpers'

const PHONE = 'device-phone'
const PC = 'device-pc'

const schemas = import.meta.glob<AnySchema>('../../../contracts/schemas/*.schema.json', {
  eager: true,
  import: 'default',
})
const ajv = new Ajv2020({ strict: true, strictRequired: false, allowUnionTypes: true })
addFormats(ajv)
for (const schema of Object.values(schemas)) ajv.addSchema(schema)
function valid(urn: string, message: unknown) {
  const validate = ajv.getSchema(urn)
  if (!validate) throw new Error('missing schema')
  expect(validate(message), JSON.stringify(validate.errors)).toBe(true)
}

/**
 * One session of the paired PC. A frame is only a ticket for a text kept here, so nothing is
 * encrypted: this covers how the client uses the channel, not the channel itself.
 */
class FakeSession implements SealedChannel {
  readonly envelopes: RelayEnvelopeV1[] = []
  readonly commands: CommandRequestV1[] = []
  readonly close = vi.fn()
  readonly events: ChannelEvents
  private readonly texts = new Map<string, Uint8Array>()
  private counter = 0

  constructor(events: ChannelEvents) {
    this.events = events
  }

  sign = vi.fn((command: CommandRequestV1) => {
    expect(command.params._meta).toEqual({
      idempotency_key: command.params._meta.idempotency_key,
      origin: 'remote',
    })
    this.counter += 1
    return Promise.resolve({
      device_id: PHONE,
      signature: `${'A'.repeat(86)}==`,
      nonce: `${'A'.repeat(22)}==`,
      counter: this.counter,
      expires_at: '2030-01-02T03:05:05Z',
    })
  })

  seal = vi.fn((text: Uint8Array) => {
    const frame = crypto.getRandomValues(new Uint8Array(24))
    this.texts.set(encodeBase64(frame), text)
    return frame
  })

  open = vi.fn((frame: Uint8Array) => {
    const ticket = encodeBase64(frame)
    const text = this.texts.get(ticket)
    if (!text) throw new Error('frame refused')
    this.texts.delete(ticket)
    return text
  })

  send = vi.fn((envelope: RelayEnvelopeV1) => {
    valid('urn:ads:relay:envelope:1', envelope)
    const text = new TextDecoder().decode(this.open(decodeBase64(envelope.ciphertext)))
    const command = JSON.parse(text) as CommandRequestV1
    valid(`urn:ads:command:${command.method}:1`, command)
    this.envelopes.push(envelope)
    this.commands.push(command)
    return Promise.resolve()
  })

  envelope(message: unknown): RelayEnvelopeV1 {
    return this.wrap(new TextEncoder().encode(JSON.stringify(message)))
  }

  wrap(text: Uint8Array): RelayEnvelopeV1 {
    return {
      id: newUlid(),
      from: PC,
      to: PHONE,
      expires_at: '2030-01-02T03:09:05Z',
      ciphertext: encodeBase64(this.seal(text)),
    }
  }

  deliver(message: unknown) {
    this.events.onEnvelope(this.envelope(message))
  }
}

function setup(
  settings: {
    allowApprovals?: boolean
    answerTimeoutMs?: number
    envelopeTtlMs?: number
    reconnectOnDrop?: boolean
  } = {},
) {
  const sessions: FakeSession[] = []
  const openChannel = vi.fn((events: ChannelEvents): Promise<SealedChannel> => {
    const session = new FakeSession(events)
    sessions.push(session)
    return Promise.resolve(session)
  })
  const client = createRelayCoreClient({ openChannel, device: PHONE, peer: PC, ...settings })
  const latest = () => {
    const session = sessions.at(-1)
    if (!session) throw new Error('no session')
    return session
  }
  return { client, openChannel, latest }
}

async function connected(settings?: Parameters<typeof setup>[0]) {
  const context = setup(settings)
  await context.client.connect()
  return { ...context, session: context.latest() }
}

const configured = (id: string, queue_id = 'queue-a') => ({
  jsonrpc: '2.0',
  id,
  result: { queue_id },
})
const inbox = () => newCommand('queue.configured')
const sent = (session: FakeSession, count: number) =>
  vi.waitFor(() => {
    expect(session.commands).toHaveLength(count)
  })

/** Makes the next signature wait until the returned function is called. */
function holdSignature(session: FakeSession) {
  const signNow = session.sign.getMockImplementation()
  if (!signNow) throw new Error('missing signer')
  let release: () => void = () => undefined
  const held = new Promise<void>((resolve) => {
    release = resolve
  })
  session.sign.mockImplementationOnce(async (command) => {
    await held
    return signNow(command)
  })
  return () => {
    release()
  }
}

afterEach(() => {
  vi.useRealTimers()
})

describe('relay client', () => {
  it('sends a signed remote query in an envelope and returns its answer', async () => {
    const { client, session } = await connected()
    const query = inbox()
    const answer = client.send(query)
    await sent(session, 1)
    expect(session.commands[0]).toMatchObject({
      id: query.id,
      method: 'queue.configured',
      params: { _meta: { origin: 'remote', remote: { device_id: PHONE, counter: 1 } } },
    })
    expect(session.envelopes[0]).toMatchObject({ from: PHONE, to: PC })
    session.deliver(configured(query.id))
    await expect(answer).resolves.toEqual(configured(query.id))
  })

  it('lists the tools and follows a stream through the relay', async () => {
    const { client, session } = await connected()
    const listed = client.listHarnesses()
    const seen: number[] = []
    client.subscribe('session/session-a', 0, ({ seq }) => seen.push(seq))
    await sent(session, 2)
    const result = { harnesses: ['tool-a'], workdir_aliases: ['docs'] }
    session.deliver({ jsonrpc: '2.0', id: session.commands[0]?.id, result })
    await expect(listed).resolves.toEqual(result)
    session.deliver(event(1))
    session.deliver(event(2))
    expect(seen).toEqual([1, 2])
  })

  it('refuses a write without signing or sending it', async () => {
    const { client, session } = await connected()
    const command = newCommand('queue.stop', { queue_id: 'queue-a' })
    await expect(client.send(command)).resolves.toMatchObject({
      id: command.id,
      error: { code: REMOTE_ORIGIN_REFUSED },
    })
    expect(session.sign).not.toHaveBeenCalled()
    expect(session.send).not.toHaveBeenCalled()
  })

  const approve = () =>
    newCommand('approval.answer', {
      action_id: 'act-03',
      approval_id: 'appr-03',
      plan_hash: `sha256:${'a'.repeat(64)}`,
      decision: 'approve',
    })

  it.each([undefined, false])(
    'refuses an approval answer unless approvals are allowed (%s)',
    async (allowApprovals) => {
      const { client, session } = await connected(
        allowApprovals === undefined ? {} : { allowApprovals },
      )
      const command = approve()
      await expect(client.send(command)).resolves.toMatchObject({
        id: command.id,
        error: { code: REMOTE_ORIGIN_REFUSED },
      })
      expect(session.sign).not.toHaveBeenCalled()
      expect(session.send).not.toHaveBeenCalled()
    },
  )

  it('sends a signed approval answer when approvals are allowed, and no other write', async () => {
    const { client, session } = await connected({ allowApprovals: true })
    const command = approve()
    client.send(command).catch(() => undefined)
    await sent(session, 1)
    expect(session.commands[0]).toMatchObject({
      id: command.id,
      method: 'approval.answer',
      params: { _meta: { origin: 'remote', remote: { device_id: PHONE } } },
    })
    await expect(
      client.send(newCommand('queue.stop', { queue_id: 'queue-a' })),
    ).resolves.toMatchObject({ error: { code: REMOTE_ORIGIN_REFUSED } })
    expect(session.sign).toHaveBeenCalledOnce()
    client.disconnect()
  })

  it('gives each envelope the configured validity', async () => {
    vi.useFakeTimers({ now: new Date('2030-01-02T03:04:05Z') })
    for (const [settings, expires] of [
      [{}, '2030-01-02T03:05:05.000Z'],
      [{ envelopeTtlMs: 5000 }, '2030-01-02T03:04:10.000Z'],
    ] as const) {
      const { client, session } = await connected(settings)
      client.send(inbox()).catch(() => undefined)
      await vi.advanceTimersByTimeAsync(0)
      expect(session.envelopes[0]?.expires_at).toBe(expires)
      client.disconnect()
    }
  })

  it.each([NaN, Infinity, 1e16, 0])(
    'uses the default validity for invalid TTL %s',
    async (envelopeTtlMs) => {
      vi.useFakeTimers({ now: new Date('2030-01-02T03:04:05Z') })
      const { client, session } = await connected({ envelopeTtlMs })
      client.send(inbox()).catch(() => undefined)
      await vi.advanceTimersByTimeAsync(0)
      expect(session.envelopes[0]?.expires_at).toBe('2030-01-02T03:05:05.000Z')
    },
  )

  it('signs and seals one command at a time, in the order of the calls', async () => {
    const { client, session } = await connected()
    const first = inbox()
    const second = newCommand('inbox.get')
    const release = holdSignature(session)
    client.send(first).catch(() => undefined)
    client.send(second).catch(() => undefined)
    await vi.waitFor(() => {
      expect(session.sign).toHaveBeenCalledOnce()
    })
    expect(session.seal).not.toHaveBeenCalled()
    release()
    await sent(session, 2)
    expect(session.commands.map(({ id }) => id)).toEqual([first.id, second.id])
  })

  describe('answers', () => {
    it('matches answers that arrive out of order', async () => {
      const { client, session } = await connected()
      const [first, second] = [inbox(), inbox()]
      const answers = [client.send(first), client.send(second)]
      await sent(session, 2)
      session.deliver(configured(second.id, 'queue-b'))
      session.deliver(configured(first.id, 'queue-a'))
      await expect(Promise.all(answers)).resolves.toEqual([
        configured(first.id, 'queue-a'),
        configured(second.id, 'queue-b'),
      ])
    })

    it('ignores an answer that no query is waiting for', async () => {
      const { client, session } = await connected()
      const query = inbox()
      const answer = client.send(query)
      await sent(session, 1)
      session.deliver(configured(newUlid(), 'queue-other'))
      expect(client.getState()).toBe('connected')
      session.deliver(configured(query.id))
      await expect(answer).resolves.toEqual(configured(query.id))
    })

    it('disconnects when the answer has the shape of another query', async () => {
      const { client, openChannel, session } = await connected()
      const query = newCommand('inbox.get')
      const answer = client.send(query)
      await sent(session, 1)
      session.deliver(configured(query.id))
      await expect(answer).rejects.toMatchObject({ code: 'not_connected' })
      expect(client.getState()).toBe('disconnected')
      expect(openChannel).toHaveBeenCalledOnce()
    })

    it('times out a query and drops its late answer', async () => {
      vi.useFakeTimers()
      const { client, session } = await connected({ answerTimeoutMs: 50 })
      const query = inbox()
      const refused = expect(client.send(query)).rejects.toMatchObject({ code: 'timeout' })
      await vi.advanceTimersByTimeAsync(50)
      await refused
      session.deliver(configured(query.id))
      expect(client.getState()).toBe('connected')
      const next = inbox()
      const answer = client.send(next)
      await vi.advanceTimersByTimeAsync(0)
      session.deliver(configured(next.id))
      await expect(answer).resolves.toEqual(configured(next.id))
    })

    it('does not seal or send a query whose signature finishes after its timeout', async () => {
      vi.useFakeTimers()
      const { client, session } = await connected({ answerTimeoutMs: 50 })
      const release = holdSignature(session)
      const answer = client.send(inbox())
      const refused = expect(answer).rejects.toMatchObject({ code: 'timeout' })
      await vi.advanceTimersByTimeAsync(0)
      expect(session.sign).toHaveBeenCalledOnce()
      await vi.advanceTimersByTimeAsync(51)
      await refused
      release()
      await vi.advanceTimersByTimeAsync(0)
      expect(session.seal).not.toHaveBeenCalled()
      expect(session.send).not.toHaveBeenCalled()
    })
  })

  describe('frames that are refused', () => {
    const altered = (envelope: RelayEnvelopeV1) => {
      const frame = decodeBase64(envelope.ciphertext)
      frame[0] = (frame[0] ?? 0) ^ 1
      return { ...envelope, ciphertext: encodeBase64(frame) }
    }

    it.each<[string, (genuine: RelayEnvelopeV1, session: FakeSession) => unknown]>([
      ['an altered frame', altered],
      ['a ciphertext that is not base64', (genuine) => ({ ...genuine, ciphertext: '*' })],
      ['bytes that are not text', (_, session) => session.wrap(Uint8Array.of(0xff))],
      ['an envelope without ciphertext', () => ({ from: PC, to: PHONE })],
      ['something that is not an envelope', () => null],
    ])('drops %s and still accepts the genuine answer', async (_, forge) => {
      const { client, session } = await connected()
      const query = inbox()
      let settled = false
      const answer = client.send(query).finally(() => {
        settled = true
      })
      await sent(session, 1)
      const genuine = session.envelope(configured(query.id))
      session.events.onEnvelope(forge(genuine, session))
      await Promise.resolve()
      expect(settled).toBe(false)
      expect(client.getState()).toBe('connected')
      session.events.onEnvelope(genuine)
      await expect(answer).resolves.toEqual(configured(query.id))
    })

    it.each([
      ['another sender', { from: 'device-other' }],
      ['another addressee', { to: 'device-other' }],
    ])('does not open an envelope with %s', async (_, address) => {
      const { client, session } = await connected()
      const query = inbox()
      client.send(query).catch(() => undefined)
      await sent(session, 1)
      session.open.mockClear()
      session.events.onEnvelope({ ...session.envelope(configured(query.id)), ...address })
      expect(session.open).not.toHaveBeenCalled()
    })

    it('delivers no event from a frame that is altered or repeated', async () => {
      const { client, session } = await connected()
      const onEvent = vi.fn()
      client.subscribe('session/session-a', 0, onEvent)
      const genuine = session.envelope(event(1))
      session.events.onEnvelope(altered(genuine))
      expect(onEvent).not.toHaveBeenCalled()
      session.events.onEnvelope(genuine)
      session.events.onEnvelope(genuine)
      expect(onEvent).toHaveBeenCalledOnce()
      expect(client.getState()).toBe('connected')
    })
  })

  describe('connection', () => {
    it('reconnects with a new session after a channel drop by default', async () => {
      const { client, openChannel, latest, session } = await connected()

      session.events.onClose()

      await vi.waitFor(() => {
        expect(openChannel).toHaveBeenCalledTimes(2)
        expect(client.getState()).toBe('connected')
      })
      expect(latest()).not.toBe(session)
    })

    it('stays disconnected after a channel drop when reconnect is disabled', async () => {
      const { client, openChannel, session } = await connected({ reconnectOnDrop: false })

      session.events.onClose()

      expect(client.getState()).toBe('disconnected')
      expect(openChannel).toHaveBeenCalledOnce()
    })

    it.each<[string, () => Promise<SealedChannel>]>([
      ['rejects', () => Promise.reject(new Error('offline'))],
      [
        'throws',
        () => {
          throw new Error('offline')
        },
      ],
    ])('stays disconnected when opening the channel %s, then connects', async (_, offline) => {
      const { client, openChannel } = setup()
      openChannel.mockImplementationOnce(offline)
      await expect(client.connect()).rejects.toMatchObject({ code: 'not_connected' })
      expect(client.getState()).toBe('disconnected')
      await expect(client.send(inbox())).rejects.toMatchObject({ code: 'not_connected' })
      await client.connect()
      expect(client.getState()).toBe('connected')
    })

    it('fails the open queries on a drop and reconnects with a new session', async () => {
      const { client, openChannel, session, latest } = await connected({
        reconnectOnDrop: false,
      })
      const generation = client.getGeneration()
      const lost = inbox()
      const answer = client.send(lost)
      await sent(session, 1)
      const late = session.envelope(configured(lost.id))
      session.events.onClose()
      await expect(answer).rejects.toMatchObject({ code: 'not_connected' })
      expect(client.getState()).toBe('disconnected')
      expect(session.close).toHaveBeenCalledOnce()
      expect(openChannel).toHaveBeenCalledOnce()

      await client.connect()
      expect(client.getGeneration()).toBe(generation + 1)
      const current = latest()
      expect(current).not.toBe(session)
      session.open.mockClear()
      session.events.onEnvelope(late)
      session.events.onClose()
      expect(session.open).not.toHaveBeenCalled()
      expect(client.getState()).toBe('connected')

      const query = inbox()
      const next = client.send(query)
      await sent(current, 1)
      current.deliver(configured(query.id))
      await expect(next).resolves.toEqual(configured(query.id))
    })

    it('closes a channel that opens after the client gave up', async () => {
      const { client, latest } = setup()
      const attempt = client.connect()
      client.disconnect()
      await expect(attempt).rejects.toMatchObject({ code: 'not_connected' })
      await vi.waitFor(() => {
        expect(latest().close).toHaveBeenCalledOnce()
      })
      expect(client.getState()).toBe('disconnected')
    })

    it.each<[string, (session: FakeSession, error: Error) => unknown]>([
      ['sign', ({ sign }, error) => sign.mockRejectedValueOnce(error)],
      ['send', ({ send }, error) => send.mockRejectedValueOnce(error)],
    ])('disconnects when the channel fails to %s', async (_, breakStep) => {
      const { client, openChannel, session } = await connected()
      breakStep(session, new Error('channel failure'))
      await expect(client.send(inbox())).rejects.toMatchObject({ code: 'not_connected' })
      expect(client.getState()).toBe('disconnected')
      expect(session.close).toHaveBeenCalledOnce()
      expect(openChannel).toHaveBeenCalledOnce()
    })

    it('sends nothing when it disconnects while a command is being signed', async () => {
      const { client, session } = await connected()
      const release = holdSignature(session)
      const answer = client.send(inbox())
      await vi.waitFor(() => {
        expect(session.sign).toHaveBeenCalledOnce()
      })
      client.disconnect()
      await expect(answer).rejects.toMatchObject({ code: 'not_connected' })
      release()
      await new Promise((resolve) => setTimeout(resolve))
      expect(session.seal).not.toHaveBeenCalled()
      expect(session.send).not.toHaveBeenCalled()
    })
  })
})
