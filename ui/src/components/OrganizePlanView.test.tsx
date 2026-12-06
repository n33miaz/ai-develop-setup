import { fireEvent, render, screen } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import type { OrganizeApi, OrganizePlan } from '../api/organize'
import { OrganizePlanView } from './OrganizePlanView'

function makePlan(count: number): OrganizePlan {
  const moves = Array.from({ length: count }, (_, i) => ({
    id: `f${String(i)}.txt`,
    source: `f${String(i)}.txt`,
    destination: `docs/f${String(i)}.txt`,
    backup: `b/f${String(i)}.txt`,
    category: 'docs',
    reason: 'docs',
  }))
  return {
    planId: 'p',
    createdAt: 't',
    root: '/work',
    dryRun: true,
    moves,
    skipped: count > 0 ? [{ name: '.env', reason: 'hidden' }] : [],
    record: {
      version: 1,
      plan_id: 'p',
      created_at: 't',
      root: '/work',
      dry_run: true,
      moves: [],
      skipped: [],
    },
  }
}

function mockApi() {
  return {
    requestPlan: vi.fn<OrganizeApi['requestPlan']>(),
    applyPlan: vi.fn<OrganizeApi['applyPlan']>(),
  }
}

function plan(api: ReturnType<typeof mockApi>) {
  render(<OrganizePlanView api={api} />)
  fireEvent.change(screen.getByLabelText('Pasta a organizar'), { target: { value: '/work' } })
  fireEvent.click(screen.getByRole('button', { name: 'Gerar plano' }))
}

it('starts unchecked, enables apply per item and sends only approved ids', async () => {
  const api = mockApi()
  api.requestPlan.mockResolvedValue(makePlan(2))
  api.applyPlan.mockResolvedValue({
    moved: [{ source: 'f1.txt', destination: 'd', backup: 'b' }],
    failed: null,
    notAttempted: [],
  })
  plan(api)
  expect(screen.getByRole('status')).toHaveTextContent('Gerando')
  const boxes = await screen.findAllByRole('checkbox')
  expect(boxes).toHaveLength(2)
  for (const box of boxes) expect(box).not.toBeChecked()
  const apply = screen.getByRole('button', { name: 'Aplicar selecionados' })
  expect(apply).toBeDisabled()
  expect(screen.getByText('(oculto)', { exact: false })).toBeVisible()
  const second = boxes[1]
  if (!second) throw new Error('missing checkbox')
  fireEvent.click(second)
  expect(apply).toBeEnabled()
  fireEvent.click(apply)
  expect(await screen.findByText('1 item(ns) movido(s).')).toBeVisible()
  expect(api.requestPlan).toHaveBeenCalledWith('/work')
  expect(api.applyPlan.mock.calls[0]?.[0]).toMatchObject({ approvedIds: ['f1.txt'], consent: true })
})

it('shows the empty state', async () => {
  const api = mockApi()
  api.requestPlan.mockResolvedValue(makePlan(0))
  plan(api)
  expect(await screen.findByText('Nenhum arquivo para mover nesta pasta.')).toBeVisible()
  expect(screen.queryByRole('button', { name: 'Aplicar selecionados' })).toBeNull()
})

it('shows the error state', async () => {
  const api = mockApi()
  api.requestPlan.mockRejectedValue(new Error('boom'))
  plan(api)
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Não foi possível gerar ou aplicar o plano.',
  )
})
