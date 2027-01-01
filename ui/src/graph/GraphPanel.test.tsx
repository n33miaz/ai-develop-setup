import { fireEvent, render, screen, waitFor } from '@testing-library/react'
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

/** The canvas can be on the page before its effect listens and asks for the first frame. */
async function openedCanvas(frames: ReturnType<typeof stubFrames>, name?: string) {
  const canvas = await screen.findByRole('img', name === undefined ? {} : { name })
  await waitFor(() => {
    expect(frames.queue.size).toBe(1)
  })
  return canvas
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
    expect(await openedCanvas(frames, summary)).toBeInTheDocument()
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
    const canvas = await openedCanvas(frames)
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

  describe('zoom and pan', () => {
    async function settled(count = 40, width = 400) {
      const frames = stubFrames()
      const context = stubCanvas()
      vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(width)
      // jsdom has no pointer capture.
      HTMLElement.prototype.setPointerCapture = vi.fn()
      setup()
      const nodes = Array.from({ length: count }, (_, id) => ({ id: String(id), kind: 'task' }))
      choose(JSON.stringify({ ...example, nodes, edges: [] }))
      const canvas = await openedCanvas(frames)
      frames.run(5000)
      const drawn = () =>
        context.arc.mock.calls
          .slice(-count)
          .map((call) => ({ x: Number(call[0]), y: Number(call[1]) }))
      return { frames, context, canvas, drawn }
    }

    afterEach(() => {
      Reflect.deleteProperty(HTMLElement.prototype, 'setPointerCapture')
    })

    it('zooms at the pointer and returns to the whole graph when zoomed back out', async () => {
      const { frames, canvas, drawn } = await settled()
      const before = drawn()
      const [anchor, other] = before
      if (!anchor || !other) throw new Error('nothing was drawn')
      const at = { clientX: anchor.x, clientY: anchor.y }

      // fireEvent returns false when the page was kept from scrolling.
      expect(fireEvent.wheel(canvas, { ...at, deltaY: -50 })).toBe(false)
      frames.run(1)
      const [sameAnchor, moved] = drawn()
      expect(sameAnchor?.x).toBeCloseTo(anchor.x)
      expect(sameAnchor?.y).toBeCloseTo(anchor.y)
      expect((moved?.x ?? 0) - anchor.x).toBeCloseTo((other.x - anchor.x) * Math.exp(0.1))

      expect(fireEvent.wheel(canvas, { clientX: 0, clientY: 0, deltaY: 100 })).toBe(false)
      frames.run(1)
      expect(drawn()).toEqual(before)
    })

    it('lets the page scroll when the whole graph is already in view', async () => {
      const { frames, canvas } = await settled()

      expect(fireEvent.wheel(canvas, { deltaY: 100 })).toBe(true)
      expect(frames.queue.size).toBe(0)
      expect(fireEvent.wheel(canvas, { deltaY: 100, ctrlKey: true })).toBe(false)
      expect(frames.queue.size).toBe(0)
    })

    it('lets the page scroll when a tiny graph is already at the largest scale', async () => {
      const { frames, canvas } = await settled(2)

      expect(fireEvent.wheel(canvas, { deltaY: -100 })).toBe(true)
      expect(frames.queue.size).toBe(0)
    })

    it('lets the page scroll once zooming reaches the largest scale', async () => {
      const { frames, canvas } = await settled()
      for (let i = 0; i < 30; i++) fireEvent.wheel(canvas, { deltaY: -100 })
      frames.run(1)

      expect(fireEvent.wheel(canvas, { deltaY: -100 })).toBe(true)
      expect(frames.queue.size).toBe(0)
      expect(fireEvent.wheel(canvas, { deltaY: -100, ctrlKey: true })).toBe(false)
    })

    it('keeps the whole graph when zooming out again before the next frame', async () => {
      const { frames, canvas, drawn } = await settled()
      const before = drawn()
      fireEvent.wheel(canvas, { deltaY: -50 })
      frames.run(1)

      fireEvent.wheel(canvas, { deltaY: 100 })
      fireEvent.wheel(canvas, { deltaY: 10 })
      frames.run(1)
      expect(drawn()).toEqual(before)
    })

    it('pans from the whole graph when dragged before the next frame', async () => {
      const { frames, canvas, drawn } = await settled()
      const before = drawn()
      fireEvent.wheel(canvas, { clientX: 0, clientY: 0, deltaY: -50 })
      frames.run(1)

      fireEvent.wheel(canvas, { clientX: 0, clientY: 0, deltaY: 100 })
      fireEvent.pointerDown(canvas, { button: 0, clientX: 10, clientY: 10 })
      fireEvent.pointerMove(canvas, { clientX: 20, clientY: 10 })
      frames.run(1)
      drawn().forEach(({ x, y }, index) => {
        expect(x).toBeCloseTo((before[index]?.x ?? 0) + 10)
        expect(y).toBeCloseTo(before[index]?.y ?? 0)
      })
    })

    it.each(['pointerUp', 'pointerCancel'] as const)(
      'ties a drag to its pointer when another one ends with %s',
      async (end) => {
        const { frames, canvas, drawn } = await settled()
        const before = drawn()
        fireEvent.pointerDown(canvas, { pointerId: 1, button: 0, clientX: 10, clientY: 10 })

        fireEvent.pointerDown(canvas, { pointerId: 2, button: 0, clientX: 90, clientY: 90 })
        fireEvent.pointerMove(canvas, { pointerId: 2, clientX: 100, clientY: 100 })
        expect(frames.queue.size).toBe(0)
        fireEvent[end](canvas, { pointerId: 2 })

        fireEvent.pointerMove(canvas, { pointerId: 1, clientX: 20, clientY: 10 })
        frames.run(1)
        expect(drawn()[0]?.x).toBeCloseTo((before[0]?.x ?? 0) + 10)
        expect(drawn()[0]?.y).toBeCloseTo(before[0]?.y ?? 0)
      },
    )

    it('pans with a drag, once per frame, until the button is released', async () => {
      const { frames, context, canvas, drawn } = await settled()
      const before = drawn()

      fireEvent.pointerDown(canvas, { button: 0, clientX: 10, clientY: 10 })
      context.arc.mockClear()
      fireEvent.pointerMove(canvas, { clientX: 20, clientY: 15 })
      fireEvent.pointerMove(canvas, { clientX: 40, clientY: 5 })
      expect(frames.queue.size).toBe(1)
      frames.run(1)
      expect(context.arc).toHaveBeenCalledTimes(before.length)
      drawn().forEach(({ x, y }, index) => {
        expect(x).toBeCloseTo((before[index]?.x ?? 0) + 30)
        expect(y).toBeCloseTo((before[index]?.y ?? 0) - 5)
      })

      fireEvent.pointerUp(canvas)
      fireEvent.pointerMove(canvas, { clientX: 90, clientY: 90 })
      expect(frames.queue.size).toBe(0)
    })

    it('returns to the whole graph after a pan at the smallest scale', async () => {
      // So narrow that the whole graph is already drawn at the smallest scale.
      const { frames, canvas, drawn } = await settled(40, 41)
      const before = drawn()
      fireEvent.pointerDown(canvas, { button: 0, clientX: 10, clientY: 10 })
      fireEvent.pointerMove(canvas, { clientX: 15, clientY: 10 })
      fireEvent.pointerUp(canvas)
      frames.run(1)
      expect(drawn()).not.toEqual(before)

      fireEvent.wheel(canvas, { deltaY: 100 })
      frames.run(1)
      expect(drawn()).toEqual(before)
    })

    it.each([
      ['another button', { button: 2 }],
      ['a touch', { button: 0, pointerType: 'touch' }],
    ])('does not pan with %s', async (_, init) => {
      const { frames, canvas } = await settled()

      fireEvent.pointerDown(canvas, { ...init, clientX: 10, clientY: 10 })
      fireEvent.pointerMove(canvas, { clientX: 40, clientY: 40 })
      expect(frames.queue.size).toBe(0)
    })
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
