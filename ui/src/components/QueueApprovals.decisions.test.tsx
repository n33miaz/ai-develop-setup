import { fireEvent, render, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it } from 'vitest'
import recorded from '../../../contracts/golden/command.approval.list.response.v4/valid/02-with-effects.json'
import policyChanged from '../../../contracts/golden/command.approval.list.response.v4/valid/06-policy-changed.json'
import refused from '../../../contracts/golden/command.approval.list.response.v4/valid/04-refused-with-more.json'
import unreadable from '../../../contracts/golden/command.approval.list.response.v4/valid/05-empty-with-unreadable.json'
import { CommandRefusal } from '../api/queueApprovals'
import { isApprovalList } from '../api/wire'
import { createTranslator, I18nContext } from '../i18n'
import { ApprovalsPanel } from './ApprovalsPanel'
import { mockApi, open, openRecorded, recordedPage } from './QueueApprovals.helpers'

it('shows the recorded effects and requires confirmation before answering', async () => {
  const api = mockApi()
  if (!isApprovalList(recorded)) throw new Error('invalid recorded fixture')
  const page = recorded.result
  const item = page.approvals[0]
  if (!item) throw new Error('missing recorded approval')
  api.list
    .mockResolvedValueOnce(page)
    .mockResolvedValueOnce({ approvals: [], more: false, unreadable: 0 })
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  fireEvent.click(await panel.findByRole('button', { name: 'Aprovar' }))
  expect(panel.getByText('items/build.log')).toBeVisible()
  expect(api.answer).not.toHaveBeenCalled()
  fireEvent.click(panel.getByRole('button', { name: 'Cancelar' }))
  fireEvent.click(panel.getByRole('button', { name: 'Aprovar' }))
  fireEvent.click(panel.getByRole('button', { name: 'Confirmar aprovação' }))
  expect(await panel.findByText('Nenhuma aprovação pendente.')).toBeVisible()
  expect(panel.getByText('Alteração registrada.')).toBeVisible()
  expect(api.answer).toHaveBeenCalledWith({
    action_id: item.action_id,
    approval_id: item.approval_id,
    plan_hash: item.plan_hash,
    decision: 'approve',
  })
})

it('isolates file names and shows invisible direction characters as codes', async () => {
  const { panel } = await openRecorded((page) => {
    const target = page.approvals[0]?.plan.targets[0]
    if (!target) throw new Error('missing recorded target')
    target.path = 'items/report\u202Egpj.exe\u2069'
  })
  const name = panel.getByText('items/report[U+202E]gpj.exe[U+2069]')
  expect(name.tagName).toBe('BDI')
  expect(panel.getByText('items/build.log').tagName).toBe('BDI')
})

it('marks omitted and unapprovable items while allowing denial', async () => {
  const api = mockApi()
  if (!isApprovalList(refused)) throw new Error('invalid refused fixture')
  api.list.mockResolvedValueOnce(refused.result)
  api.answer.mockRejectedValueOnce(new CommandRefusal(123))
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  expect(await panel.findByText(/Há mais itens pendentes/)).toBeVisible()
  expect(panel.getByText('O ensaio foi recusado.')).toBeVisible()
  expect(panel.getByRole('button', { name: 'Aprovar' })).toBeDisabled()
  fireEvent.click(panel.getByRole('button', { name: 'Negar' }))
  expect(await panel.findByRole('alert')).toHaveTextContent('O núcleo recusou')
  expect(api.answer).toHaveBeenCalledWith(expect.objectContaining({ decision: 'deny' }))
})

it.each([
  ['pt-BR', 'A política atual impede a aprovação deste pedido.'],
  ['en', 'The current policy prevents approval of this request.'],
] as const)('explains a policy change and allows denial in %s', async (locale, message) => {
  const t = createTranslator(locale)
  const api = mockApi()
  if (!isApprovalList(policyChanged)) throw new Error('invalid policy change fixture')
  const item = policyChanged.result.approvals[0]
  if (!item) throw new Error('missing approval with changed policy')
  api.list
    .mockResolvedValueOnce(policyChanged.result)
    .mockResolvedValueOnce({ approvals: [], more: false, unreadable: 0 })
  render(
    <I18nContext.Provider value={t}>
      <ApprovalsPanel api={api} />
    </I18nContext.Provider>,
  )
  const panel = await open(t('approvals.heading'))
  expect(await panel.findByText(message)).toBeVisible()
  expect(panel.getByRole('button', { name: t('approvals.approve') })).toBeDisabled()
  fireEvent.click(panel.getByRole('button', { name: t('approvals.deny') }))
  expect(await panel.findByText(t('approvals.empty'))).toBeVisible()
  expect(api.answer).toHaveBeenCalledWith({
    action_id: item.action_id,
    approval_id: item.approval_id,
    plan_hash: item.plan_hash,
    decision: 'deny',
  })
})

it('tells the owner how many unreadable requests were left out', async () => {
  const api = mockApi()
  if (!isApprovalList(unreadable)) throw new Error('invalid unreadable fixture')
  api.list.mockResolvedValueOnce(unreadable.result)
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  expect(await panel.findByText(/Pedidos com histórico ilegível fora da lista: 2\./)).toBeVisible()
  expect(panel.queryByText('Nenhuma aprovação pendente.')).toBeNull()
})

it('says which approval each button acts on and announces the confirmation', async () => {
  const api = mockApi()
  const page = recordedPage()
  const [item] = page.approvals
  if (!item) throw new Error('missing recorded approval')
  const summaries = ['Delete the build log', 'Move the old report']
  page.approvals = summaries.map((summary, index) => ({
    ...item,
    summary,
    approval_id: `${item.approval_id.slice(0, -1)}${String(index)}`,
  }))
  api.list.mockResolvedValueOnce(page)
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  await panel.findAllByRole('article')
  const confirmation = 'Confira os efeitos registrados abaixo antes de confirmar.'
  for (const summary of summaries) {
    const article = within(panel.getByRole('article', { name: summary }))
    for (const name of ['Aprovar', 'Negar']) {
      expect(article.getByRole('button', { name })).toHaveAccessibleDescription(summary)
    }
    // The live region is already there, empty, so filling it is announced.
    const status = article.getByRole('status')
    expect(status).toBeEmptyDOMElement()
    await userEvent.click(article.getByRole('button', { name: 'Aprovar' }))
    expect(article.getByRole('status')).toBe(status)
    expect(status).toHaveTextContent(confirmation)
    for (const name of ['Cancelar', 'Confirmar aprovação']) {
      expect(article.getByRole('button', { name })).toHaveAccessibleDescription(
        `${summary} ${confirmation}`,
      )
    }
    await userEvent.click(article.getByRole('button', { name: 'Cancelar' }))
    expect(status).toBeEmptyDOMElement()
  }
})
