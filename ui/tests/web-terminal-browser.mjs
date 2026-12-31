import assert from 'node:assert/strict'
import { access, constants, readFile, stat, unlink, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { cdpRequests, stop, until, withTestProcesses } from './web-terminal-harness.mjs'
import { browserEnvironment, withTestDirectory } from './web-terminal-scratch.mjs'

const root = fileURLToPath(new URL('../..', import.meta.url))
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target', 'debug')
const windows = process.platform === 'win32'
const binary = (name) => join(target, name + (windows ? '.exe' : ''))
const chromium = process.env.CHROMIUM_BIN && resolve(process.env.CHROMIUM_BIN)

async function isExecutable(path) {
  try {
    await access(path, constants.X_OK)
    return (await stat(path)).isFile()
  } catch {
    return false
  }
}

async function checkLaunchables() {
  const problems = []
  if (!chromium || !(await isExecutable(chromium))) {
    const example = windows
      ? String.raw`$env:CHROMIUM_BIN = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'`
      : 'export CHROMIUM_BIN=/usr/bin/chromium'
    problems.push(
      chromium ? `Browser executable unavailable: ${chromium}` : 'CHROMIUM_BIN is unset.',
      `Set CHROMIUM_BIN to the path of your Chrome, Edge or Chromium executable, e.g.\n  ${example}`,
    )
  }
  const missing = []
  for (const name of ['ads-ptyhost', 'ads-daemon']) {
    const path = binary(name)
    if (!(await isExecutable(path))) missing.push(path)
  }
  if (missing.length) {
    problems.push(
      `Debug executables unavailable:\n  ${missing.join('\n  ')}`,
      'From the repository root, run: cargo build -p ads-ptyhost -p ads-daemon',
    )
  }
  if (problems.length) throw new Error(problems.join('\n'))
}

const origin = 'http://127.0.0.1:5173'

async function control(socket, key, modifiers = 2) {
  const code = key === 'Insert' ? 'Insert' : 'Key' + key.toUpperCase()
  const virtualKey = key === 'Insert' ? 45 : key.toUpperCase().charCodeAt(0)
  for (const type of ['rawKeyDown', 'keyUp']) {
    await socket('Input.dispatchKeyEvent', {
      type,
      key,
      code,
      windowsVirtualKeyCode: virtualKey,
      modifiers,
    })
  }
}

// The harness regression tests import this module; the suite only runs as the entry point.
if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  await checkLaunchables()
  await withTestDirectory(root, runBrowser)
}

async function runBrowser(paths) {
  let socket
  try {
    await withTestProcesses(async (start) => {
      await writeTestConfigs(paths)
      const env = testEnvironment(paths.scratch)
      const { daemon, link } = await startTerminalServices(start, paths, env)
      const url = await startBrowser(start, paths, env)
      socket = new WebSocket(url)
      await waitForOpen(socket)
      const page = browserPage(cdpRequests(socket))
      await openTerminal(page, link)
      await checkInbox(page, paths.inboxCounts)
      await checkKeyboardShortcuts(page)
      await checkSafeArea(page)
      await stop(daemon.child)
      await checkRecovery(page, link)
      await checkSampleMode(page)
    })
  } finally {
    socket?.close()
  }
}

async function writeTestConfigs(paths) {
  const { hostConfig, daemonConfig, inboxCounts, workdir, channelName } = paths
  await writeFile(hostConfig, `channel_name = '${channelName}'\n`)
  const golden = join(root, 'contracts/golden/record.inbox-counts.v1/valid/01-base.json')
  // The daemon treats an old count as missing.
  const counts = { ...JSON.parse(await readFile(golden, 'utf8')), counted_at: new Date() }
  await writeFile(inboxCounts, JSON.stringify(counts))
  await writeFile(
    daemonConfig,
    `storage = false
inbox_counts_file = '${inboxCounts}'
[workdirs]
default = '${workdir}'
[tools.claude]
program = '${process.execPath}'
args = ['${fileURLToPath(new URL('terminal-byte-echo.cjs', import.meta.url))}']
`,
  )
}

