import '@testing-library/jest-dom/vitest'
import { cleanup } from '@testing-library/react'
import { afterEach, beforeAll } from 'vitest'
import { terminalEngine } from '../components/Terminal/engine'
import { samplePiece } from '../sample/piece'

// O jsdom não tem matchMedia nem canvas, e o xterm.js consulta os dois ao abrir.
const noop = (): void => undefined
const mediaQueryList = {
  matches: false,
  addEventListener: noop,
  removeEventListener: noop,
  addListener: noop,
  removeListener: noop,
}
window.matchMedia = (media: string) => ({ ...mediaQueryList, media }) as unknown as MediaQueryList
HTMLCanvasElement.prototype.getContext = () => null

// As partes sob demanda já chegaram, como depois da primeira tela. Aqui, e não na importação, para
// valerem os `vi.mock` do arquivo de teste.
beforeAll(async () => {
  await Promise.all([terminalEngine.load(), samplePiece.load()])
})

afterEach(() => {
  cleanup()
  document.documentElement.removeAttribute('data-theme')
  localStorage.clear()
})
