import { useId, useRef, useState } from 'react'
import type { RecordGraphV1 } from '../api/contracts'
import { PanelFrame } from '../components/Panel'
import { useT } from '../i18n'
import type * as View from './view'

const DEFAULT_MAX_FILE_MB = 64

type Loaded =
  | { doc: RecordGraphV1; Canvas: typeof View.GraphCanvas }
  | { failure: 'graph.invalid' | 'graph.tooLarge' | 'graph.unavailable' }
  | null

/** Opens an exported graph.json from this device and draws it; nothing is sent anywhere. */
export function GraphPanel({ maxFileMb = DEFAULT_MAX_FILE_MB }: { maxFileMb?: number }) {
  const t = useT()
  const id = useId()
  const [loaded, setLoaded] = useState<Loaded>(null)
  // Only the last chosen file may reach the screen.
  const latest = useRef(0)

  const load = async (file: File | undefined) => {
    const request = ++latest.current
    if (!file) {
      setLoaded(null)
      return
    }
    if (file.size > maxFileMb * 1_000_000) {
      setLoaded({ failure: 'graph.tooLarge' })
      return
    }
    // The validator and the drawing code stay out of the first script.
    const view = await import('./view').catch(() => undefined)
    let next: Loaded = { failure: 'graph.unavailable' }
    if (view) {
      try {
        next = { doc: view.parseGraphDocument(await file.text()), Canvas: view.GraphCanvas }
      } catch {
        next = { failure: 'graph.invalid' }
      }
    }
    if (request === latest.current) setLoaded(next)
  }

  const shown = loaded && 'doc' in loaded ? loaded : undefined
  const doc = shown?.doc
  const summary =
    doc && t('graph.summary', { nodes: String(doc.nodes.length), edges: String(doc.edges.length) })

  return (
    <PanelFrame heading={t('graph.heading')}>
      <p>
        <label htmlFor={id}>{t('graph.file')}</label>{' '}
        <input
          id={id}
          type="file"
          accept=".json,application/json"
          onChange={(event) => {
            void load(event.target.files?.[0])
          }}
        />
      </p>
      {loaded && 'failure' in loaded && (
        <p role="alert">{t(loaded.failure, { limit: String(maxFileMb) })}</p>
      )}
      {doc && summary && (
        <>
          <p role="status">{doc.nodes.length === 0 ? t('graph.empty') : summary}</p>
          {Object.values(doc.omitted).some((count) => count > 0) && <p>{t('graph.partial')}</p>}
          {doc.nodes.length > 0 && <shown.Canvas doc={doc} label={summary} />}
        </>
      )}
    </PanelFrame>
  )
}
