import { fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import type { OrganizeApi, OrganizePlan } from '../api/organize'
import { OrganizePlanView } from './OrganizePlanView'

function makePlan(
  count: number,
  skipped: OrganizePlan['skipped'] = count > 0 ? [{ name: '.env', reason: 'hidden' }] : [],
): OrganizePlan {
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
    skipped,
    record: {
      version: 1,
      plan_id: 'p',
      created_at: 't',
      root: '/work',
      dry_run: true,
      moves: moves.map(({ source, destination, backup, category }) => ({
        source,
        destination,
        backup,
        category,
        consent: false,
      })),
      skipped: [...skipped],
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

it('shows an empty plan without move approvals', async () => {
  const api = mockApi()
  api.requestPlan.mockResolvedValue(makePlan(0))
  plan(api)
  expect(await screen.findByText('Nenhum arquivo para mover nesta pasta.')).toBeVisible()
  expect(screen.queryByRole('checkbox')).not.toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Aplicar selecionados' })).toBeNull()
  expect(api.applyPlan).not.toHaveBeenCalled()
})

it('shows destination conflicts as skipped and applies only the approved move', async () => {
  const api = mockApi()
  const review = makePlan(1, [{ name: 'occupied.txt', reason: 'name_conflict' }])
  api.requestPlan.mockResolvedValue(review)
  api.applyPlan.mockResolvedValue({
    moved: [{ source: 'f0.txt', destination: 'docs/f0.txt', backup: 'b/f0.txt' }],
    failed: null,
    notAttempted: [],
  })
  plan(api)

  const move = await screen.findByRole('checkbox', { name: 'Mover f0.txt para docs/f0.txt' })
  const skipped = screen.getByText('occupied.txt').closest('li')
  expect(skipped).toBeVisible()
  expect(skipped).toHaveTextContent('(conflito de nome)')
  expect(screen.getAllByRole('checkbox')).toEqual([move])

  fireEvent.click(move)
  fireEvent.click(screen.getByRole('button', { name: 'Aplicar selecionados' }))
  expect(await screen.findByText('1 item(ns) movido(s).')).toBeVisible()
  expect(api.applyPlan).toHaveBeenCalledExactlyOnceWith({
    plan: review,
    approvedIds: ['f0.txt'],
    consent: true,
  })
})

it('shows an apply error and keeps the approved move available for retry', async () => {
  const api = mockApi()
  const review = makePlan(1)
  const input = { plan: review, approvedIds: ['f0.txt'], consent: true }
  api.requestPlan.mockResolvedValue(review)
  api.applyPlan.mockRejectedValueOnce(new Error('apply failed')).mockResolvedValueOnce({
    moved: [{ source: 'f0.txt', destination: 'docs/f0.txt', backup: 'b/f0.txt' }],
    failed: null,
    notAttempted: [],
  })
  plan(api)

  fireEvent.click(await screen.findByRole('checkbox'))
  fireEvent.click(screen.getByRole('button', { name: 'Aplicar selecionados' }))

  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Não foi possível gerar ou aplicar o plano.',
  )
  expect(api.applyPlan).toHaveBeenCalledExactlyOnceWith(input)
  expect(screen.queryByRole('status')).not.toBeInTheDocument()
  expect(screen.getByRole('checkbox')).toBeChecked()
  const retry = screen.getByRole('button', { name: 'Aplicar selecionados' })
  expect(retry).toBeEnabled()
  fireEvent.click(retry)

  expect(await screen.findByText('1 item(ns) movido(s).')).toBeVisible()
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  expect(api.applyPlan.mock.calls).toEqual([[input], [input]])
})

it('cancels approval when the last selected move is unchecked', async () => {
  const api = mockApi()
  api.requestPlan.mockResolvedValue(makePlan(1))
  plan(api)

  const move = await screen.findByRole('checkbox')
  const apply = screen.getByRole('button', { name: 'Aplicar selecionados' })
  fireEvent.click(move)
  expect(move).toBeChecked()
  expect(apply).toBeEnabled()

  fireEvent.click(move)
  expect(move).not.toBeChecked()
  expect(apply).toBeDisabled()
  fireEvent.click(apply)
  expect(api.applyPlan).not.toHaveBeenCalled()
})

it('shows a plan request error', async () => {
  const api = mockApi()
  api.requestPlan.mockRejectedValue(new Error('boom'))
  plan(api)
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Não foi possível gerar ou aplicar o plano.',
  )
})

it('keeps the button of a pending plan focusable and asks once', async () => {
  const user = userEvent.setup()
  const api = mockApi()
  let refuse: (reason: Error) => void = () => undefined
  api.requestPlan.mockReturnValue(
    new Promise((_, reject) => {
      refuse = reject
    }),
  )
  plan(api)
  const button = screen.getByRole('button', { name: 'Gerar plano' })
  button.focus()
  expect(button).toBeEnabled()
  expect(button).toHaveAttribute('aria-disabled', 'true')
  fireEvent.click(button)
  expect(api.requestPlan).toHaveBeenCalledOnce()
  refuse(new Error('boom'))
  await screen.findByRole('alert')
  expect(button).toHaveFocus()
  expect(button).toHaveAttribute('aria-disabled', 'false')
  api.requestPlan.mockRejectedValue(new Error('boom'))
  await user.keyboard('{Enter>4/}')
  expect(api.requestPlan).toHaveBeenCalledTimes(2)
})
