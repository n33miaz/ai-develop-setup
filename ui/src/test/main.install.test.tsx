import { act, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'

it('offers the installation in the remote access panel of the opened page', async () => {
  document.body.innerHTML = '<div id="root"></div>'
  await act(() => import('../main'))
  const event = Object.assign(new Event('beforeinstallprompt', { cancelable: true }), {
    prompt: vi.fn(() => Promise.resolve()),
  })
  act(() => {
    window.dispatchEvent(event)
  })

  await userEvent.click(await screen.findByText('Remote access', { selector: 'summary' }))
  await userEvent.click(screen.getByRole('button', { name: 'Install app' }))

  expect(event.prompt).toHaveBeenCalledOnce()
  expect(screen.queryByRole('button', { name: 'Install app' })).toBeNull()
})
