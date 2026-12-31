import type { ConnectionState } from '../api'
import { useT } from '../i18n'

interface Props {
  state: ConnectionState
  generation: number
  className: string | undefined
}

/** A região fica sempre montada: o leitor de tela só anuncia o que muda dentro dela. */
export function OfflineNotice({ state, generation, className }: Props) {
  const t = useT()
  // Sem geração nunca houve conexão autenticada, então nada caiu.
  const lost = generation > 0 && state !== 'connected'
  return <div role="status">{lost && <p className={className}>{t('remote.offline')}</p>}</div>
}
