import { fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import { QUEUE_NOT_CREATED } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { CommandRefusal } from '../api/queueApprovals'
import { ApprovalsPanel } from './ApprovalsPanel'
import { QueuePanel } from './QueuePanel'
import {
  mockApi,
  open,
  reopen,
  type RecordedPage,
  openRecorded,
  recordedPage,
  pending,
  stopped,
  openTaskForm,
} from './QueueApprovals.helpers'

it('puts a focused Cancel in the place of Approve and returns the focus', async () => {
  const { panel, approve } = await openRecorded()
  const place = Array.from(approve.parentElement?.children ?? []).indexOf(approve)
  await userEvent.click(approve)
  const cancel = panel.getByRole('button', { name: 'Cancelar' })
  expect(cancel).not.toBe(approve)
  expect(cancel).toHaveFocus()
  expect(Array.from(cancel.parentElement?.children ?? []).indexOf(cancel)).toBe(place)
  await userEvent.click(cancel)
  expect(panel.getByRole('button', { name: 'Aprovar' })).toHaveFocus()
})

it.each([['Confirmar aprovação'], ['Negar'], ['Consultar']])(
  'keeps the focus in the panel when "%s" reloads the list',
  async (name) => {
    const { api, panel, approve } = await openRecorded()
    if (name === 'Confirmar aprovação') await userEvent.click(approve)
    await userEvent.click(panel.getByRole('button', { name }))
    expect(await panel.findByText('Nenhuma aprovação pendente.')).toBeVisible()
    expect(api.list).toHaveBeenCalledTimes(2)
    expect(panel.getByRole('button', { name: 'Consultar' })).toHaveFocus()
  },
)

it.each([
  ['create', 'Criar fila', new CommandRefusal(QUEUE_NOT_CREATED)],
  ['start', 'Ligar fila', 'stopped'],
  ['stop', 'Parar fila', 'enabled'],
] as const)('keeps the keyboard focus in the queue after %s', async (action, name, before) => {
  const user = userEvent.setup()
  const api = mockApi()
  const query = pending<typeof stopped>()
  api.get.mockReturnValueOnce(query.promise)
  const answer = pending<typeof stopped>()
  api.get.mockReturnValueOnce(answer.promise)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  const id = panel.getByLabelText('ID da fila')
  id.focus()
  await user.keyboard('{Enter}')
  expect(panel.getByText('Consultando o núcleo…')).toBeVisible()
  expect(id).toHaveFocus()
  expect(id).toHaveAttribute('aria-disabled', 'true')
  await user.keyboard('x')
  expect(id).toHaveValue('queue-01')
  if (typeof before === 'string') query.resolve({ ...stopped, state: before })
  else query.reject(before)
  const button = await panel.findByRole('button', { name })
  expect(id).toHaveFocus()
  await user.tab()
  const refresh = panel.getByRole('button', { name: 'Consultar' })
  expect(refresh).toHaveFocus()
  await user.tab()
  expect(button).toHaveFocus()
  await user.keyboard('{Enter}')
  expect(api[action]).toHaveBeenCalledExactlyOnceWith('queue-01')
  expect(button).not.toBeInTheDocument()
  expect(refresh).toHaveFocus()
  expect(refresh).toHaveAttribute('aria-disabled', 'true')
  await user.keyboard('{Enter}')
  expect(api.get).toHaveBeenCalledTimes(2)
  answer.resolve(stopped)
  expect(await panel.findByText('Alteração registrada.')).toBeVisible()
  expect(refresh).toHaveFocus()
  expect(refresh).not.toHaveAttribute('aria-disabled', 'true')
})

it('moves the focus to Refresh when a new answer removes the focused button', async () => {
  const api = mockApi()
  const second = pending<typeof stopped>()
  api.get.mockResolvedValueOnce(stopped).mockReturnValueOnce(second.promise)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  await panel.findByText('Fila parada.')
  await reopen('Fila de tarefas')
  panel.getByRole('button', { name: 'Ligar fila' }).focus()
  second.resolve({ ...stopped, state: 'enabled' })
  expect(await panel.findByRole('button', { name: 'Parar fila' })).not.toHaveFocus()
  expect(panel.getByRole('button', { name: 'Consultar' })).toHaveFocus()
})

it('leaves the focus outside the panel alone when an answer arrives', async () => {
  const api = mockApi()
  const first = pending<RecordedPage>()
  api.list.mockReturnValueOnce(first.promise)
  render(
    <>
      <button>outside</button>
      <ApprovalsPanel api={api} />
    </>,
  )
  const panel = await open('Aprovações')
  screen.getByRole('button', { name: 'outside' }).focus()
  first.resolve(recordedPage())
  await panel.findByRole('article')
  expect(screen.getByRole('button', { name: 'outside' })).toHaveFocus()
})

it('keeps the focus in the field while the window is in the background', async () => {
  const { api, panel, t } = await openTaskForm()
  const id = panel.getByLabelText(t('queue.id'))
  id.focus()
  // In a background window the element stays active but does not match :focus.
  const content = id.closest('details')?.lastElementChild
  if (!content) throw new Error('missing content')
  const query = content.querySelector.bind(content)
  vi.spyOn(content, 'querySelector').mockImplementation((selector: string) =>
    selector.includes(':focus') ? null : query(selector),
  )
  const answer = pending<typeof stopped>()
  api.get.mockReturnValueOnce(answer.promise)
  await userEvent.keyboard('{Enter}')
  expect(panel.getByText(t('controls.updating'))).toBeVisible()
  expect(id).toHaveFocus()
  answer.resolve(stopped)
  await vi.waitFor(() => {
    expect(panel.queryByText(t('controls.updating'))).toBeNull()
  })
  expect(id).toHaveFocus()
})
