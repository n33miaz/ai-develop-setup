import { describe, expect, test } from 'vitest'
import { DEFAULT_LIMIT_KB, firstScriptLimit } from '../../scripts/first-script.mjs'
import config from '../../vite.config'

test('uses the same loopback address and strict port for development and preview', () => {
  const endpoint = { host: '127.0.0.1', port: 5173, strictPort: true }
  expect(config.server).toMatchObject(endpoint)
  expect(config.preview).toMatchObject(endpoint)
})

describe('first script limit', () => {
  const chunk = (size: number, more: object = {}) => ({
    type: 'chunk',
    code: 'x'.repeat(size),
    imports: [],
    ...more,
  })
  const check = (bundle: object, configured?: string) => {
    const hook = firstScriptLimit(configured).generateBundle as unknown as {
      handler: (this: unknown, options: unknown, bundle: object) => void
    }
    const error = (message: string) => {
      throw new Error(message)
    }
    hook.handler.call({ error }, {}, bundle)
  }

  test('counts the entry and what it imports, not what it loads on demand', () => {
    const bundle = {
      'entry.js': chunk(600, { isEntry: true, imports: ['shared.js'] }),
      'shared.js': chunk(500, { imports: ['entry.js'] }),
      'later.js': chunk(9000),
    }
    expect(() => {
      check(bundle, '1.1')
    }).not.toThrow()
    expect(() => {
      check(bundle, '1')
    }).toThrow(/1\.1 kB/)
  })

  test.each(['', '0', '-1', 'many'])('uses the default for the value "%s"', (configured) => {
    const size = DEFAULT_LIMIT_KB * 1000
    expect(() => {
      check({ 'entry.js': chunk(size, { isEntry: true }) }, configured)
    }).not.toThrow()
    expect(() => {
      check({ 'entry.js': chunk(size + 1, { isEntry: true }) }, configured)
    }).toThrow()
  })
})
