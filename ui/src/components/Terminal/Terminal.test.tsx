import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { Terminal as XTerm } from '@xterm/xterm'
import { createRef } from 'react'
import { describe, expect, it, vi } from 'vitest'
import { eventByteSource, staticByteSource, type ByteSource } from './byteSource'
import { createFakeCoreClient, encodeBase64 } from '../../api'
import { createTranslator, I18nContext } from '../../i18n'
import { Terminal, type TerminalHandle } from './Terminal'

function pushSource(): ByteSource & { push(text: string): void; readonly listeners: number } {
  const listeners = new Set<(bytes: Uint8Array) => void>()
  return {
    subscribe(onBytes) {
      listeners.add(onBytes)
      return () => listeners.delete(onBytes)
    },
    push(text) {
      const bytes = new TextEncoder().encode(text)
      for (const listener of listeners) listener(bytes)
    },
    get listeners() {
      return listeners.size
    },
  }
}

describe('Terminal', () => {
  it('renders replay and live session output bytes', async () => {
    const client = createFakeCoreClient()
    await client.connect()
    const output = (text: string, offset: number) => {
      const bytes = new TextEncoder().encode(text)
      client.emit({
        type: 'urn:ads:event:session.output:1',
        stream: 'session/session-a',
        data: {
          session_id: 'session-a',
          offset,
          length: bytes.length,
          payload: encodeBase64(bytes),
        },
      })
    }
    output('olá\r\n', 0)
    const ref = createRef<TerminalHandle>()
    render(
      <Terminal source={eventByteSource(client, 'session/session-a')} label="terminal" ref={ref} />,
    )
    output('live output', 6)
    await waitFor(() => {
      expect(ref.current?.readScreen()).toBe('olá\nlive output')
    })
  })
  it('writes the bytes delivered by the source, in order', async () => {
    const source = pushSource()
    const ref = createRef<TerminalHandle>()
    render(<Terminal source={source} label="terminal" ref={ref} />)

    source.push('first line\r\n')
    source.push('sec')
    source.push('ond line')

    await waitFor(() => {
      expect(ref.current?.readScreen()).toBe('first line\nsecond line')
    })
  })

  it('interprets escape sequences and multi-byte text instead of printing them raw', async () => {
    const ref = createRef<TerminalHandle>()
    const source = staticByteSource('\x1b[31mnúcleo\x1b[0m ok')
    render(<Terminal source={source} label="t" ref={ref} />)

    await waitFor(() => {
      expect(ref.current?.readScreen()).toBe('núcleo ok')
    })
  })

  it('exposes a labelled region', () => {
    render(<Terminal source={staticByteSource('')} label="Terminal da sessão A" />)

    expect(screen.getByRole('region', { name: 'Terminal da sessão A' })).toBeInTheDocument()
  })

  it('unsubscribes from the source when removed', () => {
    const source = pushSource()
    const { unmount } = render(<Terminal source={source} label="t" />)
    expect(source.listeners).toBe(1)

    unmount()

    expect(source.listeners).toBe(0)
  })

  it('replaces the content when the source changes', async () => {
    const ref = createRef<TerminalHandle>()
    const { rerender } = render(<Terminal source={staticByteSource('one')} label="t" ref={ref} />)
    await waitFor(() => {
      expect(ref.current?.readScreen()).toBe('one')
    })

    rerender(<Terminal source={staticByteSource('two')} label="t" ref={ref} />)

    await waitFor(() => {
      expect(ref.current?.readScreen()).toBe('two')
    })
  })
})

