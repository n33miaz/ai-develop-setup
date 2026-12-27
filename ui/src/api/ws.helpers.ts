import Ajv2020, { type AnySchema } from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { expect } from 'vitest'
import type { CommandRequestV1 } from './contracts'
import { createFakeCoreClient } from './fake'
import { createWsCoreClient } from './ws'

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

export class FakeSocket extends EventTarget {
  sent: CommandRequestV1[] = []
  send(text: string) {
    const command = JSON.parse(text) as CommandRequestV1
    valid(`urn:ads:command:${command.method}:1`, command)
    this.sent.push(command)
  }
  close() {
    this.dispatchEvent(new Event('close'))
  }
  receive(message: unknown) {
    valid('urn:ads:contract:local-api.server-message:14', message)
    this.receiveRaw(message)
  }
  /** Entrega sem conferir: simula um núcleo que manda o que o contrato não aceita. */
  receiveRaw(message: unknown) {
    this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(message) }))
  }
  answer(index: number) {
    this.receive({
      jsonrpc: '2.0',
      id: this.sent[index]?.id,
      result: { accepted: true, replayed: false },
    })
  }
}

export const token = 'a'.repeat(43)
export function setup(listTimeoutMs?: number) {
  const socket = new FakeSocket()
  const urls: string[] = []
  const client = createWsCoreClient({
    url: 'ws://127.0.0.1:12345',
    token,
    ...(listTimeoutMs === undefined ? {} : { listTimeoutMs }),
    socketFactory: (url) => {
      urls.push(url)
      return socket
    },
  })
  return { socket, client, urls }
}
export async function connected(listTimeoutMs?: number) {
  const context = setup(listTimeoutMs)
  const ready = context.client.connect()
  context.socket.dispatchEvent(new Event('open'))
  context.socket.answer(0)
  await ready
  return context
}
export function event(seq: number, stream = 'session/session-a') {
  const fake = createFakeCoreClient()
  return {
    ...fake.emit({
      data_class: 'private',
      type: 'urn:ads:event:session.output:1',
      stream,
      data: {
        session_id: stream.split('/')[1],
        offset: 0,
        length: 1,
        payload: 'YQ==',
        encoding: 'base64',
      },
    }),
    seq,
  }
}
