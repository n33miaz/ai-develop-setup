import { describe, expect, it } from 'vitest'
import type { ContractLocalApiServerMessageV12 } from './contracts'
import type { Reply } from './ws'

type ServerReply = Extract<ContractLocalApiServerMessageV12, { jsonrpc: '2.0' }>

// Checked by tsc in the build: a command response in the server message that the client
// reply union does not cover makes this assignment fail to compile.
const acceptsEveryServerReply = (reply: ServerReply): Reply => reply

describe('reply union', () => {
  it('covers every command response of the server message', () => {
    const reply: ServerReply = {
      jsonrpc: '2.0',
      id: '01JD0000000000000000000000',
      result: { moved: [], failed: null, not_attempted: [] },
    }
    expect(acceptsEveryServerReply(reply)).toBe(reply)
  })
})
