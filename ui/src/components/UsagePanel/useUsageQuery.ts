import { useEffect, useMemo, useState } from 'react'
import type { ConnectionState, CoreClient } from '../../api/client'
import { METHOD_NOT_FOUND } from '../../api/contracts'
import { CommandRefusal } from '../../api/queueApprovals'
import { usageApi } from '../../api/usage'
import { servedUsage } from './served'
import type { UsageQueryState } from './UsagePanel'

/** Consulta o consumo a cada abertura do painel e a cada conexão enquanto ele já foi aberto. */
export function useUsageQuery(
  client: CoreClient,
  live: boolean,
  connection: ConnectionState,
  generation: number,
) {
  const usage = useMemo(() => usageApi(client), [client])
  const [opened, setOpened] = useState(0)
  const [answer, setAnswer] = useState<{
    generation: number
    opened: number
    value: ReturnType<typeof servedUsage> | 'failed' | 'unavailable'
  } | null>(null)
  useEffect(() => {
    if (!live || connection !== 'connected' || opened === 0) return
    let active = true
    const show = (value: NonNullable<typeof answer>['value']) => {
      if (active) setAnswer({ generation, opened, value })
    }
    usage.get().then(
      (result) => {
        show(servedUsage(result))
      },
      (error: unknown) => {
        const unsupported = error instanceof CommandRefusal && error.code === METHOD_NOT_FOUND
        show(unsupported ? 'unavailable' : 'failed')
      },
    )
    return () => {
      active = false
    }
  }, [usage, live, connection, generation, opened])

  const current =
    live && connection === 'connected' && answer?.generation === generation ? answer : null
  // Ao reabrir, os valores anteriores ficam à vista enquanto a nova consulta corre.
  const served = typeof current?.value === 'object' ? current.value : null
  const state: UsageQueryState =
    connection !== 'connected' && connection !== 'connecting'
      ? 'failed'
      : current?.opened !== opened
        ? 'loading'
        : typeof current.value === 'string'
          ? current.value
          : 'ready'

  const open = () => {
    setOpened((count) => count + 1)
  }

  return { served, state, open }
}
