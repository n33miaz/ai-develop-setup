import type { CoreClient } from './client'
import { newCommand, sendCommand } from './command'
import { isUsageGet } from './wire'

export function usageApi(client: Pick<CoreClient, 'send'>) {
  return {
    /** Uso, cota e orçamento que o núcleo serve; só leitura. */
    async get() {
      const response = await sendCommand(client, newCommand('usage.get'))
      if (!isUsageGet(response)) throw new Error('invalid usage response')
      return response.result
    },
  }
}
