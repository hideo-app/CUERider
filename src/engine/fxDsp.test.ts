import { describe, expect, it } from 'vitest'
import { fxDspModule, type DspSlot } from './fxDsp'

const M = fxDspModule()
const sine = (freq: number, amp: number, n: number, rate = 48000) => Float32Array.from({ length: n }, (_, i) => amp * Math.sin((2 * Math.PI * freq * i) / rate))
const peak = (a: Float32Array, from = 0) => a.slice(from).reduce((m, v) => Math.max(m, Math.abs(v)), 0)
const slot = (kind: string, params: Record<string, number> = {}): DspSlot => ({ id: kind, kind, bypass: false, params })

// the same cases as src-tauri/src/audio/fx/builtin.rs: the Web engine sounds the same
describe('built-in effects (Web Audio engine)', () => {
  it('EQ high-pass takes a low sine away', () => {
    const c = M.build([slot('eq', { hpOn: 1, hpFreq: 200 })], 1, 48000)
    const x = sine(50, 0.5, 48000)
    c.process([x], 48000)
    expect(peak(x, 24000)).toBeLessThan(0.05)
  })

  it('compressor: 20 dB over at 4:1 takes 15 dB off', () => {
    const c = M.build([slot('comp', { threshold: -20, ratio: 4, knee: 0 })], 2, 48000)
    const l = sine(1000, 1, 48000)
    const r = sine(1000, 1, 48000)
    c.process([l, r], 48000)
    expect(Math.abs(c.takeGr()[0] - 15)).toBeLessThan(1)
    expect(Math.abs(20 * Math.log10(peak(l, 40000)) + 15)).toBeLessThan(1.5)
  })

  it('limiter holds its ceiling, even on a hard step', () => {
    const c = M.build([slot('limiter', { ceiling: -6 })], 1, 48000)
    const x = new Float32Array(52800)
    x.set(sine(440, 1, 48000), 4800)
    c.process([x], x.length)
    const ceil = Math.pow(10, -6 / 20)
    expect(peak(x)).toBeLessThanOrEqual(ceil + 1e-6)
    expect(peak(x, 30000)).toBeGreaterThan(ceil * 0.9)
  })

  it('gate closes on silence, opens on sound', () => {
    const c = M.build([slot('gate', { threshold: -40 })], 1, 48000)
    c.process([sine(1000, 0.001, 9600)], 9600)
    expect(c.takeGr()[0]).toBeGreaterThan(40)
    const loud = sine(1000, 0.5, 9600)
    c.process([loud], 9600)
    expect(peak(loud, 4800)).toBeGreaterThan(0.49)
  })

  it('delay repeats after its time', () => {
    const c = M.build([slot('delay', { time: 100, feedback: 0, mix: 50 })], 1, 48000)
    const x = new Float32Array(9600)
    x[0] = 1
    c.process([x], 9600)
    expect(x[0]).toBeCloseTo(0.5, 6)
    expect(x[4800]).toBeCloseTo(0.5, 6)
  })

  it('values move live, a fade ramps one, bypass passes through', () => {
    const c = M.build([slot('eq', { gain: 0 })], 1, 48000)
    c.update([slot('eq', { gain: -6 })])
    let x = new Float32Array(100).fill(1)
    c.process([x], 100)
    expect(x[99]).toBeCloseTo(0.501, 2)
    c.fade('eq', 'gain', 0, 4800, 'linear', 0.5)
    for (let i = 0; i < 10; i++) {
      x = new Float32Array(480).fill(1)
      c.process([x], 480)
    }
    expect(x[479]).toBeCloseTo(1, 3)
    c.update([{ ...slot('eq', { gain: -12 }), bypass: true }])
    x = new Float32Array(10).fill(1)
    c.process([x], 10)
    expect(x[9]).toBe(1)
  })

  it('runs from its own source text (as the worklet does)', () => {
    const again = new Function(`return (${fxDspModule.toString()})()`)() as ReturnType<typeof fxDspModule>
    const c = again.build([slot('eq', { gain: 6 })], 1, 48000)
    const x = new Float32Array(10).fill(0.5)
    c.process([x], 10)
    expect(x[9]).toBeCloseTo(0.5 * Math.pow(10, 6 / 20), 4)
  })
})
