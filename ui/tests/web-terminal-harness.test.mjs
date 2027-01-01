import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { EventEmitter, once } from 'node:events'
import fs from 'node:fs/promises'
import {
  lstat,
  mkdir,
  mkdtemp,
  readdir,
  readFile,
  rmdir,
  unlink,
  writeFile,
} from 'node:fs/promises'
import { createServer as createHttpServer } from 'node:http'
import { syncBuiltinESMExports } from 'node:module'
import { createServer } from 'node:net'
import { dirname, join, sep } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'
import { startBrowser } from './web-terminal-browser.mjs'
import { cdpRequests, stop, until, withTestProcesses } from './web-terminal-harness.mjs'
import { browserEnvironment, withTestDirectory } from './web-terminal-scratch.mjs'

test('partial startup preserves the failure and reaps every started process', async (t) => {
  const started = []
  t.after(async () => {
    for (const child of started) await stop(child)
  })
  await assert.rejects(
    withTestProcesses(async (start) => {
      for (let i = 0; i < 2; i++) {
        const { child } = start(process.execPath, ['-e', 'setTimeout(() => {}, 30000)'], {
          env: {},
        })
        started.push(child)
        await once(child, 'spawn')
      }
      throw new Error('partial startup')
    }),
    /^Error: partial startup$/,
  )
  for (const child of started) assert.ok(child.exitCode !== null || child.signalCode !== null)
})

test('readiness reports a spawn failure without exposing the command', async () => {
  await assert.rejects(
    withTestProcesses(async (start) => {
      const process = start('https://example.invalid/#private-link', [])
      await process.waitForReady(() => false, 'Terminal host did not become ready', 2)
    }),
    { message: 'Terminal host did not become ready: could not start process' },
  )
})

test('readiness reports an early exit without exposing standard output', async () => {
  await assert.rejects(
    withTestProcesses(async (start) => {
      const daemon = start(process.execPath, [
        '-e',
        `console.log('https://example.invalid/#private-link'); process.exitCode = 23`,
      ])
      await daemon.waitForReady(() => false, 'Daemon did not become ready', 50)
    }),
    { message: 'Daemon did not become ready: process exited with code 23' },
  )
})

async function startupFailure(script, attempts = 50) {
  let failure
  await assert.rejects(
    withTestProcesses(async (start) => {
      const child = start(process.execPath, ['-e', script])
      await child.waitForReady(() => false, 'Process did not become ready', attempts)
    }),
    (error) => {
      failure = error.message
      return true
    },
  )
  return failure
}

test('a startup failure reports the last lines of the error output', async () => {
  const message = await startupFailure(String.raw`
    for (let line = 0; line < 100; line++) console.error('noise ' + line + '.')
    console.error('\x1b[31mfatal: socket path too long\x1b[0m')
    process.exitCode = 23
  `)
  const lines = message.split('\n')
  assert.equal(lines[0], 'Process did not become ready: process exited with code 23')
  assert.equal(lines[1], 'Last lines of stderr:')
  assert.equal(lines.at(-1), 'fatal: socket path too long')
  assert.equal(lines.length, 22)
  assert.ok(!message.includes('noise 80.'))
})

test('a startup timeout reports the error output of a running process', async () => {
  const message = await startupFailure(
    `console.error('still waiting'); setTimeout(() => {}, 30000)`,
    20,
  )
  assert.equal(message, 'Process did not become ready\nLast lines of stderr:\nstill waiting')
})

test('the reported error output has a size limit', async () => {
  const message = await startupFailure(
    `process.stderr.write('long line '.repeat(5000) + 'end'); process.exitCode = 1`,
  )
  assert.ok(message.endsWith('end'))
  assert.ok(message.length < 4200)
})

// The daemon encodes 32 bytes as unpadded base64url.
const runToken = Buffer.alloc(32, 0xfb).toString('base64url')

test('the reported error output hides links and 43-character tokens', async () => {
  assert.equal(runToken.length, 43)
  const shorter = runToken.slice(0, 42)
  const message = await startupFailure(`
    console.error('open http://127.0.0.1:5173/#core=ws://127.0.0.1:1&token=${runToken} now')
    console.error('listening on ws://127.0.0.1:1234/devtools')
    console.error('bootstrap 1234 ${runToken}')
    console.error('short value ${shorter}')
    process.exitCode = 1
  `)
  assert.deepEqual(message.split('\n').slice(2), [
    'open [redacted] now',
    'listening on [redacted]',
    'bootstrap 1234 [redacted]',
    `short value ${shorter}`,
  ])
})

