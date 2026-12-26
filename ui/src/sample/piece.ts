import { createPiece } from '../pwa/piece'

/** O cliente falso e os dados de exemplo; só a página sem conexão os pede. */
export const samplePiece = createPiece(() => import('./sample'))
