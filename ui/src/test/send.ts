import { vi } from 'vitest'
import type { CoreClient } from '../api'

const spies = new WeakMap<object, ReturnType<typeof vi.fn<CoreClient['send']>>>()

/**
 * Spies on `client.send` without the inbox query, which the screen sends by itself on every
 * connection: the spy sees only what the test causes, and the client still answers the query.
 * Like `vi.spyOn`, a second call returns the same spy.
 */
export function spyOnSend(client: Pick<CoreClient, 'send'>) {
  const existing = spies.get(client)
  if (existing) return existing
  const original = client.send.bind(client)
  const send = vi.fn<CoreClient['send']>(original)
  client.send = (command) => (command.method === 'inbox.get' ? original(command) : send(command))
  spies.set(client, send)
  return send
}
