import { describe, expect, it, vi, beforeEach } from 'vitest'
import { nextTick, reactive } from 'vue'

// a fake Tauri: what the page invokes, and the events Rust would emit
const calls: { cmd: string; args: Record<string, unknown> }[] = []
const handlers = new Map<string, (ev: { payload: unknown }) => void>()
let connected: { conn: string; name: string; role: string; addr: string }[] = []

vi.mock('../platform', () => ({
  isTauri: true,
  tauriInvoke: vi.fn(async (cmd: string, args: Record<string, unknown> = {}) => {
    calls.push({ cmd, args })
    if (cmd === 'remote_status') return { running: true, port: 7700, clients: connected }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, fn: (ev: { payload: unknown }) => void) => {
    handlers.set(name, fn)
    return () => {}
  }),
}))

const { startRemoteControl } = await import('./remoteControl')

function fakeShow() {
  const list = { id: 'L1', name: 'Rundown', kind: 'list', rows: 0, cols: 0, playheadId: null, cues: [{ id: 'c1', number: '1', name: 'Theme', type: 'audio', color: '#0090ff', armed: true }] }
  const show = reactive({
    show: { name: 'Test' },
    lists: [list],
    activeList: list,
    canEdit: true,
    lastInfo: '',
    isArmed: () => true,
    cueById: (id: string) => list.cues.find((c) => c.id === id) ?? null,
  })
  const transport = reactive({ running: [], allPaused: false, notify: () => {} })
  const osc = { handle: vi.fn(), cueLevel: () => 0, liveLevel: () => 0 }
  return { show, transport, osc }
}

const statesSent = () => calls.filter((c) => c.cmd === 'remote_send' && String(c.args.json).includes('"t":"state"'))
const flush = async () => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0))
  await nextTick()
}

describe('remote control', () => {
  beforeEach(() => {
    calls.length = 0
    handlers.clear()
    connected = []
  })

  it('after a reload of the page, the phones still connected get the show again', async () => {
    connected = [{ conn: 'ws:7', name: 'iPhone', role: 'operate', addr: '192.168.1.30' }]
    const { show, transport, osc } = fakeShow()
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    startRemoteControl(show as any, transport as any, osc)
    await flush()
    expect(statesSent()).toHaveLength(1)
    expect(statesSent()[0].args.conn).toBeNull()
  })

  it('a change of the lists reaches the phones already connected', async () => {
    const { show, transport, osc } = fakeShow()
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    startRemoteControl(show as any, transport as any, osc)
    await flush()
    expect(statesSent()).toHaveLength(0)
    handlers.get('remote-joined')!({ payload: { conn: 'ws:1', role: 'operate', name: 'iPad' } })
    await flush()
    const before = statesSent().length
    expect(before).toBeGreaterThan(0)
    show.lists[0].cues[0].name = 'New theme'
    await flush()
    expect(statesSent().length).toBe(before + 1)
    expect(String(statesSent().at(-1)!.args.json)).toContain('New theme')
  })

  it('a page with a view-only key cannot GO', async () => {
    const { show, transport, osc } = fakeShow()
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    startRemoteControl(show as any, transport as any, osc)
    await flush()
    handlers.get('remote-in')!({ payload: { conn: 'ws:2', role: 'view', address: '/go', args: [] } })
    handlers.get('remote-in')!({ payload: { conn: 'ws:3', role: 'operate', address: '/go', args: [] } })
    expect(osc.handle).toHaveBeenCalledTimes(1)
    expect(osc.handle.mock.calls[0][0].conn).toBe('ws:3')
    expect(calls.some((c) => c.cmd === 'osc_reply' && c.args.conn === 'ws:2' && String(c.args.json).includes('denied'))).toBe(true)
  })
})
