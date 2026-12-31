import { render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import type { RecordGraphV1 } from '../api/contracts'
import { createTranslator, I18nContext, type Locale } from '../i18n'
import { LinkPanel, type LinkPanelLabels } from './LinkPanel'

const labels: LinkPanelLabels = {
  incoming: 'Incoming',
  outgoing: 'Outgoing',
  empty: 'None',
  edgeKinds: {
    contains: 'Contains',
    link: 'Link',
    path: 'Path',
    name: 'Name',
    mentions: 'Mentions',
    github: 'GitHub',
    task: 'Task',
  },
}

const doc: RecordGraphV1 = {
  version: 1,
  nodes: [
    { kind: 'folder', id: 'docs', source_path: 'docs' },
    { kind: 'file', id: 'docs/a.md', source_path: 'docs/a.md' },
    { kind: 'file', id: 'docs/b.md', source_path: 'docs/b.md' },
    { kind: 'task', id: 'task-7' },
  ],
  edges: [
    { from: 1, to: 3, kind: 'task' },
    { from: 0, to: 1, kind: 'contains' },
    { from: 1, to: 2, kind: 'link' },
    { from: 2, to: 1, kind: 'mentions' },
  ],
  omitted: {
    invalid_entries: 0,
    duplicate_entries: 0,
    hidden_entries: 0,
    entries_over_node_limit: 0,
    references_over_entry_limit: 0,
    unresolved_references: 0,
    references_over_node_limit: 0,
    edges_over_limit: 0,
  },
}

function show(selected: number | null, onSelect = vi.fn()) {
  return render(<LinkPanel doc={doc} selected={selected} onSelect={onSelect} labels={labels} />)
}

function section(name: string) {
  return within(screen.getByRole('region', { name }))
}

function names(name: string) {
  return section(name)
    .queryAllByRole('button')
    .map((button) => button.textContent)
}

it('lists incoming and outgoing links under their edge kind', () => {
  show(1)

  expect(screen.getByRole('complementary', { name: 'docs/a.md' })).toBeInTheDocument()
  const incoming = section('Incoming')
  expect(
    within(incoming.getByRole('list', { name: 'Contains' })).getByRole('button'),
  ).toHaveTextContent('docs')
  expect(
    within(incoming.getByRole('list', { name: 'Mentions' })).getByRole('button'),
  ).toHaveTextContent('docs/b.md')
  const outgoing = section('Outgoing')
  expect(
    within(outgoing.getByRole('list', { name: 'Link' })).getByRole('button'),
  ).toHaveTextContent('docs/b.md')
  expect(
    within(outgoing.getByRole('list', { name: 'Task' })).getByRole('button'),
  ).toHaveTextContent('task-7')
})

it('orders groups by the label table rather than by edge order', () => {
  show(1)

  expect(names('Outgoing')).toEqual(['docs/b.md', 'task-7'])
})

it('reports the index of the node chosen from either direction', async () => {
  const onSelect = vi.fn()
  show(1, onSelect)

  await userEvent.click(section('Incoming').getByRole('button', { name: 'docs' }))
  await userEvent.click(section('Outgoing').getByRole('button', { name: 'task-7' }))

  expect(onSelect.mock.calls).toEqual([[0], [3]])
})

it('says when a direction has no links', () => {
  show(0)

  expect(section('Incoming').getByText('None')).toBeInTheDocument()
  expect(names('Outgoing')).toEqual(['docs/a.md'])
})

it.each([null, -1, 4, 1.5])('renders nothing for the selection %s', (selected) => {
  const { container } = show(selected)

  expect(container).toBeEmptyDOMElement()
})

function showOpen(selected: number, locale: Locale, onOpen?: (path: string) => void) {
  return render(
    <I18nContext value={createTranslator(locale)}>
      <LinkPanel
        doc={doc}
        selected={selected}
        onSelect={vi.fn()}
        {...(onOpen ? { onOpen } : {})}
        labels={labels}
      />
    </I18nContext>,
  )
}

it.each([
  ['en', 'Open'],
  ['pt-BR', 'Abrir'],
] as const)('opens the source path of the selected node (%s)', async (locale, name) => {
  const onOpen = vi.fn()
  showOpen(1, locale, onOpen)

  await userEvent.click(screen.getByRole('button', { name }))

  expect(onOpen.mock.calls).toEqual([['docs/a.md']])
})

it('offers no open action without a callback', () => {
  showOpen(1, 'en')

  expect(screen.queryByRole('button', { name: 'Open' })).not.toBeInTheDocument()
})

it('offers no open action for a node without a source path', () => {
  showOpen(3, 'en', vi.fn())

  expect(screen.queryByRole('button', { name: 'Open' })).not.toBeInTheDocument()
})
