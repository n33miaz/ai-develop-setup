import * as validators from 'virtual:graph-validator'
import { validateGraphDocument } from '../api/graph'
import type { RecordGraphV1 } from '../api/contracts'

/** Reads an exported graph.json; throws when it breaks the contract or its cross-references. */
export function parseGraphDocument(text: string): RecordGraphV1 {
  const value: unknown = JSON.parse(text)
  if (validators.urn_ads_record_graph_1?.(value) !== true) {
    throw new Error('invalid graph document')
  }
  const doc = value as RecordGraphV1
  validateGraphDocument(doc)
  return doc
}
