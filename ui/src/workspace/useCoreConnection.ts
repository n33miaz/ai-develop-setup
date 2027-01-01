import { useEffect, useState } from 'react'
import {
  HarnessListError,
  useConnectionGeneration,
  useConnectionState,
  type ConnectionState,
  type CoreClient,
  type HarnessCatalog,
  type HarnessListFailure,
} from '../api'

export interface CoreConnection {
  connection: ConnectionState
  generation: number
  /** A lista de ferramentas da conexão atual, o motivo da falha ou `null` enquanto não há resposta. */
  catalog: HarnessCatalog | HarnessListFailure | null
}

/** Mantém o cliente conectado enquanto `live` e consulta as ferramentas a cada conexão. */
export function useCoreConnection(client: CoreClient, live: boolean): CoreConnection {
  const connection = useConnectionState(client)
  const generation = useConnectionGeneration(client)
  // Vale só para a conexão autenticada (geração) que respondeu.
  const [answer, setAnswer] = useState<{
    generation: number
    value: HarnessCatalog | HarnessListFailure
  } | null>(null)

  useEffect(() => {
    if (!live) return
    void client.connect().catch(() => undefined)
    return () => {
      client.disconnect()
    }
  }, [client, live])
  useEffect(() => {
    if (!live || connection !== 'connected') return
    let current = true
    client.listHarnesses().then(
      (received) => {
        if (current) setAnswer({ generation, value: received })
      },
      (error: unknown) => {
        // Erro de uma conexão que já foi trocada não diz nada sobre a atual.
        if (current && client.getGeneration() === generation)
          setAnswer({
            generation,
            value: error instanceof HarnessListError ? error.reason : 'refused',
          })
      },
    )
    return () => {
      current = false
    }
  }, [client, live, connection, generation])

  const catalog =
    live && connection === 'connected' && answer?.generation === generation ? answer.value : null
  return { connection, generation, catalog }
}
