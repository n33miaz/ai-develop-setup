import { createPiece } from '../../pwa/piece'

/** O xterm.js, seu ajuste de tamanho e sua folha de estilo, fora do primeiro script. */
export const terminalEngine = createPiece(() => import('./xterm'))
