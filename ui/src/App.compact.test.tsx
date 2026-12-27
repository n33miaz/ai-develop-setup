import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import { createFakeCoreClient } from './api'
import { App } from './App'
import { createTranslator, I18nContext } from './i18n'

it('uses a collapsible navigation at a phone width and gives focus back to the terminal', async () => {
  const phoneWidth = 375
  const matchMedia = window.matchMedia.bind(window)
  const media = vi.spyOn(window, 'matchMedia').mockImplementation((query) =>
    Object.assign(matchMedia(query), {
      matches: query === '(width < 48rem)' && phoneWidth < 48 * 16,
    }),
  )
  try {
    const user = userEvent.setup()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={createFakeCoreClient()} />
      </I18nContext>,
    )
    const menu = screen.getByRole('button', { name: 'Menu' })
    expect(screen.queryByRole('navigation')).not.toBeInTheDocument()
    expect(screen.getByRole('main')).toBeVisible()
    await user.click(menu)
    expect(menu).toHaveAttribute('aria-expanded', 'true')
    expect(screen.getByRole('navigation')).toBeVisible()
    await user.click(screen.getByRole('button', { name: /Sample session B/ }))
    expect(screen.queryByRole('navigation')).not.toBeInTheDocument()
    expect(screen.getByRole('main')).toHaveFocus()
  } finally {
    media.mockRestore()
  }
})

it.each([
  ['pt-BR', 'Núcleo: desconectado', 'Abrir claude', 'Abrir codex'],
  ['en', 'Core: disconnected', 'Open claude', 'Open codex'],
] as const)(
  'names the compact connection and session controls in %s',
  async (locale, status, claude, codex) => {
    const matchMedia = window.matchMedia.bind(window)
    const media = vi
      .spyOn(window, 'matchMedia')
      .mockImplementation((query) =>
        Object.assign(matchMedia(query), { matches: query === '(width < 48rem)' }),
      )
    try {
      const client = createFakeCoreClient({
        harnesses: ['claude', 'codex'],
        workdir_aliases: ['default'],
      })
      const { rerender } = render(
        <I18nContext value={createTranslator(locale)}>
          <App client={client} />
        </I18nContext>,
      )
      expect(screen.getByRole('status', { name: status })).toBeInTheDocument()

      rerender(
        <I18nContext value={createTranslator(locale)}>
          <App client={client} live />
        </I18nContext>,
      )
      expect(await screen.findByRole('button', { name: claude })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: codex })).toBeInTheDocument()
    } finally {
      media.mockRestore()
    }
  },
)

it('closes the menu with Escape and gives focus back to its button', async () => {
  const matchMedia = window.matchMedia.bind(window)
  const media = vi
    .spyOn(window, 'matchMedia')
    .mockImplementation((query) =>
      Object.assign(matchMedia(query), { matches: query === '(width < 48rem)' }),
    )
  try {
    const user = userEvent.setup()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={createFakeCoreClient()} />
      </I18nContext>,
    )
    const menu = screen.getByRole('button', { name: 'Menu' })
    const theme = screen.getByRole('button', { name: /^Theme/ })
    theme.focus()
    await user.keyboard('{Escape}')
    expect(theme).toHaveFocus()

    await user.click(menu)
    screen.getByRole('button', { name: /Sample session B/ }).focus()
    await user.keyboard('{Escape}')
    expect(screen.queryByRole('navigation')).not.toBeInTheDocument()
    expect(menu).toHaveAttribute('aria-expanded', 'false')
    expect(menu).toHaveFocus()

    await user.click(menu)
    theme.focus()
    await user.keyboard('{Escape}')
    expect(screen.queryByRole('navigation')).not.toBeInTheDocument()
    expect(theme).toHaveFocus()
  } finally {
    media.mockRestore()
  }
})

it('leaves Escape to a focused terminal in screen reader mode', async () => {
  const matchMedia = window.matchMedia.bind(window)
  const media = vi
    .spyOn(window, 'matchMedia')
    .mockImplementation((query) =>
      Object.assign(matchMedia(query), { matches: query === '(width < 48rem)' }),
    )
  try {
    const user = userEvent.setup()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={createFakeCoreClient()} />
      </I18nContext>,
    )
    await user.click(screen.getByRole('switch', { name: 'Screen reader mode' }))
    const menu = screen.getByRole('button', { name: 'Menu' })
    await user.click(menu)
    const terminal = document.querySelector<HTMLTextAreaElement>('.xterm-helper-textarea')
    if (!terminal) throw new Error('missing terminal input')
    act(() => {
      terminal.focus()
    })
    fireEvent.keyDown(terminal, { key: 'Escape', keyCode: 27 })
    expect(menu).toHaveAttribute('aria-expanded', 'false')
    expect(terminal).toHaveFocus()
  } finally {
    media.mockRestore()
    localStorage.clear()
  }
})

it('closes the menu when the focus moves to the terminal area', async () => {
  const matchMedia = window.matchMedia.bind(window)
  const media = vi
    .spyOn(window, 'matchMedia')
    .mockImplementation((query) =>
      Object.assign(matchMedia(query), { matches: query === '(width < 48rem)' }),
    )
  try {
    const user = userEvent.setup()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={createFakeCoreClient()} />
      </I18nContext>,
    )
    await user.click(screen.getByRole('button', { name: 'Menu' }))
    within(screen.getByRole('navigation')).getAllByRole('button').at(-1)?.focus()
    await user.tab()
    expect(screen.getByRole('switch', { name: 'Screen reader mode' })).toHaveFocus()
    expect(screen.queryByRole('navigation')).not.toBeInTheDocument()
  } finally {
    media.mockRestore()
  }
})

it.each([
  ['keeps the focus outside the menu in place', /^Theme/, /^Theme/],
  ['moves the focus from the hidden menu to its button', /Sample session B/, 'Menu'],
])('%s after a turn to a wide window and back', async (_, focused, expected) => {
  let compact = true
  const listeners = new Set<() => void>()
  const matchMedia = window.matchMedia.bind(window)
  const media = vi.spyOn(window, 'matchMedia').mockImplementation((query) =>
    query === '(width < 48rem)'
      ? Object.assign(matchMedia(query), {
          matches: compact,
          addEventListener: (_: string, listener: () => void) => listeners.add(listener),
          removeEventListener: (_: string, listener: () => void) => listeners.delete(listener),
        })
      : matchMedia(query),
  )
  const turn = (value: boolean) => {
    act(() => {
      compact = value
      for (const listener of listeners) listener()
    })
  }
  try {
    const user = userEvent.setup()
    render(
      <I18nContext value={createTranslator('en')}>
        <App client={createFakeCoreClient()} />
      </I18nContext>,
    )
    const menu = screen.getByRole('button', { name: 'Menu' })
    await user.click(menu)
    turn(false)
    expect(screen.getByRole('navigation')).toBeVisible()
    screen.getByRole('button', { name: focused }).focus()
    turn(true)
    expect(menu).toHaveAttribute('aria-expanded', 'false')
    expect(screen.queryByRole('navigation')).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: expected })).toHaveFocus()
  } finally {
    media.mockRestore()
  }
})
