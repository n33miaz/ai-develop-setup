import { REMOTE_ORIGIN_REFUSED } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import type { CoreClient } from './client'

/** Lista permitida: um método novo fica de fora até alguém confirmar que ele só lê. */
const QUERIES: ReadonlySet<string> = new Set([
  'approval.list',
  'harness.list',
  'inbox.get',
  'queue.configured',
  'queue.get',
  'usage.get',
])

/**
 * Cliente de um aparelho remoto pareado, só leitura. Não substitui a recusa no núcleo: só evita
 * que a interface envie o que não é consulta.
 */
export function readOnlyRemoteClient(
  client: CoreClient,
  options: { allowApprovals?: boolean } = {},
): CoreClient {
  const allowApprovals = options.allowApprovals ?? false
  return {
    getState: () => client.getState(),
    getGeneration: () => client.getGeneration(),
    onStateChange: (listener) => client.onStateChange(listener),
    connect: () => client.connect(),
    disconnect: () => {
      client.disconnect()
    },
    subscribe: (...subscription) => client.subscribe(...subscription),
    listHarnesses: () => client.listHarnesses(),
    send: (command) =>
      QUERIES.has(command.method) || (allowApprovals && command.method === 'approval.answer')
        ? client.send(command)
        : Promise.resolve({
            jsonrpc: '2.0',
            id: command.id,
            error: { code: REMOTE_ORIGIN_REFUSED, message: 'read-only remote client' },
          }),
  }
}
