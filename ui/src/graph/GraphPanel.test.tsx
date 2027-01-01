import { fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { createTranslator, I18nContext } from '../i18n'
import schema from '../../../contracts/schemas/record.graph.v1.schema.json'
import { GraphPanel } from './GraphPanel'

const [example] = schema.examples
if (!example) throw new Error('the contract has no example')

function choose(content: string) {
  fireEvent.change(screen.getByLabelText('graph.json file'), {
    target: { files: [new File([content], 'graph.json', { type: 'application/json' })] },
  })
}

function setup(maxFileMb?: number) {
  render(
    <I18nContext value={createTranslator('en')}>
      <GraphPanel {...(maxFileMb === undefined ? {} : { maxFileMb })} />
    </I18nContext>,
  )
}

/** Runs queued animation frames by hand. */
function stubFrames() {
  const queue = new Map<number, FrameRequestCallback>()
  let next = 0
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    queue.set(++next, callback)
    return next
  })
  vi.stubGlobal('cancelAnimationFrame', (handle: number) => queue.delete(handle))
  return {
    queue,
    run(limit: number) {
      for (let i = 0; i < limit; i++) {
        const [entry] = queue
        if (!entry) return
        queue.delete(entry[0])
        entry[1](0)
      }
    },
  }
}

function stubCanvas() {
  const context = {
    setTransform: vi.fn(),
    clearRect: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    arc: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
  }
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as never)
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(400)
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(300)
  return context
}

// The part loaded on demand has already arrived, so its first import cannot outlast a query.
beforeAll(async () => {
  await import('./view')
})

afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('GraphPanel', () => {
  it('loads an exported document and draws it until the layout settles', async () => {
    const frames = stubFrames()
    const context = stubCanvas()
    setup()
    choose(JSON.stringify(example))

    const summary = `Nodes: ${String(example.nodes.length)}. Links: ${String(example.edges.length)}.`
    expect(await screen.findByRole('img', { name: summary })).toBeInTheDocument()
    expect(screen.getByText(/graph is partial/)).toBeInTheDocument()

    frames.run(1)
    expect(context.arc).toHaveBeenCalledTimes(example.nodes.length)
    expect(context.lineTo).toHaveBeenCalledTimes(example.edges.length)

    frames.run(5000)
    expect(frames.queue.size).toBe(0)
  })

  it('highlights the hovered node and its neighbors until the pointer leaves', async () => {
    const frames = stubFrames()
    const context = { ...stubCanvas(), globalAlpha: 1 }
    const alphas: number[] = []
    context.fill.mockImplementation(() => alphas.push(context.globalAlpha))
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as never)
    setup()
    const node = (id: string) => ({ id, kind: 'task' })
    choose(
      JSON.stringify({
        ...example,
        nodes: [node('a'), node('b'), node('c')],
        edges: [{ from: 0, to: 1, kind: 'link' }],
      }),
    )
    const canvas = await screen.findByRole('img')
    frames.run(5000)
    const [x, y] = context.arc.mock.calls.at(-3) as [number, number]

    alphas.length = 0
    fireEvent.pointerMove(canvas, { clientX: x, clientY: y })
    expect(alphas).toEqual([1, 1, 0.2])

    alphas.length = 0
    fireEvent.pointerMove(canvas, { clientX: x + 1, clientY: y })
    expect(alphas).toEqual([])

    fireEvent.pointerLeave(canvas)
    expect(alphas).toEqual([1, 1, 1])
  })

  it.each([
    ['text that is not JSON', 'nope'],
    ['a document outside the contract', JSON.stringify({ ...example, version: 2 })],
    [
      'an edge to a missing node',
      JSON.stringify({ ...example, edges: [{ from: 0, to: 999, kind: 'link' }] }),
    ],
  ])('refuses %s', async (_, content) => {
    setup()
    choose(content)

    expect(await screen.findByRole('alert')).toHaveTextContent('not a valid graph document')
    expect(screen.queryByRole('img')).not.toBeInTheDocument()
  })

  it('refuses a file over the size limit without reading it', () => {
    setup(0.000001)
    choose(JSON.stringify(example))

    expect(screen.getByRole('alert')).toHaveTextContent('over the 0.000001 MB limit')
  })

  it('says when the graph is empty and draws nothing', async () => {
    setup()
    choose(JSON.stringify({ ...example, nodes: [], edges: [] }))

    expect(await screen.findByText('The graph has no nodes.')).toBeInTheDocument()
    expect(screen.queryByRole('img')).not.toBeInTheDocument()
  })
})