function testEnvironment(scratch) {
  return {
    ...process.env,
    LOCALAPPDATA: scratch,
    TEMP: scratch,
    TMP: scratch,
    TMPDIR: scratch,
    XDG_RUNTIME_DIR: scratch,
    VITE_CORE_HARNESSES: 'claude',
    VITE_INBOX_REFRESH_MS: '1000',
  }
}

async function startTerminalServices(
  start,
  { scratch, hostConfig, daemonConfig, socketDirectory = scratch },
  env,
) {
  const channelEnv = { ...env, XDG_RUNTIME_DIR: socketDirectory }
  const host = start(binary('ads-ptyhost'), ['--config', hostConfig], { env: channelEnv })
  await host.waitForReady(
    (output) => output.includes('listening on'),
    'Test terminal host failed to start',
  )
  const vite = start(process.execPath, ['node_modules/vite/bin/vite.js'], {
    cwd: join(root, 'ui'),
    env,
  })
  await vite.waitForReady(
    (output) => output.includes(origin),
    'Test Vite failed to start on port 5173',
  )
  const daemon = start(
    binary('ads-daemon'),
    ['--config', daemonConfig, '--host-config', hostConfig],
    { env: channelEnv },
  )
  const link = await daemon.waitForReady(
    (output) => output.split(/\r?\n/)[1] !== undefined && output.trim(),
    'Test daemon failed to issue a link',
  )
  return { daemon, link }
}

// Launches to try before giving up; BROWSER_LAUNCH_ATTEMPTS overrides it with a positive integer.
const defaultLaunchAttempts = 3

function launchAttempts(env) {
  const attempts = Number(env.BROWSER_LAUNCH_ATTEMPTS)
  return Number.isSafeInteger(attempts) && attempts > 0 ? attempts : defaultLaunchAttempts
}

async function launchBrowser(start, { scratch, socketDirectory, profile, devToolsPort }, env) {
  const attempts = launchAttempts(env)
  for (let attempt = 1; ; attempt++) {
    const browser = start(
      chromium,
      [
        '--headless',
        '--disable-gpu',
        '--disable-background-networking',
        '--lang=en-US',
        '--window-size=1366,800',
        '--no-first-run',
        '--remote-debugging-port=0',
        `--user-data-dir=${profile}`,
        'about:blank',
      ],
      { env: browserEnvironment(env, { scratch, socketDirectory }) },
    )
    try {
      // The failure message carries the last lines of the browser's stderr.
      return await browser.waitForReady(
        () =>
          readFile(devToolsPort, 'utf8')
            .then((data) => data.split('\n')[0])
            .catch(() => undefined),
        'Test browser failed to open DevTools',
      )
    } catch (error) {
      if (attempt >= attempts) throw error
      console.warn(`Browser launch ${attempt} of ${attempts} failed: ${error.message}`)
      // Two browsers cannot share the profile, and the next one must write its own port.
      await stop(browser.child)
      await unlink(devToolsPort).catch((failure) => {
        if (failure.code !== 'ENOENT') throw failure
      })
    }
  }
}

export async function startBrowser(start, paths, env) {
  const port = await launchBrowser(start, paths, env)
  const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
  return pages.find((page) => page.type === 'page').webSocketDebuggerUrl
}

function waitForOpen(socket) {
  return new Promise((ready, reject) => {
    socket.addEventListener('open', ready, { once: true })
    socket.addEventListener('error', reject, { once: true })
  })
}

function browserPage(send) {
  async function evaluate(expression) {
    const result = await send('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
    })
    assert.ok(!result.exceptionDetails, 'Browser evaluation failed')
    return result.result.value
  }
  const text = () => evaluate('document.body?.innerText')
  const hasText = (value) =>
    until(async () => (await text())?.includes(value), `Missing browser text: ${value}`)
  const state = (value) =>
    until(
      () => evaluate(`Boolean(document.querySelector('[data-state="${value}"]'))`),
      `Missing connection state: ${value}`,
    )
  async function navigateToBlank() {
    await send('Page.navigate', { url: 'about:blank' })
    await until(() => evaluate("location.href === 'about:blank'"), 'Blank page did not load')
  }
  return { send, evaluate, text, hasText, state, navigateToBlank }
}