test('a token cut by the capture limit is not reported', async () => {
  // The last 64 KiB of this output start inside the token.
  const message = await startupFailure(`
    process.stderr.write('x '.repeat(10) + '${runToken}' + ' http://h/' + 'a'.repeat(65510) + '\\nlast\\n')
    process.exitCode = 1
  `)
  assert.deepEqual(message.split('\n').slice(2), ['last'])
})

test('readiness matches output that a process colors', async () => {
  await withTestProcesses(async (start) => {
    const server = start(process.execPath, [
      '-e',
      String.raw`console.log('http://127.0.0.1:\x1b[1m5173\x1b[22m/'); setTimeout(() => {}, 30000)`,
    ])
    await server.waitForReady(
      (output) => output.includes('http://127.0.0.1:5173'),
      'Server did not become ready',
      50,
    )
  })
})

const root = fileURLToPath(new URL('../..', import.meta.url))

test(
  'a long checkout path leaves room for the Unix socket',
  { skip: process.platform === 'win32' },
  async (t) => {
    const parent = join(root, '.test-tmp')
    await mkdir(parent, { recursive: true })
    const longRoot = await mkdtemp(join(parent, 'long-checkout-'.repeat(9)))
    t.after(async () => {
      await rmdir(join(longRoot, '.test-tmp'))
      await rmdir(longRoot)
    })

    const server = createServer()
    let socketPath
    try {
      await withTestDirectory(
        longRoot,
        async ({ scratch, channelName, socketDirectory = scratch }) => {
          socketPath = join(socketDirectory, `${channelName}.sock`)
          assert.ok(Buffer.byteLength(join(scratch, `${channelName}.sock`)) > 107)
          assert.ok(Buffer.byteLength(socketPath) <= 103, 'Unix socket path exceeds 103 bytes')
          server.listen(socketPath)
          await once(server, 'listening')
          assert.ok((await lstat(socketPath)).isSocket())
        },
      )
      await assert.rejects(readdir(dirname(socketPath)), { code: 'ENOENT' })
    } finally {
      if (server.listening) await new Promise((resolve) => server.close(resolve))
    }
  },
)

test(
  'a long checkout path leaves room for the browser socket',
  { skip: process.platform === 'win32' },
  async (t) => {
    const parent = join(root, '.test-tmp')
    await mkdir(parent, { recursive: true })
    const longRoot = await mkdtemp(join(parent, 'long-checkout-'.repeat(9)))
    t.after(async () => {
      await rmdir(join(longRoot, '.test-tmp'))
      await rmdir(longRoot)
    })

    await withTestDirectory(longRoot, async (paths) => {
      const { TMPDIR } = browserEnvironment({ TMPDIR: paths.scratch }, paths)
      // Chrome creates this directory and socket below TMPDIR and aborts when they do not fit.
      const directory = join(TMPDIR, 'com.google.Chrome.XXXXXX')
      const socketPath = join(directory, 'SingletonSocket')
      assert.ok(
        Buffer.byteLength(socketPath) <= 107,
        `Browser socket path exceeds 107 bytes: ${socketPath}`,
      )
      await mkdir(directory)
      const server = createServer()
      try {
        server.listen(socketPath)
        await once(server, 'listening')
        assert.ok((await lstat(socketPath)).isSocket())
      } finally {
        if (server.listening) await new Promise((resolve) => server.close(resolve))
        await rmdir(directory)
      }
    })
  },
)

test(
  'the browser temporary directory left in the socket directory is reported',
  { skip: process.platform === 'win32' },
  async (t) => {
    const fixture = await createScratchFixture()
    const reports = []
    let leftover
    let socketDirectory
    t.after(async () => {
      await ignoreMissing(rmdir(leftover))
      await ignoreMissing(rmdir(socketDirectory))
      await removeScratchFixture(fixture)
    })
    await withTestDirectory(
      fixture,
      async (paths) => {
        socketDirectory = paths.socketDirectory
        leftover = join(socketDirectory, 'org.chromium.Chromium.scoped_dir.test')
        await mkdir(leftover)
      },
      (message) => reports.push(message),
    )
    assert.deepEqual(await readdir(socketDirectory), ['org.chromium.Chromium.scoped_dir.test'])
    assert.deepEqual(reports, [`Browser test Unix socket directory ${socketDirectory}: 1 retained`])
  },
)

test('the browser keeps its scratch directory when no short one exists', () => {
  assert.deepEqual(browserEnvironment({ PATH: 'bin' }, { scratch: 'scratch' }), {
    PATH: 'bin',
    TMPDIR: 'scratch',
  })
})

