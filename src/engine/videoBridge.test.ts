import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { VideoProxy, videoBridge } from './videoBridge'
import type { MediaVoice } from './mediaVoice'

/** stand-in for the bus voice playing the video's sound in the main window */
function fakeVoice(log: string[]) {
  const v = {
    elapsed: 0,
    levelDb: 0,
    start: async () => void log.push('start'),
    stop: () => void log.push('stop'),
    pause: () => void log.push('pause'),
    resume: () => void log.push('resume'),
    fade: () => {},
    duck: () => {},
    devamp: () => {},
    seek: () => void log.push('seek'),
  }
  return v as unknown as MediaVoice & { elapsed: number }
}

const opts = { volumeDb: -3, trimDb: 0, startAt: 0, endAt: 0, fadeIn: 1, fadeOut: 0, playCount: 1, pan: 0 }

type Msg = { t: string; iid?: string; audio?: string; time?: number }
/** what the output window would answer over the channel */
const fromWindow = (m: object) => (videoBridge() as unknown as { receive(m: object): void }).receive(m)

let sent: Msg[]
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'performance'] })
  sent = []
  vi.spyOn(videoBridge(), 'post').mockImplementation((m) => void sent.push(m as Msg))
})
afterEach(() => {
  fromWindow({ t: 'closed', target: 'window' })
  vi.restoreAllMocks()
  vi.useRealTimers()
})

describe('video sound always in the main window', () => {
  it('opening and closing the output window never touches the sound', async () => {
    const log: string[] = []
    const voice = fakeVoice(log)
    const p = new VideoProxy('v1', 'window', 'C:/v.mp4', opts, 'contain', false, 10, 1, 'none', voice)
    const started = p.start()
    await vi.advanceTimersByTimeAsync(1600)
    await started
    expect(log).toEqual(['start'])

    // the window opens: it gets the picture only (muted), the sound keeps playing here
    fromWindow({ t: 'ready', target: 'window', playing: [] })
    const play = sent.find((m) => m.t === 'play' && m.iid === 'v1')
    expect(play?.audio).toBe('none')

    // the window closes and opens again: still the same sound, never stopped or restarted
    fromWindow({ t: 'closed', target: 'window' })
    fromWindow({ t: 'ready', target: 'window', playing: [] })
    expect(log).toEqual(['start'])

    p.stop(0)
    expect(log).toEqual(['start', 'stop'])
  })

  it('moves the picture (not the sound) when it drifts from the sound', async () => {
    const log: string[] = []
    const voice = fakeVoice(log)
    const p = new VideoProxy('v2', 'window', 'C:/v.mp4', opts, 'contain', false, 30, 1, 'none', voice)
    fromWindow({ t: 'ready', target: 'window', playing: [] })
    await p.start()
    await vi.advanceTimersByTimeAsync(0)
    await vi.advanceTimersByTimeAsync(5000)

    voice.elapsed = 5
    p.update(5.1, 30) // 0.1 s apart: fine
    expect(sent.some((m) => m.t === 'seek')).toBe(false)

    p.update(4.5, 30) // the picture is 0.5 s late: it is moved to the sound
    const seek = sent.find((m) => m.t === 'seek')
    expect(seek?.time).toBeCloseTo(5)
    expect(log).not.toContain('seek')

    // not again right away (a seek is a small visible jump)
    sent = []
    p.update(4.4, 30)
    expect(sent.some((m) => m.t === 'seek')).toBe(false)
    p.stop(0)
  })
})
