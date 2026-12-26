import { describe, expect, it } from 'vitest'
import type { ContractLocalApiServerMessageV14 } from './contracts'
import type { Reply } from './ws'

type ServerReply = Extract<ContractLocalApiServerMessageV14, { jsonrpc: '2.0' }>

// Checked by tsc in the build: a command response in the server message that the client
// reply union does not cover makes this assignment fail to compile.
const acceptsEveryServerReply = (reply: ServerReply): Reply => reply

// Also checked by tsc: the server message must carry the optional session of queue.get.
type QueueGetReply = Extract<ServerReply, { result: { policy: unknown } }>
const runningSession = (reply: QueueGetReply): string | undefined => reply.result.running_session_id

describe('reply union', () => {
  it('covers every command response of the server message', () => {
    const reply: ServerReply = {
      jsonrpc: '2.0',
      id: '01JD0000000000000000000000',
      result: { moved: [], failed: null, not_attempted: [] },
    }
    expect(acceptsEveryServerReply(reply)).toBe(reply)
  })

  it('accepts queue.get with and without a running session', () => {
    const running: QueueGetReply = {
      jsonrpc: '2.0',
      id: '01JD0000000000000000000000',
      result: {
        queue_id: 'queue-1',
        state: 'enabled',
        policy: null,
        running_session_id: 'session-1',
        tasks: [],
        more_tasks: false,
      },
    }
    const idle: QueueGetReply = {
      jsonrpc: '2.0',
      id: '01JD0000000000000000000000',
      result: { queue_id: 'queue-1', state: 'stopped', policy: null, tasks: [], more_tasks: false },
    }
    expect(runningSession(running)).toBe('session-1')
    expect(runningSession(idle)).toBeUndefined()
  })
})
