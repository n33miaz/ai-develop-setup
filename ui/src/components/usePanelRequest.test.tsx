import { createEvent, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { expect, it, vi } from 'vitest'
import { CommandRefusal } from '../api/queueApprovals'
import { ignoreHeldPress, usePanelRequest } from './usePanelRequest'

type Run = ReturnType<typeof usePanelRequest>['run']

function PressTarget({ asButton }: { asButton: boolean }) {
  return asButton ? (
    <button onKeyDown={ignoreHeldPress}>Press</button>
  ) : (
    <input onKeyDown={ignoreHeldPress} />
  )
}

function keyDown(target: HTMLElement, key: string, repeat: boolean) {
  const event = createEvent.keyDown(target, { key, repeat })
  fireEvent(target, event)
  return event.defaultPrevented
}

function deferred() {
  let resolve!: () => void
  const promise = new Promise<undefined>((yes) => {
    resolve = () => {
      yes(undefined)
    }
  })
  return { promise, resolve }
}

function RequestHarness({
  action,
  load,
  explain = () => undefined,
  after = 'kept',
}: {
  action?: Run extends (action: infer A, ...rest: never[]) => unknown ? A : never
  load: () => Promise<void>
  explain?: Parameters<Run>[2]
  after?: 'kept' | 'missing' | 'disabled'
}) {
  const { busy, message, content, refresh, run } = usePanelRequest()
  const [child, setChild] = useState<'kept' | 'missing' | 'disabled'>('kept')
  // The answer changes the panel in the same update that ends the request.
  const answer = () =>
    load().then(() => {
      setChild(after)
    })
  return (
    <section>
      <button ref={refresh}>Refresh</button>
      <div ref={content}>
        {child !== 'missing' && <button disabled={child === 'disabled'}>Focused</button>}
        <button disabled={busy} onClick={() => void run(action, answer, explain)}>
          Run
        </button>
      </div>
      <output>{String(busy)}</output>
      <output>{message ?? 'cleared'}</output>
    </section>
  )
}

const loaded = () => Promise.resolve()
const failing = (error: Error) => () => Promise.reject(error)

it('ignores repeated Enter and button Space while allowing fresh presses and repeated typing Space', () => {
  render(
    <>
      <PressTarget asButton />
      <PressTarget asButton={false} />
    </>,
  )
  const button = screen.getByRole('button', { name: 'Press' })
  const input = screen.getByRole('textbox')
  for (const target of [button, input]) {
    expect(keyDown(target, 'Enter', true)).toBe(true)
  }
  expect(keyDown(button, ' ', true)).toBe(true)
  expect(keyDown(input, ' ', true)).toBe(false)
  for (const [target, key] of [
    [button, 'Enter'],
    [button, ' '],
    [input, 'Enter'],
  ] as const) {
    expect(keyDown(target, key, false)).toBe(false)
  }
})

it('runs action then load, marks success, and ignores re-entrant requests while busy', async () => {
  const gate = deferred()
  const order: string[] = []
  const action = vi.fn(() => {
    order.push('action')
    return gate.promise
  })
  const load = vi.fn(() => {
    order.push('load')
    return Promise.resolve()
  })
  render(<RequestHarness action={action} load={load} />)
  fireEvent.click(screen.getByRole('button', { name: 'Run' }))
  expect(screen.getByText('true')).toBeInTheDocument()
  expect(action).toHaveBeenCalledTimes(1)
  fireEvent.click(screen.getByRole('button', { name: 'Run' }))
  expect(action).toHaveBeenCalledTimes(1)
  gate.resolve()
  expect(await screen.findByText('controls.saved')).toBeInTheDocument()
  expect(order).toEqual(['action', 'load'])
  expect(load).toHaveBeenCalledTimes(1)
  expect(screen.getByText('false')).toBeInTheDocument()
})

it('loads without marking saved when action is undefined', async () => {
  const load = vi.fn(loaded)
  render(<RequestHarness load={load} />)
  fireEvent.click(screen.getByRole('button', { name: 'Run' }))
  expect(await screen.findByText('false')).toBeInTheDocument()
  expect(screen.getByText('cleared')).toBeInTheDocument()
  expect(load).toHaveBeenCalledOnce()
})

it.each([
  { error: new CommandRefusal(42), code: 42, fallback: 'controls.refused' },
  { error: new Error('failure'), code: 0, fallback: 'controls.failed' },
])(
  'passes code $code to explain and falls back to $fallback',
  async ({ error, code, fallback }) => {
    const explain = vi.fn(() => undefined)
    render(<RequestHarness action={failing(error)} load={loaded} explain={explain} />)
    fireEvent.click(screen.getByRole('button', { name: 'Run' }))
    expect(await screen.findByText(fallback)).toBeInTheDocument()
    expect(explain).toHaveBeenCalledWith(code, false)
  },
)

it('keeps the message cleared when explain returns null', async () => {
  const explain = vi.fn(() => null)
  render(<RequestHarness action={failing(new Error('failure'))} load={loaded} explain={explain} />)
  fireEvent.click(screen.getByRole('button', { name: 'Run' }))
  expect(await screen.findByText('false')).toBeInTheDocument()
  expect(screen.getByText('cleared')).toBeInTheDocument()
  expect(explain).toHaveBeenCalledWith(0, false)
})

it.each(['missing', 'disabled'] as const)(
  'returns focus to refresh when the answer leaves the focused control %s',
  async (after) => {
    render(<RequestHarness action={loaded} load={loaded} after={after} />)
    screen.getByRole('button', { name: 'Focused' }).focus()
    fireEvent.click(screen.getByRole('button', { name: 'Run' }))
    expect(await screen.findByText('controls.saved')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Refresh' })).toHaveFocus()
  },
)

it('moves focus to refresh when the pressed button is disabled by the request', () => {
  render(<RequestHarness load={() => deferred().promise} />)
  const run = screen.getByRole('button', { name: 'Run' })
  run.focus()
  fireEvent.click(run)
  expect(screen.getByRole('button', { name: 'Refresh' })).toHaveFocus()
})