async function openTerminal({ send, evaluate, state, hasText }, link) {
  await send('Browser.grantPermissions', {
    origin,
    permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'],
  })
  await send('Page.bringToFront')
  await send('Page.navigate', { url: link })
  await state('connected')
  await until(
    () =>
      evaluate(
        `[...document.querySelectorAll('button')].some(b => b.textContent.endsWith(' claude') && !b.disabled)`,
      ),
    'Tool button did not become available',
  )
  await evaluate(
    `[...document.querySelectorAll('button')].find(b => b.textContent.endsWith(' claude')).click()`,
  )
  await hasText('RAW READY')
  assert.equal(await evaluate('document.activeElement?.className'), 'xterm-helper-textarea')
}

async function checkInbox({ evaluate, hasText }, inboxCounts) {
  await hasText('6 open')
  const section = `[...document.querySelectorAll('section')].find(s => s.querySelector('h2')?.textContent === 'Owner inbox')`
  assert.deepEqual(
    await evaluate(
      `[...${section}.querySelectorAll('dl > div')].map(d => d.querySelector('dt').textContent + ': ' + d.querySelector('dd').textContent)`,
    ),
    [
      'Urgent: 1',
      'Overdue: 1',
      'Due within 3 days: 2',
      'High: 2',
      'Normal: 2',
      'Low: 0',
      'Waiting: 1',
      'Today: 1',
      'Up to 7 days: 2',
      'Older: 2',
      'Undated: 1',
    ],
  )
  assert.ok(
    await evaluate(`(() => {
      const usage = [...document.querySelectorAll('summary')].find(s => s.textContent === 'Usage and accounts')
      return Boolean(${section}.compareDocumentPosition(usage) & Node.DOCUMENT_POSITION_FOLLOWING)
    })()`),
    'Inbox counts must come before the usage panel',
  )
  await unlink(inboxCounts)
  await hasText('Counts unavailable')
  console.log('Served inbox counts reach the page and turn unavailable without their file')
}

async function checkKeyboardShortcuts({ send, evaluate, text, hasText }) {
  for (const [key, modifiers, value] of [
    ['v', 2, 'plain'],
    ['V', 10, 'shift'],
    ['Insert', 8, 'insert'],
  ]) {
    await evaluate(`navigator.clipboard.writeText('${value}')`)
    await control(send, key, modifiers)
    const payload = Buffer.from(`\x1b[200~${value}\x1b[201~`).toString('hex')
    await until(async () => {
      const screen = await text()
      assert.ok(!screen.includes('INPUT 16'), 'Substitute received ^V (0x16)')
      return screen.includes(`INPUT ${payload}`)
    }, `Substitute did not receive bracketed paste for ${value}`)
  }
  await control(send, 'c')
  await hasText('INPUT 03')

  // Select the first word in the terminal using xterm's mouse handling.
  const cell = await evaluate(`(() => {
    const screen = document.querySelector('.xterm-screen')
    const rect = screen.getBoundingClientRect()
    const row = screen.querySelector('.xterm-rows > div').getBoundingClientRect()
    return { x: rect.left + 4, y: row.top + row.height / 2 }
  })()`)
  for (const clickCount of [1, 2]) {
    for (const type of ['mousePressed', 'mouseReleased']) {
      await send('Input.dispatchMouseEvent', { ...cell, type, button: 'left', clickCount })
    }
  }
  await control(send, 'c')
  await until(
    () => evaluate(`navigator.clipboard.readText().then(value => value === 'RAW')`),
    'Ctrl+C did not copy selection',
  )
  assert.equal((await text()).match(/INPUT 03/g)?.length, 1)
  console.log('Browser keyboard shortcuts reached the substitute with the expected bytes')
}