describe('terminal input and replay', () => {
  it.each([
    { key: 'м', code: 'KeyV', keyCode: 86, selection: false, bytes: [] },
    { key: 'м', code: '', keyCode: 86, selection: false, bytes: [] },
    { key: 'с', code: 'KeyC', keyCode: 0, selection: true, bytes: [] },
    { key: 'с', code: 'KeyC', keyCode: 67, selection: true, bytes: [] },
    { key: 'с', code: 'KeyC', keyCode: 67, selection: false, bytes: [3] },
    { key: 'j', code: 'KeyC', keyCode: 74, selection: true, bytes: [10] },
    { key: 'k', code: 'KeyV', keyCode: 75, selection: true, bytes: [11] },
  ])('handles Ctrl+$key with selection=$selection', ({ key, code, keyCode, selection, bytes }) => {
    const input = vi.fn<(bytes: Uint8Array) => void>()
    const { container } = render(
      <Terminal source={staticByteSource('')} label="t" onInput={input} />,
    )
    const textarea = container.querySelector('textarea')
    if (!textarea) throw new Error('missing terminal input')
    const hasSelection = vi.spyOn(XTerm.prototype, 'hasSelection').mockReturnValue(selection)
    try {
      expect(fireEvent.keyDown(textarea, { key, code, keyCode, ctrlKey: true })).toBe(
        bytes.length === 0,
      )
      expect(input.mock.calls.flatMap(([value]) => [...value])).toEqual(bytes)
    } finally {
      hasSelection.mockRestore()
    }
  })

  it.each([true, false])('leaves Ctrl+V to the browser when enabled (%s)', (browserClipboard) => {
    const input = vi.fn<(bytes: Uint8Array) => void>()
    const { container } = render(
      <Terminal
        source={staticByteSource('')}
        label="t"
        onInput={input}
        browserClipboard={browserClipboard}
      />,
    )
    const textarea = container.querySelector('textarea')
    if (!textarea) throw new Error('missing terminal input')
    const allowsDefault = fireEvent.keyDown(textarea, { key: 'v', keyCode: 86, ctrlKey: true })
    expect(allowsDefault).toBe(browserClipboard)
    expect(input.mock.calls.map(([bytes]) => [...bytes])).toEqual(browserClipboard ? [] : [[0x16]])
  })

  it('keeps the terminal read only without an input callback', () => {
    const { container } = render(<Terminal source={staticByteSource('')} label="t" />)
    expect(container.querySelector('textarea')).toHaveAttribute('readonly')
  })
  it('sends pasted unicode and keyboard control bytes', () => {
    const input = vi.fn<(bytes: Uint8Array) => void>()
    const { container } = render(
      <Terminal source={staticByteSource('')} label="t" onInput={input} />,
    )
    const textarea = container.querySelector('textarea')
    if (!textarea) throw new Error('missing terminal input')
    expect(textarea).not.toHaveAttribute('readonly')
    fireEvent.paste(textarea, { clipboardData: { getData: () => 'olá😀' } })
    fireEvent.keyDown(textarea, { key: 'c', keyCode: 67, ctrlKey: true })
    expect(input.mock.calls.map(([bytes]) => [...bytes])).toEqual([
      [...new TextEncoder().encode('olá😀')],
      [3],
    ])
  })
  it('drops historical query replies and permits live queries and typing afterwards', async () => {
    let push: (bytes: Uint8Array, replay?: boolean) => void = () => undefined
    const source: ByteSource = {
      subscribe(callback) {
        push = callback
        return () => undefined
      },
    }
    const input = vi.fn<(bytes: Uint8Array) => void>()
    const ref = createRef<TerminalHandle>()
    const { container } = render(<Terminal ref={ref} source={source} label="t" onInput={input} />)
    act(() => {
      push(new TextEncoder().encode('history\x1b[6n\x1b[c'), true)
    })
    await waitFor(() => {
      expect(ref.current?.readScreen()).toBe('history')
    })
    expect(input).not.toHaveBeenCalled()
    act(() => {
      push(new TextEncoder().encode('live\x1b[6n'), false)
    })
    await waitFor(() => {
      expect(input).toHaveBeenCalledOnce()
    })
    const textarea = container.querySelector('textarea')
    if (!textarea) throw new Error('missing terminal input')
    fireEvent.paste(textarea, {
      clipboardData: { getData: () => 'hello' },
    })
    expect(new TextDecoder().decode(input.mock.calls.at(-1)?.[0])).toBe('hello')
  })
})

