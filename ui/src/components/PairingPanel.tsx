import { useState, type SubmitEvent } from 'react'
import { useT } from '../i18n'

export type PairingState =
  { kind: 'unpaired' } | { kind: 'awaiting_confirmation'; shortCode: string } | { kind: 'paired' }

export const DEFAULT_PAIRING_CODE_LENGTH = 6

type Props = {
  online: boolean
  codeLength?: number
} & (
  | { state: PairingState; onPair: (code: string) => void }
  /** Enquanto não há sessão cifrada, não existe o que parear nem para onde enviar um código. */
  | { state: { kind: 'unavailable' }; onPair?: undefined }
)

/** Pareamento por código mostrado no PC. Pareado é só leitura; sem conexão, nada é enviado. */
export function PairingPanel({
  state,
  online,
  onPair,
  codeLength = DEFAULT_PAIRING_CODE_LENGTH,
}: Props) {
  const t = useT()

  return (
    <section aria-label={t('pairing.heading')} data-state={state.kind} data-online={online}>
      {!online && (
        <p role="status">
          {t(state.kind === 'unavailable' ? 'pairing.noNetwork' : 'pairing.offline')}
        </p>
      )}
      {state.kind === 'unavailable' && <p>{t('pairing.unavailable')}</p>}
      {state.kind === 'unpaired' && onPair && (
        <PairingForm key={codeLength} online={online} onPair={onPair} codeLength={codeLength} />
      )}
      {state.kind === 'awaiting_confirmation' && (
        <p role="status">{t('pairing.awaitingConfirm', { code: state.shortCode })}</p>
      )}
      {state.kind === 'paired' && <p role="status">{t('pairing.paired')}</p>}
    </section>
  )
}

interface FormProps {
  online: boolean
  onPair: (code: string) => void
  codeLength: number
}

/** Mounted only while unpaired, so leaving that state drops the typed code and the error. */
function PairingForm({ online, onPair, codeLength }: FormProps) {
  const t = useT()
  const [code, setCode] = useState('')
  const [invalid, setInvalid] = useState(false)

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!online) return
    const trimmed = code.trim()
    if (trimmed.length !== codeLength || !/^[0-9]+$/.test(trimmed)) {
      setInvalid(true)
      return
    }
    setInvalid(false)
    setCode('')
    onPair(trimmed)
  }

  return (
    <form onSubmit={submit} noValidate>
      <p>{t('pairing.unpaired', { length: String(codeLength) })}</p>
      <label>
        {t('pairing.codeLabel')}
        <input
          inputMode="numeric"
          autoComplete="one-time-code"
          value={code}
          onChange={(event) => {
            setCode(event.target.value)
            setInvalid(false)
          }}
          aria-invalid={invalid}
        />
      </label>
      {invalid && <p role="alert">{t('pairing.invalidCode', { length: String(codeLength) })}</p>}
      <button type="submit" disabled={!online}>
        {t('pairing.submit')}
      </button>
    </form>
  )
}