async function checkSafeArea({ send, evaluate }) {
  // Each part returns the elements that must be inside the free area.
  const header = `[...document.querySelectorAll('header button')].filter((b) => b.offsetWidth)`
  const title = `[document.querySelector('h1')]`
  const lastLine = `[document.querySelector('.xterm-rows > div:last-child')]`
  const menu = `[[...document.querySelectorAll('nav button')].at(-1)]`

  // `reported` is what the system tells the page, when it differs from the area it covers.
  async function check(
    name,
    [width, height],
    insets,
    parts,
    { scrollTop = 0, reported = insets } = {},
  ) {
    await send('Emulation.setDeviceMetricsOverride', {
      width,
      height,
      deviceScaleFactor: 1,
      mobile: true,
    })
    await send('Emulation.setSafeAreaInsetsOverride', { insets: reported })
    let problems
    // The terminal fits its lines to the new size a moment later.
    const clear = async () => {
      problems = await evaluate(`(async () => {
        scrollTo(0, ${scrollTop})
        const size = [innerWidth, innerHeight, document.documentElement.scrollWidth].join()
        if (size !== '${width},${height},${width}') return 'window size ' + size
        // The page hears of a new size only in its next frame.
        await new Promise(requestAnimationFrame)
        return [${parts.map((part) => `...${part}`).join()}]
          .map((element) => {
            const box = element.getBoundingClientRect()
            const free =
              box.width > 0 && box.height > 0 &&
              box.top >= ${insets.top} && box.bottom <= innerHeight - ${insets.bottom} &&
              box.left >= ${insets.left} && box.right <= innerWidth - ${insets.right}
            const small = element.matches('button') && Math.min(box.width, box.height) < 44
            const middle = [(box.left + box.right) / 2, (box.top + box.bottom) / 2]
            const covered =
              element.closest('header') && !element.contains(document.elementFromPoint(...middle))
            if (free && !small && !covered) return ''
            return (element.textContent.trim() || 'last line') + ' ' + JSON.stringify(box)
          })
          .filter(Boolean)
          .join()
      })()`)
      return !problems
    }
    await until(clear, name, 30).catch((error) => {
      throw new Error(`${error.message}: ${problems}`, { cause: error })
    })
  }
  const clickMenu = () => evaluate(`document.querySelector('header button').click()`)
  // Walks with Tab to the terminal, or with Shift+Tab to the skip link; no stop may be under
  // something else.
  async function checkTabOrder(name, modifiers = 0) {
    let inMenu = false
    for (let press = 0; press < 30; press++) {
      const stop = await evaluate(`(() => {
        const element = document.activeElement
        if (!element || element === document.body) return { done: false }
        if (element.matches('.xterm-helper-textarea')) return { done: ${modifiers === 0} }
        const box = element.getBoundingClientRect()
        const hit = document.elementFromPoint((box.left + box.right) / 2, (box.top + box.bottom) / 2)
        return {
          done: element.matches('a[href="#terminal"]') && ${modifiers !== 0},
          menu: Boolean(element.closest('nav')),
          hidden: element.contains(hit) ? '' : element.textContent.trim() || element.tagName,
        }
      })()`)
      assert.ok(!stop.hidden, `${name}: focus is hidden on ${stop.hidden}`)
      inMenu ||= Boolean(stop.menu)
      if (stop.done) return assert.ok(inMenu || modifiers, `${name}: Tab never reached the menu`)
      for (const type of ['rawKeyDown', 'keyUp']) {
        await send('Input.dispatchKeyEvent', {
          type,
          key: 'Tab',
          code: 'Tab',
          windowsVirtualKeyCode: 9,
          modifiers,
        })
      }
    }
    assert.fail(`${name}: Tab did not get to the end`)
  }
  const upright = { top: 47, right: 0, bottom: 34, left: 0 }
  const sideways = { top: 0, right: 47, bottom: 21, left: 47 }

  await check('Phone', [390, 844], upright, [header, lastLine])
  await clickMenu()
  await check('Phone with the menu open', [390, 844], upright, [header, menu])
  await check('Short window with the menu open', [390, 480], upright, [header, menu])
  await clickMenu()
  await check('Narrow window', [360, 560], { top: 0, right: 0, bottom: 0, left: 0 }, [header])
  await clickMenu()
  await check(
    'Narrow window with the menu open',
    [360, 560],
    {
      top: 0,
      right: 0,
      bottom: 0,
      left: 0,
    },
    [header, menu],
  )
  const focusSkipLink = () => evaluate(`document.querySelector('a[href="#terminal"]').focus()`)
  await evaluate(`[...document.querySelectorAll('nav button')].at(-1).focus()`)
  await checkTabOrder('Shift+Tab from the open menu', 8)
  await focusSkipLink()
  await checkTabOrder('Tab from the skip link with the menu open')
  assert.ok(
    await evaluate(`document.querySelector('nav').hidden`),
    'The menu must close when the focus goes past it',
  )
  await evaluate(`document.querySelector('.xterm-helper-textarea').focus({ preventScroll: true })`)
  // 24rem: the shortest window that still pins the terminal.
  await check('Lowest pinned window', [360, 384], { top: 0, right: 0, bottom: 0, left: 0 }, [
    header,
  ])
  await check('Lowest pinned window under a status bar', [390, 384], upright, [header])
  await check('Phone with its keyboard open', [390, 480], { ...upright, bottom: 0 }, [
    header,
    lastLine,
  ])
  await check('Phone turned sideways', [844, 390], sideways, [header])
  await check('End of the page sideways', [844, 390], sideways, [lastLine], { scrollTop: 9999 })
  const underBars = { top: 28, right: 0, bottom: 24, left: 52 }
  await check('Sideways under a status bar', [914, 411], underBars, [header, title])
  await check('End of the page over a navigation bar', [914, 411], underBars, [lastLine], {
    scrollTop: 9999,
  })
  // After a turn the iPhone still reports the distances of the upright window.
  await check(
    'Turned with upright distances',
    [874, 402],
    { ...upright, right: 47, left: 47 },
    [title, header],
    {
      reported: upright,
    },
  )

  await check('Wide window', [1280, 720], { top: 0, right: 0, bottom: 0, left: 0 }, [header])
  await focusSkipLink()
  await checkTabOrder('Tab from the skip link in a wide window')
  await evaluate(`document.querySelector('nav').focus()`)
  await check('Narrow again', [360, 560], { top: 0, right: 0, bottom: 0, left: 0 }, [header])
  // The page may hear of the new width after its size already changed.
  await until(
    () => evaluate(`document.activeElement === document.querySelector('header button')`),
    'Focus on the menu button when the menu hides',
    30,
  )
  await check('Wide again', [844, 390], sideways, [header])
  await until(
    () => evaluate(`document.activeElement === document.querySelector('nav')`),
    'Focus on the menu when its button hides',
    30,
  )

  await send('Emulation.setSafeAreaInsetsOverride', { insets: {} })
  await send('Emulation.clearDeviceMetricsOverride')
  await evaluate('scrollTo(0, 0)')
  console.log('Header, menu and last terminal line stay clear of the system bars')
}

async function checkRecovery({ send, state, text, hasText, navigateToBlank }, link) {
  await state('link_unavailable')
  assert.ok(!(await text()).includes('Sessions display received events'))
  await navigateToBlank()
  await send('Page.navigate', { url: link })
  await state('link_unavailable')
  await hasText('Open the new full link printed by the daemon')
  console.log('Interrupted connection and obsolete launch link show recovery guidance')
}

async function checkSampleMode({ send, evaluate, hasText, state, navigateToBlank }) {
  await evaluate('sessionStorage.clear()')
  await navigateToBlank()
  await send('Page.navigate', { url: origin })
  await hasText('Sample data only')
  await state('disconnected')
  console.log('Browser without a launch link shows sample guidance')
}
