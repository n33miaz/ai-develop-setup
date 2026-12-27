import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { createFakeCoreClient, type CommandResponseV2 } from '../api'
import { App } from '../App'
import { createTranslator, I18nContext } from '../i18n'
import { spyOnSend } from '../test/send'
import { CATALOG, created, deferred, exited } from './helpers'

describe('typing stays in the chosen terminal', () => {
  const region = (name: string) =>
    screen.getByRole('region', { name: `Terminal of session ${name}` })

  const input = () => {
    const textarea = document.querySelector<HTMLTextAreaElement>('.xterm-helper-textarea')
    if (!textarea) throw new Error('missing terminal input')
    return textarea
  }

  const main = () => screen.getByRole('main')

  async function renderTwo(props: Partial<Parameters<typeof App>[0]> = {}) {
    const client = createFakeCoreClient(CATALOG)
    const send = spyOnSend(client)
    render(
      <I18nContext value={createTranslator('en')}>
        <App
          client={client}
          live
          sessionStreams={['session/session-a', 'session/session-b']}
          {...props}
        />
      </I18nContext>,
    )
    const open = await screen.findByRole('button', { name: 'Open claude' })
    act(() => {
      created(client, 'session-a', 'Session A')
      created(client, 'session-b', 'Session B')
    })
    const writes = () =>
      send.mock.calls.map(([command]) => command).filter((c) => c.method === 'session.write')
    return { client, send, open, writes }
  }

  function choose(name: RegExp) {
    fireEvent.click(screen.getByRole('button', { name }))
  }

  function typeKeys() {
    const target = document.activeElement ?? document.body
    fireEvent.keyDown(target, { key: 'Enter', keyCode: 13 })
    fireEvent.keyDown(target, { key: 'c', keyCode: 67, ctrlKey: true })
  }

  it('does not focus a session nobody chose', async () => {
    await renderTwo()
    expect(region('Session A')).toBeInTheDocument()
    expect(input()).not.toHaveFocus()
  })

  it('focuses the terminal of a session chosen while it was only the fallback', async () => {
    await renderTwo()
    choose(/Session A/)
    expect(input()).toHaveFocus()
  })

  it('moves the focus to the main area and sends nothing when the chosen session ends', async () => {
    const { client, writes } = await renderTwo()
    choose(/Session B/)
    expect(input()).toHaveFocus()
    act(() => {
      client.emit({
        type: 'urn:ads:event:session.output:1',
        stream: 'session/session-b',
        // Asks the terminal to report focus changes as input.
        data: { session_id: 'session-b', offset: 0, length: 8, payload: btoa('\x1b[?1004h') },
      })
    })
    // The terminal confirms the mode by reporting that it has the focus now.
    await waitFor(() => {
      expect(writes()).toHaveLength(1)
    })
    act(() => {
      exited(client, 'session-b')
      typeKeys()
    })
    expect(region('Session A')).toBeInTheDocument()
    expect(main()).toHaveFocus()
    expect(screen.getByRole('status', { name: 'Session state' })).toHaveTextContent(
      'Session B: session ended.',
    )
    typeKeys()
    await act(() => Promise.resolve())
    expect(writes()).toHaveLength(1)
  })

  it('drops the end notice once a session is chosen', async () => {
    const { client } = await renderTwo()
    choose(/Session B/)
    act(() => {
      exited(client, 'session-b')
    })
    choose(/Session A/)
    expect(input()).toHaveFocus()
    expect(screen.getByRole('status', { name: 'Session state' })).toBeEmptyDOMElement()
  })

  it('treats typing in the fallback terminal as choosing it', async () => {
    const { client } = await renderTwo()
    act(() => {
      input().focus()
    })
    act(() => {
      exited(client, 'session-a')
    })
    expect(region('Session B')).toBeInTheDocument()
    expect(main()).toHaveFocus()
  })

  it('leaves the focus alone when it is outside the session that ended', async () => {
    const { client, open } = await renderTwo()
    choose(/Session B/)
    open.focus()
    act(() => {
      exited(client, 'session-b')
    })
    expect(open).toHaveFocus()
  })

  async function openPending() {
    const view = await renderTwo()
    choose(/Session B/)
    const answer = deferred<CommandResponseV2>()
    view.send.mockReturnValueOnce(answer.promise)
    act(() => {
      view.open.focus()
    })
    fireEvent.click(view.open)
    const command = view.send.mock.calls.at(-1)?.[0]
    const id = command?.params.session_id as string
    const settle = (response: Partial<CommandResponseV2>) =>
      act(async () => {
        answer.resolve({ jsonrpc: '2.0', id: command?.id, ...response } as CommandResponseV2)
        await answer.promise
      })
    return { ...view, id, settle }
  }

  it('keeps the previous choice while a session opens, then focuses the new one', async () => {
    const { client, id, settle } = await openPending()
    expect(region('Session B')).toBeInTheDocument()
    expect(input()).not.toHaveFocus()
    await settle({ result: { accepted: true, replayed: false } })
    expect(region('Session B')).toBeInTheDocument()
    act(() => {
      created(client, id, 'Session C')
    })
    expect(region('Session C')).toBeInTheDocument()
    expect(input()).toHaveFocus()
  })

  it('keeps the previous choice when the open is refused', async () => {
    const { settle } = await openPending()
    await settle({ error: { code: -1, message: 'refused' } })
    expect(region('Session B')).toBeInTheDocument()
  })

  it('does not take over a terminal the user went back to while a session opened', async () => {
    const { client, id, settle } = await openPending()
    act(() => {
      input().focus()
    })
    const typing = input()
    await settle({ result: { accepted: true, replayed: false } })
    act(() => {
      created(client, id, 'Session C')
    })
    expect(region('Session B')).toBeInTheDocument()
    expect(typing).toHaveFocus()
    expect(screen.getByRole('button', { name: /Session C/ })).toBeInTheDocument()
  })

  it.each([
    [undefined, { key: 'X', keyCode: 88, ctrlKey: true, shiftKey: true }],
    ['Alt+F6', { key: 'F6', keyCode: 117, altKey: true }],
  ])('leaves the terminal for the main area with the key %s', async (leaveKey, event) => {
    const { writes } = await renderTwo(leaveKey === undefined ? {} : { leaveKey })
    choose(/Session B/)
    expect(fireEvent.keyDown(input(), event)).toBe(false)
    expect(main()).toHaveFocus()
    await act(() => Promise.resolve())
    expect(writes()).toEqual([])
  })
})
