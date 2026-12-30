import { describe, expect, it } from 'vitest'
import { newCommand } from './command'
import { createWsCoreClient } from './ws'
import { FakeSocket, connected, setup, token } from './ws.helpers'

describe('local WebSocket client', () => {
  it('ignores an old socket after a new connection starts', async () => {
    const first = new FakeSocket()
    const second = new FakeSocket()
    let attempts = 0
    const client = createWsCoreClient({
      url: 'ws://localhost:12345',
      token,
      socketFactory: () => (attempts++ === 0 ? first : second),
    })
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    client.disconnect()
    const ready = client.connect()
    await rejected
    expect(client.connect()).toBe(ready)
    first.dispatchEvent(new Event('open'))
    expect(first.sent).toHaveLength(0)
    second.dispatchEvent(new Event('open'))
    second.answer(0)
    await ready
    first.close()
    expect(client.getState()).toBe('connected')
  })
  it('authenticates before connecting or sending another command', async () => {
    const { client, socket, urls } = setup()
    const ready = client.connect()
    expect(client.connect()).toBe(ready)
    expect(client.getState()).toBe('connecting')
    await expect(
      client.send(newCommand('session.close', { session_id: 'session-a' })),
    ).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new Event('open'))
    expect(socket.sent).toHaveLength(1)
    expect(socket.sent[0]).toMatchObject({ method: 'auth.hello', params: { token } })
    expect(urls).toEqual(['ws://127.0.0.1:12345/'])
    socket.answer(0)
    await ready
    expect(client.getState()).toBe('connected')
  })
  it('rejects pending requests and announces disconnection on transport failure', async () => {
    const { client, socket } = await connected()
    const states: string[] = []
    client.onStateChange((state) => states.push(state))
    const pending = client.send(
      newCommand('session.write', { session_id: 'session-a', data: 'YQ==' }),
    )
    const rejected = expect(pending).rejects.toThrow('core disconnected')
    socket.close()
    await rejected
    expect(client.getState()).toBe('link_unavailable')
    expect(states).toEqual(['link_unavailable'])
  })
  it('settles a connection cancelled before the socket opens', async () => {
    const { client } = setup()
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    client.disconnect()
    await rejected
    expect(client.getState()).toBe('disconnected')
  })
  it('does not expose server authentication errors', async () => {
    const { client, socket } = setup()
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new Event('open'))
    socket.receive({ jsonrpc: '2.0', id: socket.sent[0]?.id, error: { code: -1, message: token } })
    await rejected
  })
  it('refuses to authenticate when the hello reply is a tool list', async () => {
    const { client, socket } = setup()
    const rejected = expect(client.connect()).rejects.toThrow('core disconnected')
    socket.dispatchEvent(new Event('open'))
    socket.receive({
      jsonrpc: '2.0',
      id: socket.sent[0]?.id,
      result: { harnesses: [], workdir_aliases: [] },
    })
    await rejected
  })
  it.each([
    'ws://127.0.0.1:12345/?token=secret',
    'ws://example.test',
    'ws://user:secret@localhost:12345',
  ])('rejects an unsafe endpoint without echoing it', (url) => {
    expect(() => createWsCoreClient({ url, token })).toThrow('invalid local endpoint')
  })
})