describe('leaving the terminal with the keyboard', () => {
  function renderTerminal(leaveKey?: string) {
    const input = vi.fn<(bytes: Uint8Array) => void>()
    const onLeave = vi.fn()
    const { container } = render(
      <I18nContext value={createTranslator('en')}>
        <Terminal
          source={staticByteSource('')}
          label="t"
          onInput={input}
          onLeave={onLeave}
          {...(leaveKey === undefined ? {} : { leaveKey })}
        />
      </I18nContext>,
    )
    const textarea = container.querySelector('textarea')
    if (!textarea) throw new Error('missing terminal input')
    return { input, onLeave, textarea }
  }

  it.each([
    { key: 'X', code: 'KeyX', keyCode: 88 },
    { key: 'x', code: 'KeyX', keyCode: 88 },
    { key: 'Ч', code: 'KeyX', keyCode: 88 },
  ])('leaves with Ctrl+Shift+$key and sends no bytes', (event) => {
    const { input, onLeave, textarea } = renderTerminal()
    expect(fireEvent.keyDown(textarea, { ...event, ctrlKey: true, shiftKey: true })).toBe(false)
    expect(onLeave).toHaveBeenCalledOnce()
    expect(input).not.toHaveBeenCalled()
  })

  it('still sends Tab, Shift+Tab and Ctrl+X to the program', () => {
    const { input, onLeave, textarea } = renderTerminal()
    fireEvent.keyDown(textarea, { key: 'Tab', keyCode: 9 })
    fireEvent.keyDown(textarea, { key: 'Tab', keyCode: 9, shiftKey: true })
    fireEvent.keyDown(textarea, { key: 'x', keyCode: 88, ctrlKey: true })
    expect(onLeave).not.toHaveBeenCalled()
    expect(input.mock.calls.flatMap(([bytes]) => [...bytes])).toEqual([9, 27, 91, 90, 24])
  })

  it.each(['', 'x', 'Shift+x', 'Hyper+X', 'Ctrl+'])(
    'keeps the default key when "%s" cannot be used',
    (leaveKey) => {
      const { onLeave, textarea } = renderTerminal(leaveKey)
      expect(screen.getByText('Press Ctrl+Shift+X to leave the terminal.')).toBeInTheDocument()
      fireEvent.keyDown(textarea, { key: 'X', keyCode: 88, ctrlKey: true, shiftKey: true })
      expect(onLeave).toHaveBeenCalledOnce()
    },
  )

  it('describes the terminal input with the hint', () => {
    const { textarea } = renderTerminal('ctrl+alt+q')
    expect(textarea).toHaveAccessibleDescription('Press Ctrl+Alt+Q to leave the terminal.')
  })
})

describe('terminal readability', () => {
  function captureTerminals() {
    const open = vi.spyOn(XTerm.prototype, 'open')
    return {
      options: () => (open.mock.contexts.at(-1) as XTerm).options,
      restore: () => {
        open.mockRestore()
      },
    }
  }

  it.each([
    [undefined, 4.5],
    [7, 7],
  ])('sets the minimum contrast ratio (%s)', (value, expected) => {
    const terminals = captureTerminals()
    try {
      render(
        <Terminal
          source={staticByteSource('')}
          label="t"
          {...(value === undefined ? {} : { minimumContrastRatio: value })}
        />,
      )
      expect(terminals.options().minimumContrastRatio).toBe(expected)
    } finally {
      terminals.restore()
    }
  })

  it.each([
    ['en', 'Screen reader mode'],
    ['pt-BR', 'Modo leitor de tela'],
  ] as const)('remembers the screen reader switch in %s', async (locale, name) => {
    const terminals = captureTerminals()
    const ref = createRef<TerminalHandle>()
    const view = (
      <I18nContext value={createTranslator(locale)}>
        <Terminal source={staticByteSource('kept')} label="t" ref={ref} />
      </I18nContext>
    )
    try {
      const { unmount } = render(view)
      expect(screen.getByRole('switch', { name })).not.toBeChecked()
      expect(terminals.options().screenReaderMode).toBe(false)
      await waitFor(() => {
        expect(ref.current?.readScreen()).toBe('kept')
      })
      fireEvent.click(screen.getByRole('switch', { name }))
      expect(terminals.options().screenReaderMode).toBe(true)
      expect(ref.current?.readScreen()).toBe('kept')
      unmount()
      render(view)
      expect(screen.getByRole('switch', { name })).toBeChecked()
      expect(terminals.options().screenReaderMode).toBe(true)
      fireEvent.click(screen.getByRole('switch', { name }))
      expect(terminals.options().screenReaderMode).toBe(false)
    } finally {
      terminals.restore()
    }
  })
})
