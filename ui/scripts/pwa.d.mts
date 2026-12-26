import type { Plugin } from 'vite'

export function pwa(): Plugin
export function cachedFiles(bundle: object): string[]
export function workerSource(assets: string[], worker: string): string
