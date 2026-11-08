// The built-in effects for the Web Audio engine: the same algorithms as the native engine
// (src-tauri/src/audio/fx/builtin.rs), on planar channels.
//
// Everything lives inside `fxDspModule` so it can run in an AudioWorklet: the function's
// source is the worklet's (see fxWorklet.ts), and tests call it directly. No class fields
// and nothing from outside the function (the bundler would turn them into helpers the
// worklet does not have).

export interface DspSlot {
  id: string
  kind: string
  bypass: boolean
  params: Record<string, number>
}

export interface DspChain {
  /** in place: `chans[c][0..frames]` */
  process(chans: Float32Array[], frames: number): void
  /** the slots changed: values move, a different list builds the chain again */
  update(slots: DspSlot[]): void
  /** fades parameter `key` of slot `id` to `to` over `frames` */
  fade(id: string, key: string, to: number, frames: number, curve: string, intensity: number): void
  /** the most gain reduction of each slot since the last call (dB) */
  takeGr(): number[]
}

/* eslint-disable @typescript-eslint/no-explicit-any */
export function fxDspModule(): {
  build: (slots: DspSlot[], channels: number, rate: number) => DspChain
  defs: Record<string, [string[], number[]]>
  design: (i: number, freq: number, gainDb: number, q: number, rate: number) => number[]
} {
  const MAXC = 16
  const dbToGain = (db: number) => (db <= -60 ? 0 : Math.pow(10, db / 20))
  const gainToDb = (g: number) => (g <= 0.001 ? -60 : 20 * Math.log10(g))
  const coef = (ms: number, rate: number) => Math.exp(-1 / Math.max(1, Math.max(ms, 0.01) * 0.001 * rate))

  const EQ_KEYS: string[] = []
  const EQ_DEF: number[] = []
  const bands: [string, number, number][] = [
    ['hp', 80, 0.707],
    ['ls', 120, 0.707],
    ['p1', 250, 1],
    ['p2', 1000, 1],
    ['p3', 3000, 1],
    ['p4', 8000, 1],
    ['hs', 8000, 0.707],
    ['lp', 16000, 0.707],
  ]
  for (const [b, f, q] of bands) {
    EQ_KEYS.push(b + 'On', b + 'Freq', b + 'Gain', b + 'Q')
    EQ_DEF.push(0, f, 0, q)
  }
  EQ_KEYS.push('gain')
  EQ_DEF.push(0)
  const DEFS: Record<string, [string[], number[]]> = {
    eq: [EQ_KEYS, EQ_DEF],
    comp: [['threshold', 'ratio', 'knee', 'attack', 'release', 'makeup', 'rms'], [-20, 4, 6, 10, 150, 0, 0]],
    limiter: [['ceiling', 'release', 'gain'], [-1, 50, 0]],
    gate: [['threshold', 'range', 'attack', 'hold', 'release'], [-50, -80, 1, 50, 150]],
    delay: [['time', 'feedback', 'mix'], [250, 30, 30]],
  }

  function design(i: number, freq: number, gainDb: number, q: number, rate: number): number[] {
    const f = Math.min(Math.max(freq, 10), rate * 0.475)
    const w0 = (2 * Math.PI * f) / rate
    const sn = Math.sin(w0)
    const cs = Math.cos(w0)
    const alpha = sn / (2 * Math.min(Math.max(q, 0.1), 18))
    const a = Math.pow(10, gainDb / 40)
    let c: number[]
    if (i === 0) c = [(1 + cs) / 2, -(1 + cs), (1 + cs) / 2, 1 + alpha, -2 * cs, 1 - alpha]
    else if (i === 7) c = [(1 - cs) / 2, 1 - cs, (1 - cs) / 2, 1 + alpha, -2 * cs, 1 - alpha]
    else if (i === 1 || i === 6) {
      const s = 2 * Math.sqrt(a) * alpha
      const g = i === 1 ? 1 : -1
      c = [a * (a + 1 - g * (a - 1) * cs + s), g * 2 * a * (a - 1 - g * (a + 1) * cs), a * (a + 1 - g * (a - 1) * cs - s), a + 1 + g * (a - 1) * cs + s, -g * 2 * (a - 1 + g * (a + 1) * cs), a + 1 + g * (a - 1) * cs - s]
    } else c = [1 + alpha * a, -2 * cs, 1 - alpha * a, 1 + alpha / a, -2 * cs, 1 - alpha / a]
    return [c[0] / c[3], c[1] / c[3], c[2] / c[3], c[4] / c[3], c[5] / c[3]]
  }

  /** one effect: its values (by position, as the native engine), process, gain reduction */
  function makeFx(kind: string, rate: number, channels: number): any {
    const def = DEFS[kind]
    if (!def) return null
    const vals = def[1].slice()
    const fx: any = { kind, vals, keys: def[0], gr: 0 }
    if (kind === 'eq') {
      fx.on = [false, false, false, false, false, false, false, false]
      fx.co = bands.map(() => [1, 0, 0, 0, 0])
      fx.z = bands.map(() => Array.from({ length: MAXC }, () => [0, 0]))
      fx.gain = 1
      fx.update = (p: number) => {
        if (p === 32) {
          fx.gain = dbToGain(Math.min(24, Math.max(-24, vals[32])))
          return
        }
        const b = Math.floor(p / 4)
        const on = vals[b * 4] >= 0.5
        if (on && !fx.on[b]) fx.z[b] = Array.from({ length: MAXC }, () => [0, 0])
        fx.on[b] = on
        fx.co[b] = design(b, vals[b * 4 + 1], vals[b * 4 + 2], vals[b * 4 + 3], rate)
      }
      for (let b = 0; b < 8; b++) fx.update(b * 4)
      fx.update(32)
      fx.process = (ch: Float32Array[], n: number) => {
        for (let b = 0; b < 8; b++) {
          if (!fx.on[b]) continue
          const [b0, b1, b2, a1, a2] = fx.co[b]
          for (let c = 0; c < ch.length; c++) {
            const z = fx.z[b][c]
            const x = ch[c]
            let z0 = z[0]
            let z1 = z[1]
            for (let i = 0; i < n; i++) {
              const xi = x[i]
              const y = b0 * xi + z0
              z0 = b1 * xi - a1 * y + z1
              z1 = b2 * xi - a2 * y
              x[i] = y
            }
            z[0] = Math.abs(z0) < 1e-20 ? 0 : z0
            z[1] = Math.abs(z1) < 1e-20 ? 0 : z1
          }
        }
        if (fx.gain !== 1) for (const x of ch) for (let i = 0; i < n; i++) x[i] *= fx.gain
        return 0
      }
    } else if (kind === 'comp') {
      fx.g = 0
      fx.ms = 0
      fx.rmsCoef = coef(10, rate)
      fx.update = () => {
        fx.att = coef(vals[3], rate)
        fx.rel = coef(vals[4], rate)
        fx.makeup = dbToGain(Math.min(36, Math.max(-24, vals[5])))
      }
      fx.update()
      const curve = (lv: number) => {
        const t = vals[0]
        const r = Math.max(1, vals[1])
        const k = Math.max(0, vals[2])
        const over = lv - t
        const slope = 1 - 1 / r
        if (k > 0 && Math.abs(over) <= k / 2) return (slope * (over + k / 2) ** 2) / (2 * k)
        return over > 0 ? slope * over : 0
      }
      fx.process = (ch: Float32Array[], n: number) => {
        let most = 0
        const rms = vals[6] >= 0.5
        for (let i = 0; i < n; i++) {
          let lv = 0
          if (rms) {
            let sq = 0
            for (const x of ch) sq = Math.max(sq, x[i] * x[i])
            fx.ms = sq + fx.rmsCoef * (fx.ms - sq)
            lv = Math.sqrt(fx.ms)
          } else for (const x of ch) lv = Math.max(lv, Math.abs(x[i]))
          const want = curve(Math.max(-120, gainToDb(lv)))
          const c = want > fx.g ? fx.att : fx.rel
          fx.g = want + c * (fx.g - want)
          if (fx.g > most) most = fx.g
          const g = Math.max(dbToGain(-fx.g), fx.g >= 60 ? 0 : 0.001) * fx.makeup
          for (const x of ch) x[i] *= g
        }
        return most
      }
    } else if (kind === 'limiter') {
      const len = Math.max(4, Math.floor(0.0015 * rate))
      fx.len = len
      fx.delay = Array.from({ length: Math.max(1, channels) }, () => new Float32Array(len))
      fx.want = new Float32Array(len).fill(1)
      fx.avg = new Float32Array(len).fill(1)
      fx.sum = len
      fx.pos = 0
      fx.held = 1
      fx.update = () => {
        fx.ceiling = Math.max(0.001, dbToGain(Math.min(0, Math.max(-30, vals[0]))))
        fx.rel = coef(vals[1], rate)
        fx.input = dbToGain(Math.min(36, Math.max(-24, vals[2])))
      }
      fx.update()
      fx.process = (ch: Float32Array[], n: number) => {
        let most = 1
        for (let i = 0; i < n; i++) {
          let peak = 0
          for (const x of ch) {
            x[i] *= fx.input
            peak = Math.max(peak, Math.abs(x[i]))
          }
          fx.want[fx.pos] = peak > fx.ceiling ? fx.ceiling / peak : 1
          let min = 1
          for (let k = 0; k < len; k++) if (fx.want[k] < min) min = fx.want[k]
          fx.held = Math.min(1 + fx.rel * (fx.held - 1), min)
          fx.sum += fx.held - fx.avg[fx.pos]
          fx.avg[fx.pos] = fx.held
          const g = Math.min(1, fx.sum / len)
          if (g < most) most = g
          const old = (fx.pos + 1) % len
          for (let c = 0; c < ch.length && c < fx.delay.length; c++) {
            fx.delay[c][fx.pos] = ch[c][i]
            const o = fx.delay[c][old] * g
            ch[c][i] = Math.max(-fx.ceiling, Math.min(fx.ceiling, o))
          }
          fx.pos = old
        }
        let s = 0
        for (let k = 0; k < len; k++) s += fx.avg[k]
        fx.sum = s
        return -Math.min(0, gainToDb(most))
      }
    } else if (kind === 'gate') {
      fx.env = 0
      fx.envRel = coef(5, rate)
      fx.holdLeft = 0
      fx.update = () => {
        fx.thresh = Math.max(1e-5, dbToGain(Math.min(0, Math.max(-90, vals[0]))))
        fx.floor = vals[1] <= -80 ? 0 : dbToGain(Math.min(0, Math.max(-80, vals[1])))
        fx.att = coef(vals[2], rate)
        fx.rel = coef(vals[4], rate)
      }
      fx.update()
      fx.g = fx.floor
      fx.process = (ch: Float32Array[], n: number) => {
        const hold = Math.floor(Math.max(0, vals[3]) * 0.001 * rate)
        for (let i = 0; i < n; i++) {
          let p = 0
          for (const x of ch) p = Math.max(p, Math.abs(x[i]))
          fx.env = p > fx.env ? p : p + fx.envRel * (fx.env - p)
          let open = false
          if (fx.env >= fx.thresh) {
            fx.holdLeft = hold
            open = true
          } else if (fx.holdLeft > 0) {
            fx.holdLeft--
            open = true
          }
          const to = open ? 1 : fx.floor
          const c = open ? fx.att : fx.rel
          fx.g = to + c * (fx.g - to)
          for (const x of ch) x[i] *= fx.g
        }
        return -Math.min(0, gainToDb(Math.max(0.001, fx.g)))
      }
    } else if (kind === 'delay') {
      const len = Math.floor(2 * rate) + 1
      fx.line = Array.from({ length: Math.max(1, channels) }, () => new Float32Array(len))
      fx.pos = 0
      fx.update = () => {
        fx.frames = Math.min(len - 1, Math.max(1, Math.floor(Math.min(2000, Math.max(1, vals[0])) * 0.001 * rate)))
      }
      fx.update()
      fx.process = (ch: Float32Array[], n: number) => {
        const fb = Math.min(0.95, Math.max(0, vals[1] / 100))
        const mix = Math.min(1, Math.max(0, vals[2] / 100))
        for (let i = 0; i < n; i++) {
          const r = (fx.pos + len - fx.frames) % len
          for (let c = 0; c < ch.length && c < fx.line.length; c++) {
            const x = ch[c][i]
            const d = fx.line[c][r]
            fx.line[c][fx.pos] = x + d * fb
            ch[c][i] = x * (1 - mix) + d * mix
          }
          fx.pos = (fx.pos + 1) % len
        }
        return 0
      }
    }
    fx.set = (key: string, v: number) => {
      const p = fx.keys.indexOf(key)
      if (p < 0 || !Number.isFinite(v)) return
      vals[p] = v
      fx.update(p)
    }
    fx.get = (key: string) => vals[fx.keys.indexOf(key)]
    return fx
  }

  function shape(curve: string, t: number, rising: boolean, intensity: number): number {
    if (curve === 'linear') return t
    if (curve === 'parametric') {
      const k = Math.pow(2, (0.5 - intensity) * 4)
      const base = rising ? Math.sin((t * Math.PI) / 2) : 1 - Math.cos((t * Math.PI) / 2)
      return Math.pow(Math.max(0, base), k)
    }
    return t * t * (3 - 2 * t)
  }

  function build(slots: DspSlot[], channels: number, rate: number): DspChain {
    let list: { id: string; kind: string; bypass: boolean; fx: any }[] = []
    let ramps: { id: string; key: string; from: number; to: number; len: number; pos: number; curve: string; intensity: number }[] = []
    let gr: number[] = []
    const make = (s: DspSlot[]) => {
      list = s.slice(0, 16).map((x) => {
        const fx = makeFx(x.kind, rate, channels)
        if (fx) for (const k of Object.keys(x.params || {})) fx.set(k, x.params[k])
        return { id: x.id, kind: x.kind, bypass: !!x.bypass, fx }
      })
      ramps = []
      gr = list.map(() => 0)
    }
    make(slots)
    return {
      process(ch: Float32Array[], n: number) {
        if (ramps.length) {
          ramps = ramps.filter((r) => {
            r.pos = Math.min(r.len, r.pos + n)
            const t = r.len ? r.pos / r.len : 1
            const v = r.from + (r.to - r.from) * shape(r.curve, t, r.to > r.from, r.intensity)
            const s = list.find((x) => x.id === r.id)
            if (s?.fx) s.fx.set(r.key, v)
            return r.pos < r.len
          })
        }
        for (let i = 0; i < list.length; i++) {
          const s = list[i]
          if (!s.fx || s.bypass) continue
          const g = s.fx.process(ch, n)
          if (g > gr[i]) gr[i] = g
        }
      },
      update(next: DspSlot[]) {
        const same = next.length === list.length && next.every((x, i) => x.id === list[i].id && x.kind === list[i].kind)
        if (!same) return make(next)
        next.forEach((x, i) => {
          list[i].bypass = !!x.bypass
          const fx = list[i].fx
          if (!fx) return
          // every key: a value gone back to its default too
          fx.keys.forEach((k: string, p: number) => fx.set(k, k in (x.params || {}) ? x.params[k] : DEFS[fx.kind][1][p]))
        })
      },
      fade(id: string, key: string, to: number, frames: number, curve: string, intensity: number) {
        const s = list.find((x) => x.id === id)
        if (!s?.fx) return
        ramps = ramps.filter((r) => !(r.id === id && r.key === key))
        ramps.push({ id, key, from: s.fx.get(key), to, len: Math.max(0, Math.floor(frames)), pos: 0, curve, intensity })
      },
      takeGr() {
        const out = gr
        gr = list.map(() => 0)
        return out
      },
    }
  }

  // `defs` and `design`: for the test that keeps them equal to model/effects.ts (written twice:
  // this function must stand alone in the worklet)
  return { build, defs: DEFS, design }
}
