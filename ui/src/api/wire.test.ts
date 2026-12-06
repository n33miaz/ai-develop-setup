import { expect, it } from 'vitest'
import usageGet from '../../../contracts/golden/contract.local-api.server-message.v11/valid/10-usage-get.json'
import usageWithPath from '../../../contracts/golden/contract.local-api.server-message.v11/invalid/14-usage-with-config-directory.json'
import queueGet from '../../../contracts/golden/contract.local-api.server-message.v10/valid/05-queue-get.json'
import approvalList from '../../../contracts/golden/contract.local-api.server-message.v10/valid/06-approval-list.json'
import legacyQueue from '../../../contracts/golden/contract.local-api.server-message.v10/valid/07-legacy-queue.json'
import unavailableWorkdir from '../../../contracts/golden/contract.local-api.server-message.v10/valid/08-unavailable-workdir.json'
import queueConfigured from '../../../contracts/golden/contract.local-api.server-message.v10/valid/09-queue-configured.json'
import {
  isApprovalList,
  isHarnessList,
  isQueueConfigured,
  isQueueGet,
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

it('accepts the usage reply and refuses a profile that carries the configuration folder', () => {
  expect(isServerMessage(usageGet)).toBe(true)
  expect(isUsageGet(usageGet)).toBe(true)
  expect(isHarnessList(usageGet)).toBe(false)
  expect(isServerMessage(usageWithPath)).toBe(false)
  expect(isUsageGet(usageWithPath)).toBe(false)
})
