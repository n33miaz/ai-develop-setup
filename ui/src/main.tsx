import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import {
  desktopBridge,
  followNewLinks,
  replaySettings,
  selectCoreClient,
  selectDesktopClient,
} from './api/bootstrap'
import type { CoreClient } from './api'
import { App } from './App'
import { inboxRefreshInterval } from './components/InboxCounts/useInboxCounts'
import { createTranslator, I18nContext, resolveLocale } from './i18n'
import { installOffer } from './pwa/install'
import { update } from './pwa/updates'
import { SampleGate } from './sample/SampleGate'
import './styles/theme.css'
import './styles/global.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root element')

const locale = resolveLocale(navigator.language)
document.documentElement.lang = locale

const configuredStreams: unknown = import.meta.env.VITE_CORE_SESSION_STREAMS
const sessionStreams =
  typeof configuredStreams === 'string'
    ? configuredStreams
        .split(',')
        .map((stream) => stream.trim())
        .filter(Boolean)
    : []

const harnesses = [
  ...new Set(
    String(import.meta.env.VITE_CORE_HARNESSES ?? '')
      .split(',')
      .map((value) => value.trim())
      .filter(Boolean),
  ),
]

const workdir = String(import.meta.env.VITE_CORE_WORKDIR ?? 'default')

const configuredDebounce = Number(import.meta.env.VITE_CORE_RESIZE_DEBOUNCE_MS ?? 150)

const resizeDebounceMs =
  Number.isFinite(configuredDebounce) && configuredDebounce >= 0 ? configuredDebounce : 150

const inboxRefreshMs = inboxRefreshInterval(import.meta.env.VITE_INBOX_REFRESH_MS)

function render(root: HTMLElement) {
  const replay = replaySettings(
    import.meta.env.VITE_CORE_REPLAY_EVENTS,
    import.meta.env.VITE_CORE_REPLAY_BYTES,
  )
  const bridge = desktopBridge(window)
  const t = createTranslator(locale)
  const react = createRoot(root)
  let connections = 0
  // A chave nova descarta sessões e avisos da conexão anterior, que se desliga ao sair.
  const app = (client: CoreClient, live: boolean) => (
    <App
      key={connections}
      client={client}
      live={live}
      desktop={Boolean(bridge)}
      sessionStreams={sessionStreams}
      harnesses={harnesses}
      workdir={workdir}
      resizeDebounceMs={resizeDebounceMs}
      inboxRefreshMs={inboxRefreshMs}
    />
  )
  // Sem conexão, os exemplos chegam antes da tela; um link novo troca tudo, mesmo no meio disso.
  const show = (selected: { client: CoreClient; live: true } | null) => {
    connections += 1
    react.render(
      <StrictMode>
        <I18nContext value={t}>
          {selected ? (
            app(selected.client, true)
          ) : (
            <SampleGate>{(client) => app(client, false)}</SampleGate>
          )}
        </I18nContext>
      </StrictMode>,
    )
  }
  // Na janela do desktop a conexão vem da casca, nunca do endereço.
  if (!bridge) followNewLinks(window, show, undefined, replay)
  try {
    show(
      bridge
        ? selectDesktopClient(
            bridge,
            replay,
            import.meta.env.VITE_DESKTOP_RETRY_INITIAL_MS,
            import.meta.env.VITE_DESKTOP_RETRY_MAX_MS,
            import.meta.env.VITE_DESKTOP_RETRY_STABLE_MS,
            import.meta.env.VITE_DESKTOP_RETRY_MAX_ATTEMPTS,
          )
        : selectCoreClient(window, undefined, replay),
    )
  } catch {
    react.render(<p role="alert">{t('connection.bootstrapFailed')}</p>)
  }
}

installOffer.listen(window)
void update.load()
render(root)
