export const SCREEN_READER_STORAGE_KEY = 'ads.terminal.screenReader'

export function loadScreenReaderMode(): boolean {
  try {
    return localStorage.getItem(SCREEN_READER_STORAGE_KEY) === 'on'
  } catch {
    return false
  }
}

export function saveScreenReaderMode(enabled: boolean): void {
  try {
    localStorage.setItem(SCREEN_READER_STORAGE_KEY, enabled ? 'on' : 'off')
  } catch {
    // sem armazenamento: a escolha vale só nesta sessão
  }
}
