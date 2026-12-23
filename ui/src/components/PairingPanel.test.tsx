import { fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext, type Locale } from '../i18n'
import { PairingPanel, type PairingState } from './PairingPanel'

function setup(
  state: PairingState,
  {
    online = true,
    locale = 'en',
    codeLength,
  }: { online?: boolean; locale?: Locale; codeLength?: number } = {},
) {
  const onPair = vi.fn<(code: string) => void>()
  const view = render(
    <I18nContext value={createTranslator(locale)}>
      <PairingPanel
        state={state}
        online={online}
        onPair={onPair}
        {...(codeLength === undefined ? {} : { codeLength })}
      />
    </I18nContext>,
  )
  return { onPair, view }
}

describe('PairingPanel', () => {
  it('submits a valid code once and clears the field', async () => {
    const { onPair } = setup({ kind: 'unpaired' })
    const input = screen.getByLabelText('Pairing code')
    await userEvent.type(input, '123456')
    await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(onPair).toHaveBeenCalledTimes(1)
    expect(onPair).toHaveBeenCalledWith('123456')
    expect(input).toHaveValue('')
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it.each(['12ab56', '12345', '1234567', '12 456'])(
    'rejects the malformed code %j without calling out',
    async (code) => {
      const { onPair } = setup({ kind: 'unpaired' })
      const input = screen.getByLabelText('Pairing code')
      await userEvent.type(input, code)
      await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
      expect(onPair).not.toHaveBeenCalled()
      expect(input).toHaveAttribute('aria-invalid', 'true')
      expect(screen.getByRole('alert')).toHaveTextContent('The code must have 6 digits.')
    },
  )

  it.each(['123 456', '12 3456'])(
    'rejects interior whitespace the same when typed or pasted: %j',
    async (code) => {
      const { onPair } = setup({ kind: 'unpaired' })
      const input = screen.getByLabelText('Pairing code')
      await userEvent.type(input, code)
      await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
      expect(onPair).not.toHaveBeenCalled()
      expect(screen.getByRole('alert')).toBeInTheDocument()
    },
  )

  it('trims surrounding whitespace once on submit', () => {
    const { onPair } = setup({ kind: 'unpaired' })
    fireEvent.change(screen.getByLabelText('Pairing code'), { target: { value: ' 123456 ' } })
    fireEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(onPair).toHaveBeenCalledWith('123456')
  })

  it('clears the error when the code is edited', async () => {
    setup({ kind: 'unpaired' })
    const input = screen.getByLabelText('Pairing code')
    await userEvent.type(input, '12')
    await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(screen.getByRole('alert')).toBeInTheDocument()
    await userEvent.type(input, '3')
    expect(screen.queryByRole('alert')).toBeNull()
    expect(input).toHaveAttribute('aria-invalid', 'false')
  })

  it('honours a configured code length', async () => {
    const { onPair } = setup({ kind: 'unpaired' }, { codeLength: 8 })
    expect(
      screen.getByText('This device is not paired. Enter the 8-digit code shown on the PC.'),
    ).toBeInTheDocument()
    const input = screen.getByLabelText('Pairing code')
    await userEvent.type(input, '123456')
    await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(onPair).not.toHaveBeenCalled()
    expect(screen.getByRole('alert')).toHaveTextContent('The code must have 8 digits.')
    await userEvent.clear(input)
    await userEvent.type(input, '12345678')
    await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(onPair).toHaveBeenCalledWith('12345678')
  })

  it('sends nothing while offline, even when the form is submitted directly', async () => {
    const { onPair, view } = setup({ kind: 'unpaired' }, { online: false })
    await userEvent.type(screen.getByLabelText('Pairing code'), '123456')
    expect(screen.getByRole('button', { name: 'Pair' })).toBeDisabled()
    const form = view.container.querySelector('form')
    if (!form) throw new Error('form not rendered')
    fireEvent.submit(form)
    expect(onPair).not.toHaveBeenCalled()
    expect(
      screen.getByText('Offline. Nothing is sent until the connection returns.'),
    ).toBeInTheDocument()
    expect(screen.getByRole('region', { name: 'Remote access' })).toHaveAttribute(
      'data-online',
      'false',
    )
  })

  it('resumes pairing when the connection returns', async () => {
    const { onPair, view } = setup({ kind: 'unpaired' }, { online: false })
    view.rerender(
      <I18nContext value={createTranslator('en')}>
        <PairingPanel state={{ kind: 'unpaired' }} online onPair={onPair} />
      </I18nContext>,
    )
    expect(screen.queryByText(/Offline/)).toBeNull()
    await userEvent.type(screen.getByLabelText('Pairing code'), '654321')
    await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(onPair).toHaveBeenCalledWith('654321')
  })

  it('drops typed code and error when leaving and re-entering unpaired', async () => {
    const { onPair, view } = setup({ kind: 'unpaired' })
    await userEvent.type(screen.getByLabelText('Pairing code'), '12')
    await userEvent.click(screen.getByRole('button', { name: 'Pair' }))
    expect(screen.getByRole('alert')).toBeInTheDocument()
    const show = (state: PairingState) => {
      view.rerender(
        <I18nContext value={createTranslator('en')}>
          <PairingPanel state={state} online onPair={onPair} />
        </I18nContext>,
      )
    }
    show({ kind: 'paired' })
    show({ kind: 'unpaired' })
    const input = screen.getByLabelText('Pairing code')
    expect(input).toHaveValue('')
    expect(input).toHaveAttribute('aria-invalid', 'false')
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('shows the short code to confirm on the PC and offers no input', () => {
    setup({ kind: 'awaiting_confirmation', shortCode: '48 15' })
    expect(screen.getByText('Confirm on the PC that the short code is 48 15.')).toBeInTheDocument()
    expect(screen.queryByRole('textbox')).toBeNull()
    expect(screen.queryByRole('button')).toBeNull()
  })

  it('is read-only once paired and exposes no action', () => {
    setup({ kind: 'paired' })
    expect(screen.getByText('Paired with the PC. Read-only access.')).toBeInTheDocument()
    expect(screen.queryByRole('textbox')).toBeNull()
    expect(screen.queryByRole('button')).toBeNull()
  })

  it('keeps the paired state visible while offline', () => {
    setup({ kind: 'paired' }, { online: false })
    const statuses = screen.getAllByRole('status').map((node) => node.textContent)
    expect(statuses).toEqual([
      'Offline. Nothing is sent until the connection returns.',
      'Paired with the PC. Read-only access.',
    ])
  })

  it.each<[PairingState, boolean, string]>([
    [
      { kind: 'unpaired' },
      true,
      'Este aparelho não está pareado. Digite o código de 6 dígitos mostrado no PC.',
    ],
    [
      { kind: 'awaiting_confirmation', shortCode: '48 15' },
      true,
      'Confirme no PC que o código curto é 48 15.',
    ],
    [{ kind: 'paired' }, true, 'Pareado com o PC. Acesso somente leitura.'],
    [{ kind: 'paired' }, false, 'Sem conexão. Nada é enviado até a conexão voltar.'],
  ])('renders %j (online %s) in pt-BR', (state, online, text) => {
    setup(state, { online, locale: 'pt-BR' })
    expect(screen.getByRole('region', { name: 'Acesso remoto' })).toBeInTheDocument()
    expect(screen.getByText(text)).toBeInTheDocument()
  })
})
