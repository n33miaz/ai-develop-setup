import { act, render } from '@testing-library/react'
import { expect, vi } from 'vitest'
import {
  createFakeCoreClient,
  type CommandRequestV1,
  type CommandResponseV2,
  type FakeCoreClient,
  type SubscriptionEndCode,
} from '../api'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'

export const CATALOG = { harnesses: ['claude'], workdir_aliases: ['default'] }

export function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

/** Cliente cuja queda e volta chegam à tela como um só aviso, sem o estado desconectado no meio. */
export function quietReconnect() {
  const fake = createFakeCoreClient(CATALOG)
  const listeners = new Set<(state: ReturnType<FakeCoreClient['getState']>) => void>()
  let muted = false
  fake.onStateChange((state) => {
    if (!muted) for (const listener of [...listeners]) listener(state)
  })
  const client: FakeCoreClient = {
    ...fake,
    onStateChange(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
  // `notify = false`: a tela nem fica sabendo da reconexão (renderização velha).
  const reconnect = async (notify = true) => {
    muted = true
    fake.disconnect()
    await fake.connect()
    muted = false
    if (notify) for (const listener of [...listeners]) listener(fake.getState())
  }
  return { client, reconnect }
}

export function created(client: FakeCoreClient, id: string, name: string) {
  client.emit({
    type: 'urn:ads:event:session.created:1',
    stream: `session/${id}`,
    data: { session_id: id, harness: 'claude', display_name: name },
  })
}

export function exited(client: FakeCoreClient, id: string) {
  client.emit({
    type: 'urn:ads:event:session.ended:1',
    stream: `session/${id}`,
    data: { session_id: id, reason: 'exit', exit_code: 0 },
  })
}

/**
 * Encerra cada assinatura de sessão individualmente, como o cliente real: o fim só chega a uma
 * assinatura ainda ativa e a desliga. Conta os cancelamentos feitos pela tela.
 */
export function trackSubscriptions(client: FakeCoreClient) {
  const ends: { stream: string; end: (code: SubscriptionEndCode) => boolean }[] = []
  const stopped: string[] = []
  const original = client.subscribe.bind(client)
  vi.spyOn(client, 'subscribe').mockImplementation((stream, afterSeq, onEvent, onEnd) => {
    const stop = original(stream, afterSeq, onEvent)
    let active = true
    if (onEnd)
      ends.push({
        stream,
        end: (code) => {
          if (!active) return false
          active = false
          stop()
          onEnd(code)
          return true
        },
      })
    return () => {
      if (onEnd && active) stopped.push(stream)
      active = false
      stop()
    }
  })
  return { ends, stopped }
}

export const accepted = (command: CommandRequestV1 | undefined): CommandResponseV2 => ({
  jsonrpc: '2.0',
  id: command?.id ?? '',
  result: { accepted: true, replayed: false },
})

/** Sessões dos fluxos dados; as assinaturas nos índices de `closing` recebem -32013. */
export async function renderClosing(
  client: FakeCoreClient,
  ends: readonly { end: (code: SubscriptionEndCode) => void }[],
  ids: readonly string[],
  closing: readonly number[],
) {
  const view = render(
    <I18nContext value={createTranslator('en')}>
      <App
        client={client}
        live
        sessionStreams={ids.map((id) => `session/${id}`)}
        closeTimeoutMs={50}
      />
    </I18nContext>,
  )
  await act(async () => {
    await Promise.resolve()
  })
  expect(client.getState()).toBe('connected')
  act(() => {
    for (const id of new Set(ids)) created(client, id, `Session ${id.slice(-1).toUpperCase()}`)
    for (const index of closing) ends[index]?.end(-32013)
  })
  return view
}
