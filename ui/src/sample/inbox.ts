import counts from '../../../contracts/golden/record.inbox-counts.v1/valid/01-base.json'
import type { InboxCountsValue } from '../components/InboxCounts/InboxCounts'

export const sampleInbox: InboxCountsValue = { ...counts, version: 1 }
