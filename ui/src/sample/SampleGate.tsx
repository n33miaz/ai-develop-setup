import { useEffect, useMemo, type ReactNode } from 'react'
import type { CoreClient } from '../api'
import { usePiece } from '../pwa/piece'
import { PieceNotice } from '../pwa/PieceNotice'
import { samplePiece } from './piece'

/** Traz os exemplos antes de mostrar a tela sem conexão. */
export function SampleGate({ children }: { children: (client: CoreClient) => ReactNode }) {
  const { status, value } = usePiece(samplePiece)
  useEffect(() => {
    void samplePiece.load()
  }, [])
  const client = useMemo(() => value?.createFakeCoreClient(), [value])
  if (client) return children(client)
  // Continua na tela enquanto tenta de novo; antes da primeira resposta não há o que avisar.
  return status === 'failed' ? (
    <main>
      <PieceNotice piece={samplePiece} />
    </main>
  ) : null
}
