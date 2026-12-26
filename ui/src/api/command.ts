import type { CoreClient, LocalCommandReply } from './client'
import type { CommandRequestV1 } from './contracts'
import { newUlid } from './ulid'

export class CommandRefusal extends Error {
  readonly code: number

  constructor(code: number) {
    super('command rejected')
    this.code = code
  }
}

/** Comando local novo, com chave de idempotência própria. Para reenviar, reenvie o mesmo objeto. */
export function newCommand(method: string, params: Record<string, unknown> = {}): CommandRequestV1 {
  return {
    jsonrpc: '2.0',
    id: newUlid(),
    method,
    params: { ...params, _meta: { idempotency_key: newUlid(), origin: 'local' } },
  }
}

/** Envia o comando e confere que a resposta é dele; a recusa vira `CommandRefusal`. */
export async function sendCommand(
  client: Pick<CoreClient, 'send'>,
  command: CommandRequestV1,
): Promise<LocalCommandReply & { error?: never }> {
  const { id } = command
  const response = await client.send(command)
  if (response.id !== id) throw new Error('unexpected response id')
  if (response.error) throw new CommandRefusal(response.error.code)
  return response as LocalCommandReply & { error?: never }
}
