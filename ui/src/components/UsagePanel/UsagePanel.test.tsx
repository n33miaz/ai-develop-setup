import { render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { createTranslator, I18nContext } from '../../i18n'
import { sampleUsage } from '../../sample/usage'
import { UsagePanel } from './UsagePanel'
import { servedUsage } from './served'

describe('UsagePanel', () => {
  it.each(['{Enter}', ' '])('opens with %j and tabs past the disabled picker', async (key) => {
    const user = userEvent.setup()
    render(
      <>
        <UsagePanel tools={sampleUsage} />
        <button type="button">Continuar</button>
      </>,
    )
    await user.tab()
    const summary = screen.getByText('Uso e contas')
    expect(summary).toHaveFocus()
    const details = summary.closest('details')
    expect(details).not.toHaveAttribute('open')
    await user.keyboard(key)
    expect(details).toHaveAttribute('open')
    const panel = screen.getByRole('region', { name: 'Uso e contas' })
    await user.tab()
    expect(panel).toHaveFocus()
    await user.tab()
    expect(screen.getByRole('button', { name: 'Continuar' })).toHaveFocus()

    const tool = within(panel).getByRole('region', { name: 'harness-a' })
    const picker = within(tool).getByRole('combobox', { name: 'Perfil da ferramenta harness-a' })
    expect(picker).toBeDisabled()
    expect(picker).toHaveAccessibleDescription(
      'A troca de conta fica desativada até a habilitação dos perfis.',
    )
    expect(picker).toHaveDisplayValue('secondary (próxima sessão)')
    expect(within(picker).getByRole('option', { name: 'primary' })).toBeInTheDocument()
    expect(within(tool).getByText('4% de uso observado · 96% de cota restante')).toBeVisible()
    expect(within(tool).getAllByText('Sem observação nesta janela.')).toHaveLength(3)
    expect(within(tool).getByText(/Orçamento restante da tarefa task-01.*2,60/)).toBeVisible()
    expect(within(tool).getByText(/somente observação.*primary, provider-a, model-x/)).toBeVisible()
  })

  it('reports the local API limitation in English without rendering example profiles', async () => {
    const user = userEvent.setup()
    render(
      <I18nContext value={createTranslator('en')}>
        <UsagePanel tools={null} />
      </I18nContext>,
    )
    await user.tab()
    await user.keyboard('{Enter}')
    expect(screen.getByText(/not yet available from the local API/)).toBeVisible()
    expect(screen.queryByRole('combobox')).toBeNull()
    expect(screen.queryByText('harness-a')).toBeNull()
  })
})

describe('UsagePanel with served data', () => {
  const budget = {
    month: '2026-12',
    enabled: true,
    monthly_cap_micro_usd: 50_000_000,
    spent_micro_usd: 1_250_000,
  }
  const served = servedUsage({
    tools: [
      {
        harness: 'claude',
        profiles: [
          {
            account_alias: 'acct-01',
            logged_in: true,
            plan_type: 'max',
            quota: { five_hour_pct: 42.5, weekly_pct: null },
          },
          { account_alias: 'acct-02', logged_in: false, provider: 'provider-a', quota: null },
        ],
      },
    ],
    budget,
  })

  async function open(translator: ReturnType<typeof createTranslator>, node: React.ReactNode) {
    const user = userEvent.setup()
    render(<I18nContext value={translator}>{node}</I18nContext>)
    await user.tab()
    await user.keyboard('{Enter}')
  }

  it('shows profiles, quota and the monthly budget without example-only controls', async () => {
    await open(createTranslator('en'), <UsagePanel tools={served.tools} budget={served.budget} />)
    const tool = screen.getByRole('region', { name: 'claude' })
    expect(within(tool).getByText('Signed in · plan max')).toBeVisible()
    expect(within(tool).getByText('Signed out')).toBeVisible()
    expect(within(tool).getByText('42.5% observed usage · 57.5% quota remaining')).toBeVisible()
    expect(within(tool).getAllByText('No observation in this window.')).toHaveLength(3)
    expect(screen.getByText('Spend for 2026-12 — $1.25 of $50.00')).toBeVisible()
    expect(screen.queryByRole('combobox')).toBeNull()
    expect(screen.queryByText(/not yet available/)).toBeNull()
  })

  it.each([
    [{ enabled: false, monthly_cap_micro_usd: null }, 'Spend for 2026-12 — $1.25; spending is off'],
    [
      { enabled: true, monthly_cap_micro_usd: null },
      'Spend for 2026-12 — $1.25; no cap set, calls are refused',
    ],
  ])('states why the guard refuses (%j)', async (guard, text) => {
    await open(
      createTranslator('en'),
      <UsagePanel tools={[]} budget={{ month: '2026-12', spent_micro_usd: 1_250_000, ...guard }} />,
    )
    expect(screen.getByText(text)).toBeVisible()
  })

  it('renders the budget in Portuguese', async () => {
    await open(createTranslator('pt-BR'), <UsagePanel tools={[]} budget={served.budget} />)
    expect(screen.getByText(/Gasto do mês 2026-12 — US\$\s?1,25 de US\$\s?50,00/)).toBeVisible()
  })

  it('says nothing is connected when the core serves no tool and no budget', async () => {
    await open(createTranslator('en'), <UsagePanel tools={[]} budget={null} />)
    expect(screen.getByText('No tool or spend budget is connected to the core.')).toBeVisible()
  })

  it.each([
    [0, '$0.00'],
    [1, '<$0.01'],
    [4_999, '<$0.01'],
    [9_999, '<$0.01'],
    [10_000, '$0.01'],
    [Number.MAX_SAFE_INTEGER - 1, '$9,007,199,254.74'],
    [Number.MAX_SAFE_INTEGER, '≥$9,007,199,254.74'],
  ])('shows %d micro-dollars spent as %s', async (spent_micro_usd, text) => {
    await open(
      createTranslator('en'),
      <UsagePanel tools={[]} budget={{ ...budget, spent_micro_usd }} />,
    )
    expect(screen.getByText(`Spend for 2026-12 — ${text} of $50.00`)).toBeVisible()
  })

  it.each([
    [0, '$0.00'],
    [1, '<$0.01'],
    [9_999, '<$0.01'],
    [10_000, '$0.01'],
  ])('shows a cap of %d micro-dollars as %s', async (monthly_cap_micro_usd, text) => {
    await open(
      createTranslator('en'),
      <UsagePanel tools={[]} budget={{ ...budget, monthly_cap_micro_usd }} />,
    )
    expect(screen.getByText(`Spend for 2026-12 — $1.25 of ${text}`)).toBeVisible()
  })

  it('does not call an account signed out when its login was not observed', async () => {
    const { tools } = servedUsage({
      tools: [
        {
          harness: 'claude',
          profiles: [{ account_alias: 'acct-01', logged_in: false, quota: null }],
        },
      ],
      budget: null,
    })
    await open(createTranslator('en'), <UsagePanel tools={tools} />)
    const tool = screen.getByRole('region', { name: 'claude' })
    expect(within(tool).getByRole('heading', { name: 'acct-01' })).toBeVisible()
    expect(within(tool).getAllByText('No observation in this window.')).toHaveLength(2)
    expect(within(tool).queryByText(/Signed/)).toBeNull()
  })
})
