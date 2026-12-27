import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import {
  createFakeCoreClient,
  type CommandRequestV1,
  type CommandResponseV2,
  type FakeCoreClient,
} from '../api'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { CATALOG } from './helpers'

describe('usage panel', () => {
  const result = {
    tools: [
      {
        harness: 'claude',
        profiles: [
          {
            account_alias: 'acct-01',
            logged_in: true,
            quota: { five_hour_pct: 25, weekly_pct: null },
          },
        ],
      },
    ],
    budget: {
      month: '2026-12',
      enabled: true,
      monthly_cap_micro_usd: 5_000_000,
      spent_micro_usd: 0,
    },
  }

  function withUsage(reply: (command: CommandRequestV1) => unknown) {
    const base = createFakeCoreClient(CATALOG)
    return {
      ...base,
      send: (command: CommandRequestV1) =>
        command.method === 'usage.get'
          ? Promise.resolve(reply(command) as CommandResponseV2)
          : base.send(command),
    }
  }

  async function openPanel() {
    fireEvent.click(await screen.findByText('Usage and accounts'))
  }

  it('replaces the connected notice with the usage the core serves', async () => {
    const client = withUsage((command) => ({ jsonrpc: '2.0', id: command.id, result }))
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    expect(await screen.findByText('25% observed usage · 75% quota remaining')).toBeVisible()
    expect(screen.getByText('Spend for 2026-12 — $0.00 of $5.00')).toBeVisible()
    expect(screen.queryByText(/not yet available from the local API/)).toBeNull()
  })

  it('keeps the unavailable notice when the core refuses the command', async () => {
    const client = withUsage((command) => ({
      jsonrpc: '2.0',
      id: command.id,
      error: { code: -32601, message: 'method not found' },
    }))
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    expect(await screen.findByText(/not yet available from the local API/)).toBeVisible()
  })

  /** Cliente cujas respostas de `usage.get` o teste entrega, na ordem dos pedidos. */
  function withPendingUsage() {
    const base = createFakeCoreClient(CATALOG)
    const queries: {
      answer: (reply: object) => Promise<void>
      reject: () => Promise<void>
    }[] = []
    const client: FakeCoreClient = {
      ...base,
      send: (command) => {
        if (command.method !== 'usage.get') return base.send(command)
        return new Promise((resolve, reject) => {
          queries.push({
            answer: (reply) =>
              act(async () => {
                resolve({ jsonrpc: '2.0', id: command.id, ...reply })
                await Promise.resolve()
              }),
            reject: () =>
              act(async () => {
                reject(new Error('lost'))
                await Promise.resolve()
              }),
          })
        })
      },
    }
    return { client, queries }
  }

  const served = '25% observed usage · 75% quota remaining'

  it.each(['en', 'pt-BR'] as const)(
    'tells a pending and a failed usage query apart from an unsupported one (%s)',
    async (locale) => {
      const { client, queries } = withPendingUsage()
      const t = createTranslator(locale)
      render(
        <I18nContext value={t}>
          <App client={client} live />
        </I18nContext>,
      )
      await screen.findByText(t('queue.heading'))
      fireEvent.click(screen.getByText(t('usage.heading')))
      const panel = within(screen.getByRole('region', { name: t('usage.heading') }))
      await waitFor(() => {
        expect(queries).toHaveLength(1)
      })
      expect(panel.getByText(t('controls.loading'))).toBeVisible()
      expect(panel.queryByText(t('usage.unavailable'))).toBeNull()

      await queries[0]?.reject()
      expect(panel.getByText(t('controls.failed'))).toBeVisible()
      expect(panel.queryByText(t('controls.loading'))).toBeNull()
      expect(panel.queryByText(t('usage.unavailable'))).toBeNull()
    },
  )

  it('shows the failure text when the core refuses with another error', async () => {
    const { client, queries } = withPendingUsage()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(1)
    })
    await queries[0]?.answer({ error: { code: -32603, message: 'service unavailable' } })
    expect(screen.getByText('Could not complete the request.')).toBeVisible()
    expect(screen.queryByText(/not yet available from the local API/)).toBeNull()
  })

  it('keeps the previous usage and says a new query is running when reopened', async () => {
    const { client, queries } = withPendingUsage()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(1)
    })
    await queries[0]?.answer({ result })
    expect(screen.getByText(served)).toBeVisible()
    expect(screen.queryByText('Contacting the core…')).toBeNull()

    await openPanel()
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(2)
    })
    expect(screen.getByText(served)).toBeVisible()
    expect(screen.getByText('Contacting the core…')).toBeVisible()
    await queries[1]?.answer({ result })
    expect(screen.queryByText('Contacting the core…')).toBeNull()
  })

  it('does not blame the local API while disconnected', async () => {
    const { client, queries } = withPendingUsage()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={client} live />
      </I18nContext>,
    )
    await openPanel()
    await waitFor(() => {
      expect(queries).toHaveLength(1)
    })
    await queries[0]?.answer({ result })
    act(() => {
      client.disconnect()
    })
    expect(screen.getByText('Could not complete the request.')).toBeVisible()
    expect(screen.queryByText(served)).toBeNull()
    expect(screen.queryByText(/not yet available from the local API/)).toBeNull()
  })
})
