import type { CoreClient } from './client'
import { newCommand, sendCommand } from './command'
import { isInboxGet } from './wire'

export function inboxApi(client: Pick<CoreClient, 'send'>) {
  return {
    /** Contagens da caixa de entrada; `null` quando o núcleo não tem uma que valha mostrar. */
    async get() {
      const response = await sendCommand(client, newCommand('inbox.get'))
      if (!isInboxGet(response)) throw new Error('invalid inbox response')
      return response.result.counts
    },
  }
}
