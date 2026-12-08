import type { CoreClient } from './client'
import { newCommand } from './command'
import { CommandRefusal } from './queueApprovals'
import { isUsageGet } from './wire'

export function usageApi(client: Pick<CoreClient, 'send'>) {
  return {
    /** Uso, cota e orçamento que o núcleo serve; só leitura. */
    async get() {
      const command = newCommand('usage.get')
      const response = await client.send(command)
      if (response.id !== command.id) throw new Error('unexpected response id')
      if (response.error) throw new CommandRefusal(response.error.code)
      if (!isUsageGet(response)) throw new Error('invalid usage response')
      return response.result
    },
  }
}
