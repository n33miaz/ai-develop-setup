import { useEffect, useState } from 'react'
import type { ConnectionState, CoreClient } from '../../api/client'
import { inboxApi } from '../../api/inbox'
import type { InboxCountsValue } from './InboxCounts'

/** Consulta as contagens a cada conexão e a cada `refreshMs`; qualquer falha é "indisponível". */
export function useInboxCounts(
  client: CoreClient,
  live: boolean,
  connection: ConnectionState,
  generation: number,
  refreshMs: number,
): InboxCountsValue {
  const [answer, setAnswer] = useState<{ generation: number; value: InboxCountsValue } | null>(null)
  const connected = live && connection === 'connected'
  useEffect(() => {
    if (!connected) return
    let latest = 0
    const load = () => {
      latest += 1
      const request = latest
      const show = (value: InboxCountsValue) => {
        if (request === latest) setAnswer({ generation, value })
      }
      inboxApi(client)
        .get()
        .then(show, () => {
          show(null)
        })
    }
    load()
    const timer = setInterval(load, refreshMs)
    return () => {
      latest = -1
      clearInterval(timer)
    }
  }, [client, connected, generation, refreshMs])
  if (!connected) return connection === 'connecting' ? 'loading' : null
  return answer?.generation === generation ? answer.value : 'loading'
}