// The launch call site, not browserEnvironment alone: it must receive the run paths.
async function launchRecordingBrowser(t, paths, env) {
  const server = createHttpServer((_request, response) => {
    response.writeHead(200, { 'content-type': 'application/json' })
    const page = { type: 'page', webSocketDebuggerUrl: 'ws://127.0.0.1/devtools/page/test' }
    response.end(JSON.stringify([page]))
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise((done) => server.close(done)))
  const launched = {}
  const start = (_program, args, options) => {
    launched.args = args
    launched.env = options.env
    return { waitForReady: async () => String(server.address().port) }
  }
  assert.equal(await startBrowser(start, paths, env), 'ws://127.0.0.1/devtools/page/test')
  return launched
}

test('the browser launch passes the run paths to its environment', async (t) => {
  const paths = {
    scratch: join(root, '.test-tmp', 'web-terminal-paths'),
    socketDirectory: join(root, '.test-tmp', 'ads-paths'),
    profile: join(root, '.test-tmp', 'browser-profile'),
    devToolsPort: join(root, '.test-tmp', 'browser-profile', 'DevToolsActivePort'),
  }
  const launched = await launchRecordingBrowser(t, paths, {
    PATH: 'bin',
    XDG_RUNTIME_DIR: paths.socketDirectory,
  })
  assert.equal(launched.env.PATH, 'bin')
  assert.equal(launched.env.XDG_RUNTIME_DIR, paths.socketDirectory)
  assert.equal(launched.env.TMPDIR, paths.socketDirectory)
  assert.ok(launched.args.includes(`--user-data-dir=${paths.profile}`))
})

test('the browser launch keeps the scratch fallback without a short socket path', async (t) => {
  const paths = {
    scratch: join(root, '.test-tmp', 'web-terminal-paths'),
    profile: join(root, '.test-tmp', 'browser-profile'),
    devToolsPort: join(root, '.test-tmp', 'browser-profile', 'DevToolsActivePort'),
  }
  const launched = await launchRecordingBrowser(t, paths, { PATH: 'bin' })
  assert.equal(launched.env.TMPDIR, paths.scratch)
})

// A launcher that fails a number of times, leaving a port file behind, before it works.
async function launchFlakyBrowser(t, failures, env, unanswered = 0) {
  const fixture = await createScratchFixture()
  t.after(() => removeScratchFixture(fixture))
  t.mock.method(console, 'warn', () => {})
  let dropped = 0
  const server = createHttpServer((request, response) => {
    // A browser that dies before answering leaves the request without a response.
    if (dropped < unanswered) {
      dropped++
      return request.socket.destroy()
    }
    const page = { type: 'page', webSocketDebuggerUrl: 'ws://127.0.0.1/devtools/page/test' }
    response.end(JSON.stringify([page]))
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise((done) => server.close(done)))
  const stalePorts = []
  let launches = 0
  const launcher = (devToolsPort) => () => {
    const launch = ++launches
    return {
      child: {},
      async waitForReady() {
        stalePorts.push(await readFile(devToolsPort, 'utf8').catch(() => undefined))
        if (launch <= Math.max(failures, unanswered)) await writeFile(devToolsPort, 'stale')
        if (launch > failures) return String(server.address().port)
        throw new Error(`launch ${launch} failed`)
      },
    }
  }
  const result = withTestDirectory(fixture, (paths) =>
    startBrowser(launcher(paths.devToolsPort), paths, env),
  )
  return { result, stalePorts, launches: () => launches }
}

test('a failed browser launch is retried without the earlier port', async (t) => {
  const { result, stalePorts, launches } = await launchFlakyBrowser(t, 1, {})
  assert.equal(await result, 'ws://127.0.0.1/devtools/page/test')
  assert.equal(launches(), 2)
  assert.deepEqual(stalePorts, [undefined, undefined])
})

test('a browser that never answers the page query is launched again', async (t) => {
  const { result, stalePorts, launches } = await launchFlakyBrowser(t, 0, {}, 1)
  assert.equal(await result, 'ws://127.0.0.1/devtools/page/test')
  assert.equal(launches(), 2)
  assert.deepEqual(stalePorts, [undefined, undefined])
})

// A child that ends only on the listed signal, or never.
function stubbornChild(endsOn) {
  const signals = []
  const child = Object.assign(new EventEmitter(), {
    pid: 1,
    exitCode: null,
    signalCode: null,
    kill(signal = 'SIGTERM') {
      signals.push(signal)
      if (signal !== endsOn) return
      child.signalCode = signal
      queueMicrotask(() => child.emit('exit', null, signal))
    },
    unref() {},
  })
  return { child, signals }
}

test('stopping a process that ignores the first signal forces it', { timeout: 5000 }, async () => {
  const { child, signals } = stubbornChild('SIGKILL')
  await stop(child, 20)
  assert.deepEqual(signals, ['SIGTERM', 'SIGKILL'])
})

test('stopping a process that never exits fails by the deadline', { timeout: 5000 }, async () => {
  const { child, signals } = stubbornChild()
  await assert.rejects(stop(child, 20), { message: 'Test process did not exit' })
  assert.deepEqual(signals, ['SIGTERM', 'SIGKILL'])
  assert.equal(child.listenerCount('exit'), 0)
})

test(
  'a process that never exits does not keep the others running',
  { timeout: 20000 },
  async (t) => {
    const started = []
    let kill
    t.after(async () => {
      if (kill) started[1].kill = kill
      for (const child of started) await stop(child)
    })
    await assert.rejects(
      withTestProcesses(async (start) => {
        for (let i = 0; i < 2; i++) {
          const { child } = start(process.execPath, ['-e', 'setTimeout(() => {}, 30000)'], {
            env: {},
          })
          started.push(child)
          await once(child, 'spawn')
        }
        // Processes stop in reverse order, so the second one is stopped first.
        kill = started[1].kill
        started[1].kill = () => true
      }, 200),
      { message: 'Test process did not exit' },
    )
    assert.ok(started[0].exitCode !== null || started[0].signalCode !== null)
  },
)

for (const [value, attempts] of [
  [undefined, 3],
  ['1', 1],
  ['5', 5],
  ['0', 3],
  ['many', 3],
]) {
  test(`browser launch attempts set to ${value} stop after ${attempts}`, async (t) => {
    const env = { BROWSER_LAUNCH_ATTEMPTS: value }
    const { result, launches } = await launchFlakyBrowser(t, Infinity, env)
    await assert.rejects(result, { message: `launch ${attempts} failed` })
    assert.equal(launches(), attempts)
  })
}

test('a launch retry continues when the port file vanishes before removal', async (t) => {
  let vanished = 0
  const mock = t.mock.method(fs, 'unlink', async (path) => {
    // Another process removes the file between the lookup and this removal.
    if (path.endsWith('DevToolsActivePort') && !vanished++) await unlinkFile(path)
    return unlinkFile(path)
  })
  syncBuiltinESMExports()
  t.after(() => {
    mock.mock.restore()
    syncBuiltinESMExports()
  })
  const { result, launches } = await launchFlakyBrowser(t, 1, {})
  assert.equal(await result, 'ws://127.0.0.1/devtools/page/test')
  assert.equal(launches(), 2)
  assert.equal(vanished, 1)
})

for (const replacement of ['directory', 'link']) {
  test(`a launch retry keeps the port of a profile replaced by a ${replacement}`, async (t) => {
    const fixture = await createScratchFixture()
    const profile = join(fixture, '.test-tmp', 'browser-profile')
    const original = join(fixture, 'original-profile')
    const other = replacement === 'link' ? join(fixture, 'other-profile') : profile
    const port = join(other, 'DevToolsActivePort')
    t.after(async () => {
      await ignoreMissing(unlink(port))
      if (replacement === 'link') await ignoreMissing(unlink(profile))
      await ignoreMissing(rmdir(other))
      await ignoreMissing(rmdir(original))
      await removeScratchFixture(fixture)
    })
    t.mock.method(console, 'warn', () => {})
    let launches = 0
    const start = () => ({
      child: {},
      async waitForReady() {
        if (++launches === 1) {
          await fs.rename(profile, original)
          await mkdir(other)
          if (replacement === 'link') await fs.symlink(other, profile, 'junction')
          await writeFile(port, 'other')
        }
        throw new Error(`launch ${launches} failed`)
      },
    })
    const failure = await withTestDirectory(
      fixture,
      (paths) => startBrowser(start, paths, {}),
      () => {},
    ).catch((error) => error)
    assert.deepEqual(await readdir(other), ['DevToolsActivePort'])
    assert.equal(await readFile(port, 'utf8'), 'other')
    assert.equal(failure.code, 'DIRECTORY_CHANGED')
    assert.equal(launches, 1)
  })
}

const stubHarness = `
export const stop = async () => {}
export const cdpRequests = () => {}
export const until = async () => {}
export const withTestProcesses = (run) =>
  run((_program, args) => ({
    child: {},
    async waitForReady() {
      if (args.includes('--headless')) throw new Error('stub browser')
      return 'ready'
    },
  }))
`

const stubScratch = `
import { fileURLToPath } from 'node:url'
const file = (name) => fileURLToPath(new URL('../../' + name, import.meta.url))
export const browserEnvironment = (env) => env
export const withTestDirectory = (_root, run) =>
  run({
    scratch: file('.'),
    profile: file('.'),
    workdir: file('.'),
    hostConfig: file('host.toml'),
    daemonConfig: file('daemon.toml'),
    inboxCounts: file('counts.json'),
    devToolsPort: file('DevToolsActivePort'),
    clearDevToolsPort: async () => {},
  })
`

// Importing the script evaluates all of it first; only the entry point runs it midway.
test('the browser script reaches the browser launch when run directly', async (t) => {
  const parent = join(root, '.test-tmp')
  await mkdir(parent, { recursive: true })
  const fixture = await mkdtemp(join(parent, 'entry-point-'))
  const script = join('ui', 'tests', 'web-terminal-browser.mjs')
  const suffix = process.platform === 'win32' ? '.exe' : ''
  const golden = join('contracts', 'golden', 'record.inbox-counts.v1', 'valid')
  const directories = [
    'ui',
    join('ui', 'tests'),
    'target',
    join('target', 'debug'),
    'contracts',
    join('contracts', 'golden'),
    dirname(golden),
    golden,
  ]
  const files = {
    [script]: await readFile(new URL('web-terminal-browser.mjs', import.meta.url)),
    [join('ui', 'tests', 'web-terminal-harness.mjs')]: stubHarness,
    [join('ui', 'tests', 'web-terminal-scratch.mjs')]: stubScratch,
    [join('target', 'debug', `ads-ptyhost${suffix}`)]: '',
    [join('target', 'debug', `ads-daemon${suffix}`)]: '',
    [join(golden, '01-base.json')]: '{}',
  }
  t.after(async () => {
    for (const name of [...Object.keys(files), 'host.toml', 'daemon.toml', 'counts.json']) {
      await ignoreMissing(unlink(join(fixture, name)))
    }
    for (const name of [...directories].reverse()) await ignoreMissing(rmdir(join(fixture, name)))
    await rmdir(fixture)
  })
  for (const name of directories) await mkdir(join(fixture, name))
  for (const [name, content] of Object.entries(files)) {
    await writeFile(join(fixture, name), content, { mode: 0o755 })
  }

  const env = {
    ...process.env,
    CARGO_TARGET_DIR: join(fixture, 'target'),
    CHROMIUM_BIN: process.execPath,
  }
  delete env.BROWSER_LAUNCH_ATTEMPTS
  const run = spawnSync(process.execPath, [join(fixture, script)], {
    env,
    encoding: 'utf8',
    timeout: 30000,
  })
  assert.match(run.stderr, /Browser launch 2 of 3 failed: stub browser/)
  assert.equal(run.status, 1)
})

test('the last failed browser launch reports its error output', async (t) => {
  t.mock.method(console, 'warn', () => {})
  const paths = {
    scratch: join(root, '.test-tmp'),
    profile: join(root, '.test-tmp', 'absent-profile'),
    devToolsPort: join(root, '.test-tmp', 'absent-profile', 'DevToolsActivePort'),
    clearDevToolsPort: async () => {},
  }
  let launches = 0
  await assert.rejects(
    withTestProcesses((start) => {
      const failing = (_program, _args, options) => {
        const script = `console.error('crash ${++launches}'); process.exitCode = 21`
        return start(process.execPath, ['-e', script], options)
      }
      return startBrowser(failing, paths, { ...process.env, BROWSER_LAUNCH_ATTEMPTS: '2' })
    }),
    {
      message:
        'Test browser failed to open DevTools: process exited with code 21\n' +
        'Last lines of stderr:\ncrash 2',
    },
  )
})

test('browser scratch removes known files and empty directories on success', async (t) => {
  const fixture = await createScratchFixture()
  let scratch
  await withTestDirectory(fixture, async (paths) => {
    scratch = paths.scratch
    t.after(async () => {
      for (const file of [paths.hostConfig, paths.daemonConfig, paths.devToolsPort]) {
        await ignoreMissing(unlink(file))
      }
      for (const directory of [paths.profile, paths.workdir, scratch]) {
        await ignoreMissing(rmdir(directory))
      }
      await removeScratchFixture(fixture)
    })
    for (const file of [paths.hostConfig, paths.daemonConfig, paths.devToolsPort]) {
      await writeFile(file, 'fixture')
    }
  })
  await assert.rejects(readdir(scratch), { code: 'ENOENT' })
  assert.deepEqual(await readdir(join(fixture, '.test-tmp')), [])
})

test('browser scratch preserves unexpected entries and the original failure', async (t) => {
  const fixture = await createScratchFixture()
  const reports = []
  const failure = new Error('browser failed')
  let paths
  await assert.rejects(
    withTestDirectory(
      fixture,
      async (layout) => {
        paths = layout
        const extras = [paths.profile, paths.workdir].map((path) => join(path, 'unexpected'))
        t.after(async () => {
          for (const file of [paths.hostConfig, paths.devToolsPort, ...extras]) {
            await ignoreMissing(unlink(file))
          }
          for (const directory of [
            paths.daemonConfig,
            paths.profile,
            paths.workdir,
            paths.scratch,
          ]) {
            await ignoreMissing(rmdir(directory))
          }
          await removeScratchFixture(fixture)
        })
        await writeFile(paths.hostConfig, 'fixture')
        await writeFile(paths.devToolsPort, 'fixture')
        for (const extra of extras) await writeFile(extra, 'preserve')
        await mkdir(paths.daemonConfig)
        throw failure
      },
      (message) => reports.push(message),
    ),
    (error) => error === failure,
  )
  assert.deepEqual((await readdir(paths.scratch)).sort(), ['daemon.toml', 'work'])
  assert.deepEqual(await readdir(paths.profile), ['unexpected'])
  assert.equal(reports.length, 2)
  assert.ok(reports[0].includes(paths.scratch))
  assert.match(reports[0], /work \(1 retained\).*root \(1 retained\)/)
})

test('browser scratch reports the cleanup error code without replacing the test failure', async (t) => {
  const fixture = await createScratchFixture()
  const reports = []
  const failure = new Error('browser failed')
  const privatePath = '/third-party/private-profile'
  const blocked = Object.assign(new Error(`unlink failed: ${privatePath}`), {
    code: 'EBUSY',
    path: privatePath,
  })
  let paths
  const mock = t.mock.method(fs, 'unlink', async (path) => {
    if (path === paths?.hostConfig) throw blocked
    return unlinkFile(path)
  })
  syncBuiltinESMExports()
  t.after(async () => {
    mock.mock.restore()
    syncBuiltinESMExports()
    if (paths) {
      await ignoreMissing(unlink(paths.hostConfig))
      await ignoreMissing(unlink(paths.daemonConfig))
      await ignoreMissing(rmdir(paths.profile))
      await ignoreMissing(rmdir(paths.workdir))
      await ignoreMissing(rmdir(paths.scratch))
    }
    await removeScratchFixture(fixture)
  })
  await assert.rejects(
    withTestDirectory(
      fixture,
      async (layout) => {
        paths = layout
        await writeFile(paths.hostConfig, 'blocked')
        await writeFile(paths.daemonConfig, 'removable')
        throw failure
      },
      (message) => reports.push(message),
    ),
    (error) => error === failure,
  )
  assert.deepEqual(await readdir(paths.scratch), ['host.toml'])
  assert.match(reports.join('\n'), /cleanup incomplete \(EBUSY\)/)
  assert.ok(!reports.join('\n').includes(privatePath))
})

const unlinkFile = unlink

test('consecutive runs reuse one browser profile', async (t) => {
  const fixture = await createScratchFixture()
  const profile = join(await fs.realpath(fixture), '.test-tmp', 'browser-profile')
  const kept = join(profile, 'Preferences')
  const runs = []
  t.after(async () => {
    for (const { path } of runs) {
      if (path === profile) continue
      await ignoreMissing(unlink(join(path, 'Preferences')))
      await ignoreMissing(rmdir(path))
    }
    await ignoreMissing(unlink(kept))
    await ignoreMissing(rmdir(profile))
    await removeScratchFixture(fixture)
  })
  for (let run = 0; run < 2; run++) {
    await withTestDirectory(fixture, async (paths) => {
      const { ino } = await lstat(paths.profile, { bigint: true })
      runs.push({ path: paths.profile, ino })
      if (run === 0) await writeFile(join(paths.profile, 'Preferences'), 'kept')
    })
  }
  assert.deepEqual(runs[1], runs[0])
  assert.equal(runs[0].path, profile)
  assert.equal(await readFile(kept, 'utf8'), 'kept')
  assert.deepEqual(await readdir(join(fixture, '.test-tmp')), ['browser-profile'])
})

test('a locked browser profile is refused with instructions until released', async (t) => {
  const fixture = await createScratchFixture()
  const parent = join(fixture, '.test-tmp')
  const lock = join(parent, 'browser-profile.lock')
  t.after(async () => {
    await ignoreMissing(unlink(lock))
    await removeScratchFixture(fixture)
  })
  const refused = (error) =>
    error.message.includes('browser-profile.lock') &&
    error.message.includes('delete that file and run again')
  const unexpected = () => assert.fail('the locked profile was used')

  await withTestDirectory(fixture, async () => {
    const before = await readdir(parent)
    await assert.rejects(withTestDirectory(fixture, unexpected), refused)
    assert.deepEqual(await readdir(parent), before)
  })

  // What an interrupted run leaves behind.
  await writeFile(lock, 'interrupted')
  await assert.rejects(withTestDirectory(fixture, unexpected), refused)
  assert.equal(await readFile(lock, 'utf8'), 'interrupted')
  await unlink(lock)
  assert.equal(await withTestDirectory(fixture, () => 'ran'), 'ran')
})

test('a linked browser profile is refused and its target stays intact', async (t) => {
  const fixture = await createScratchFixture()
  const parent = join(fixture, '.test-tmp')
  const profile = join(parent, 'browser-profile')
  const target = join(fixture, 'target')
  const port = join(target, 'DevToolsActivePort')
  await mkdir(target)
  await writeFile(port, 'outside')
  await fs.symlink(target, profile, 'junction')
  t.after(async () => {
    await unlink(profile)
    await ignoreMissing(unlink(port))
    await rmdir(target)
    await removeScratchFixture(fixture)
  })
  await assert.rejects(
    withTestDirectory(fixture, () => assert.fail('the linked profile was used')),
    /not a real directory/,
  )
  assert.equal(await readFile(port, 'utf8'), 'outside')
  assert.ok((await lstat(profile)).isSymbolicLink())
  assert.deepEqual(await readdir(parent), ['browser-profile'])
})

test('a DevTools port left by an earlier run is not read', async (t) => {
  const fixture = await createScratchFixture()
  const profile = join(fixture, '.test-tmp', 'browser-profile')
  const port = join(profile, 'DevToolsActivePort')
  await mkdir(profile)
  await writeFile(port, '1234\n/devtools/browser/old')
  t.after(async () => {
    await ignoreMissing(unlink(port))
    await ignoreMissing(rmdir(profile))
    await removeScratchFixture(fixture)
  })
  await withTestDirectory(fixture, async (paths) => {
    // The path the browser test polls, and the one inside the profile it launches with.
    for (const path of [paths.devToolsPort, join(paths.profile, 'DevToolsActivePort'), port]) {
      await assert.rejects(readFile(path, 'utf8'), { code: 'ENOENT' })
    }
    assert.equal(await fs.realpath(paths.profile), await fs.realpath(profile))
  })
})

test('the retained report reads only the first level and follows no links', async (t) => {
  const fixture = await createScratchFixture()
  const parent = join(await fs.realpath(fixture), '.test-tmp')
  const old = join(parent, 'web-terminal-previous')
  const oldProfile = join(old, 'browser')
  const oldFiles = [join(old, 'host.toml'), join(oldProfile, 'payload')]
  const linked = join(parent, 'web-terminal-link')
  await mkdir(oldProfile, { recursive: true })
  for (const file of oldFiles) await writeFile(file, 'fixture')
  await fs.symlink(oldProfile, linked, 'junction')
  const visited = []
  const mocks = ['lstat', 'readdir'].map((name) => {
    const call = fs[name]
    return t.mock.method(fs, name, (path, ...rest) => {
      visited.push(path)
      return call(path, ...rest)
    })
  })
  const restore = () => {
    for (const mock of mocks) mock.mock.restore()
    syncBuiltinESMExports()
  }
  t.after(async () => {
    restore()
    await unlink(linked)
    for (const file of oldFiles) await unlink(file)
    await rmdir(oldProfile)
    await rmdir(old)
    await removeScratchFixture(fixture)
  })
  const reports = []
  syncBuiltinESMExports()
  await withTestDirectory(
    fixture,
    () => {},
    (message) => reports.push(message),
  )
  restore()
  assert.ok(visited.includes(old))
  const inside = (path) =>
    path === oldProfile || [oldProfile, linked].some((base) => path.startsWith(base + sep))
  assert.deepEqual(visited.filter(inside), [])
  assert.deepEqual(reports, ['Retained web-terminal-* directories: 1 (2 first-level entries)'])
})

async function createScratchFixture() {
  const base = join(root, '.test-tmp')
  await mkdir(base, { recursive: true })
  const fixture = await mkdtemp(join(base, 'scratch-test-'))
  await mkdir(join(fixture, '.test-tmp'))
  return fixture
}

async function removeScratchFixture(fixture) {
  await rmdir(join(fixture, '.test-tmp'))
  await rmdir(fixture)
}

async function ignoreMissing(operation) {
  try {
    await operation
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
  }
}

class TestSocket extends EventTarget {
  send(message) {
    this.lastId = JSON.parse(message).id
  }

  reply(id, result, error) {
    const data = JSON.stringify({ id, result, error })
    this.dispatchEvent(new MessageEvent('message', { data }))
  }
}

test('polling asks again when a navigation drops an evaluation', { timeout: 2000 }, async () => {
  const ws = new TestSocket()
  const send = cdpRequests(ws)
  const dropped = { code: -32000, message: 'Inspected target navigated or closed' }
  let polls = 0
  const result = await until(
    () => {
      const request = send('Runtime.evaluate')
      if (++polls === 1) ws.reply(ws.lastId, undefined, dropped)
      else ws.reply(ws.lastId, 'loaded')
      return request
    },
    'Page did not load',
    3,
  )
  assert.equal(result, 'loaded')
  assert.equal(polls, 2)
})

test(
  'a polling timeout reports the last swallowed error as its cause',
  { timeout: 2000 },
  async () => {
    const dropped = { message: 'Inspected target navigated or closed', data: runToken }
    let polls = 0
    await assert.rejects(
      until(
        () => {
          if (++polls === 3) return false
          throw new Error(`Evaluation ${polls} dropped: ${runToken}`, { cause: dropped })
        },
        'Page did not load',
        3,
      ),
      (error) => {
        const message = 'Evaluation 2 dropped: [redacted]'
        assert.equal(error.message, `Page did not load: ${message}`)
        assert.equal(error.cause.message, message)
        assert.equal(error.cause.cause, undefined)
        return true
      },
    )
  },
)

test('a polling timeout without errors has no cause', { timeout: 2000 }, async () => {
  await assert.rejects(
    until(() => false, 'Never ready', 1),
    (error) => error.message === 'Never ready' && error.cause === undefined,
  )
})

test('polling stops on any other protocol error', { timeout: 2000 }, async () => {
  const ws = new TestSocket()
  const send = cdpRequests(ws)
  let polls = 0
  await assert.rejects(
    until(
      () => {
        polls++
        const request = send('Runtime.evaluate')
        ws.reply(ws.lastId, undefined, { code: -32602, message: 'Invalid parameters' })
        return request
      },
      'Page did not load',
      3,
    ),
    { message: 'Runtime.evaluate failed: Invalid parameters' },
  )
  assert.equal(polls, 1)
})

for (const event of ['close', 'error']) {
  test(`all CDP calls reject on socket ${event}`, { timeout: 2000 }, async () => {
    const ws = new TestSocket()
    const send = cdpRequests(ws)
    const calls = [send('Page.navigate'), send('Runtime.evaluate')]
    ws.dispatchEvent(new Event(event))
    calls.push(send('Page.bringToFront'))
    await Promise.all(calls.map((call) => assert.rejects(call, /disconnected/)))
  })
}

test('a late CDP response cannot complete another request', { timeout: 2000 }, async () => {
  const ws = new TestSocket()
  const send = cdpRequests(ws, 50)
  const first = send('Page.navigate')
  const firstId = ws.lastId
  await assert.rejects(first, /Page.navigate timed out/)
  const second = send('Runtime.evaluate')
  ws.reply(firstId, 'late')
  ws.reply(ws.lastId, 'current')
  assert.equal(await second, 'current')
})

test('only the global stylesheet reads the distances of the system bars', async () => {
  const source = fileURLToPath(new URL('../src/', import.meta.url))
  const reads = []
  for (const file of await readdir(source, { recursive: true })) {
    if (!file.endsWith('.css')) continue
    const css = await readFile(join(source, file), 'utf8')
    for (const [read] of css.matchAll(/env\(\s*safe-area-inset-[^)]*\)/g)) {
      reads.push(`${file.replaceAll(sep, '/')}: ${read}`)
    }
  }
  assert.deepEqual(
    reads.sort(),
    ['bottom', 'left', 'right', 'top'].map(
      (side) => `styles/global.css: env(safe-area-inset-${side}, 0px)`,
    ),
  )
})
