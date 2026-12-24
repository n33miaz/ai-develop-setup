import { expect, it } from 'vitest'
import usageGet from '../../../contracts/golden/contract.local-api.server-message.v12/valid/12-usage-get.json'
import usageWithPath from '../../../contracts/golden/contract.local-api.server-message.v12/invalid/16-usage-with-config-directory.json'
import queueGet from '../../../contracts/golden/contract.local-api.server-message.v10/valid/05-queue-get.json'
import approvalList from '../../../contracts/golden/contract.local-api.server-message.v10/valid/06-approval-list.json'
import legacyQueue from '../../../contracts/golden/contract.local-api.server-message.v10/valid/07-legacy-queue.json'
import unavailableWorkdir from '../../../contracts/golden/contract.local-api.server-message.v10/valid/08-unavailable-workdir.json'
import queueAdd from '../../../contracts/golden/command.queue.add.v1/valid/01-base.json'
import queueConfigured from '../../../contracts/golden/contract.local-api.server-message.v10/valid/09-queue-configured.json'
import { newCommand } from './command'
import {
  isApprovalList,
  isHarnessList,
  isLocalCommand,
  isQueueConfigured,
  isQueueGet,
  isQueueTaskTitle,
  isServerMessage,
  isUsageGet,
} from './wire'

it('accepts the queue and approval replies the daemon writes', () => {
  for (const reply of [queueGet, legacyQueue]) {
    expect(isServerMessage(reply)).toBe(true)
    expect(isQueueGet(reply)).toBe(true)
  }
  expect(isServerMessage(approvalList)).toBe(true)
  expect(isApprovalList(approvalList)).toBe(true)
})

it('accepts configured queue and missing work folder replies', () => {
  expect(isServerMessage(queueConfigured)).toBe(true)
  expect(isQueueConfigured(queueConfigured)).toBe(true)
  expect(isServerMessage(unavailableWorkdir)).toBe(true)
  expect(isHarnessList(unavailableWorkdir)).toBe(true)
})

it('sends a queue task only with local origin and a valid shape', () => {
  const { queue_id, title, workspace_alias, tool } = queueAdd.params
  const command = newCommand('queue.add', { queue_id, title, workspace_alias, tool })
  expect(isLocalCommand(command)).toBe(true)
  const remote = structuredClone(command)
  remote.params._meta.origin = 'remote'
  expect(isLocalCommand(remote)).toBe(false)
  expect(isLocalCommand(newCommand('queue.add', { queue_id, title, workspace_alias }))).toBe(false)
})

it.each([
  ['Conferir documentação', true],
  ['a'.repeat(120), true],
  ['a'.repeat(121), false],
  ['two  spaces', false],
  ['...', false],
  ['', false],
])('checks the task text %j against the contract', (title, valid) => {
  expect(isQueueTaskTitle(title)).toBe(valid)
})

it('accepts the usage reply and refuses a profile that carries the configuration folder', () => {
  expect(isServerMessage(usageGet)).toBe(true)
  expect(isUsageGet(usageGet)).toBe(true)
  expect(isHarnessList(usageGet)).toBe(false)
  expect(isServerMessage(usageWithPath)).toBe(false)
  expect(isUsageGet(usageWithPath)).toBe(false)
})
