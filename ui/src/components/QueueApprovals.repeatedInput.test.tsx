import { act, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import { CAPACITY_EXCEEDED } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { CommandRefusal } from '../api/queueApprovals'
import { ApprovalsPanel } from './ApprovalsPanel'
import { QueuePanel } from './QueuePanel'
import { mockApi, open, openRecorded, stopped, openTaskForm } from './QueueApprovals.helpers'

// A browser clicks the focused button on every Enter keydown that is not prevented.
function pressEnter(repeat: boolean) {
  const target = document.activeElement
  if (!target) throw new Error('nothing focused')
  if (fireEvent.keyDown(target, { key: 'Enter', repeat })) fireEvent.click(target, { detail: 0 })
}

it('does not approve on a double click', async () => {
  const { api, panel, approve } = await openRecorded()
  await userEvent.dblClick(approve)
  expect(api.answer).not.toHaveBeenCalled()
  expect(panel.getByRole('button', { name: 'Confirmar aprovação' })).toBeVisible()
})

it('ignores the second click of a double click on every confirmation button', async () => {
  const { api, panel, approve } = await openRecorded()
  fireEvent.click(approve, { detail: 1 })
  for (const name of ['Cancelar', 'Confirmar aprovação']) {
    fireEvent.click(panel.getByRole('button', { name }), { detail: 2 })
    expect(panel.getByRole('button', { name: 'Confirmar aprovação' })).toBeVisible()
  }
  expect(api.answer).not.toHaveBeenCalled()
})

it('does not approve while Enter is held down', async () => {
  const { api, panel, approve } = await openRecorded()
  approve.focus()
  pressEnter(false)
  for (let press = 0; press < 5; press += 1) pressEnter(true)
  expect(api.answer).not.toHaveBeenCalled()
  const confirm = panel.getByRole('button', { name: 'Confirmar aprovação' })
  confirm.focus()
  pressEnter(true)
  expect(api.answer).not.toHaveBeenCalled()
})

it('approves once after one click on each step', async () => {
  const { api, panel, approve } = await openRecorded()
  await userEvent.click(approve)
  await userEvent.click(panel.getByRole('button', { name: 'Confirmar aprovação' }))
  expect(await panel.findByText('Nenhuma aprovação pendente.')).toBeVisible()
  expect(api.answer).toHaveBeenCalledTimes(1)
})

it('ignores the second click of a double click and a held Enter on a queue button', async () => {
  const api = mockApi()
  api.get.mockResolvedValue(stopped)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  const start = await panel.findByRole('button', { name: 'Ligar fila' })
  fireEvent.click(start, { detail: 2 })
  start.focus()
  pressEnter(true)
  expect(api.start).not.toHaveBeenCalled()
  // Holding a key still repeats it in a text field.
  expect(fireEvent.keyDown(panel.getByLabelText('ID da fila'), { key: ' ', repeat: true })).toBe(
    true,
  )
  pressEnter(false)
  expect(api.start).toHaveBeenCalledOnce()
})

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)))

it('does not send a form again on the second click of a double click', async () => {
  const { api, panel, t, fill } = await openTaskForm()
  const refresh = panel.getByRole('button', { name: t('controls.refresh') })
  fireEvent.click(refresh, { detail: 1 })
  await vi.waitFor(() => {
    expect(refresh).toHaveAttribute('aria-disabled', 'false')
  })
  expect(api.get).toHaveBeenCalledTimes(2)
  fireEvent.click(refresh, { detail: 2 })
  await settle()
  expect(api.get).toHaveBeenCalledTimes(2)
  // The refused task stays filled in, so a second submit would be valid.
  api.add.mockRejectedValue(new CommandRefusal(CAPACITY_EXCEEDED))
  fill('Fix the parser')
  const add = panel.getByRole('button', { name: t('queue.add') })
  fireEvent.click(add, { detail: 1 })
  await panel.findByRole('alert')
  fireEvent.click(add, { detail: 2 })
  await settle()
  expect(api.add).toHaveBeenCalledOnce()
})

it('sends one request while Enter is held in a field', async () => {
  const user = userEvent.setup()
  const { api, panel, t, fill } = await openTaskForm()
  api.add.mockRejectedValue(new CommandRefusal(CAPACITY_EXCEEDED))
  fill('Fix the parser')
  panel.getByLabelText(t('queue.taskTitle')).focus()
  await user.keyboard('{Enter>4/}')
  expect(await panel.findByRole('alert')).toBeVisible()
  expect(api.add).toHaveBeenCalledOnce()
  panel.getByLabelText(t('queue.id')).focus()
  await user.keyboard('{Enter>4/}')
  expect(api.get).toHaveBeenCalledTimes(2)
  await user.keyboard('{x>3/}')
  expect(panel.getByLabelText(t('queue.id'))).toHaveValue('queue-01xxx')
})

it('opens a panel once while Enter is held on its heading', async () => {
  const user = userEvent.setup()
  const api = mockApi()
  api.list.mockResolvedValue({ approvals: [], more: false, unreadable: 0 })
  render(<ApprovalsPanel api={api} />)
  await user.tab()
  await user.keyboard('{Enter>4/}')
  expect(await screen.findByText('Nenhuma aprovação pendente.')).toBeVisible()
  expect(api.list).toHaveBeenCalledOnce()
})
