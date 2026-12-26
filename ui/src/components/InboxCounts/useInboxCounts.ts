import { useEffect, useState } from 'react'
import type { ConnectionState, CoreClient } from '../../api/client'
import { inboxApi } from '../../api/inbox'
import type { InboxCountsValue } from './InboxCounts'

// Acima do teto, o temporizador do navegador dispara quase sem intervalo.
export function inboxRefreshInterval(configured: unknown): number {
  const value = Number(configured ?? 60000)
  return value >= 1000 && value <= 2_147_483_647 ? value : 60000
}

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
    let active = true
    // Uma consulta por vez: a resposta lenta não é descartada pela seguinte.
    let waiting = false
    const load = () => {
      if (waiting) return
      waiting = true
      const show = (value: InboxCountsValue) => {
        waiting = false
        if (active) setAnswer({ generation, value })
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
      active = false
      clearInterval(timer)
    }
  }, [client, connected, generation, refreshMs])
  if (!connected) return connection === 'connecting' ? 'loading' : null
  return answer?.generation === generation ? answer.value : 'loading'
}
