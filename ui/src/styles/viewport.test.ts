import { expect, it } from 'vitest'
import page from '../../index.html?raw'

const viewport = (
  new DOMParser()
    .parseFromString(page, 'text/html')
    .querySelector('meta[name="viewport"]')
    ?.getAttribute('content') ?? ''
)
  .split(',')
  .map((part) => part.trim())

it('draws the page to the edge of the glass and lets the keyboard shrink it', () => {
  expect(viewport).toEqual(
    expect.arrayContaining([
      'width=device-width',
      'initial-scale=1',
      'viewport-fit=cover',
      'interactive-widget=resizes-content',
    ]),
  )
})

it('does not limit the zoom', () => {
  expect(viewport.join()).not.toMatch(/user-scalable|maximum-scale|minimum-scale/)
})
