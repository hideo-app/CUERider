// Built-in effects in the Web Audio engine: an AudioWorklet running fxDsp's chain. One
// module per AudioContext (loaded once), one node per chain (a voice's, a bus's).

import type { FxSlot } from '../types'
import { fxDspModule } from './fxDsp'

const NAME = 'cuerider-fx'

/** the worklet's code: fxDsp's chain behind a processor that takes its messages */
const SOURCE = `
const M = (${fxDspModule.toString()})();
class CueRiderFx extends AudioWorkletProcessor {
  constructor(o) {
    super();
    this.chain = M.build((o.processorOptions && o.processorOptions.effects) || [], 2, sampleRate);
    this.n = 0;
    this.port.onmessage = (e) => {
      const m = e.data;
      if (m.type === 'set') this.chain.update(m.effects);
      else if (m.type === 'fade') for (const f of m.fades) this.chain.fade(f.slot, f.param, f.value, f.seconds * sampleRate, m.curve, m.intensity);
    };
  }
  process(inputs, outputs) {
    const inp = inputs[0];
    const out = outputs[0];
    const n = out[0].length;
    for (let c = 0; c < out.length; c++) {
      const src = inp[c] || inp[0];
      if (src) out[c].set(src);
      else out[c].fill(0);
    }
    this.chain.process(out, n);
    // gain reduction for the meters, ~10 times a second
    if ((this.n += n) >= sampleRate / 10) {
      this.n = 0;
      this.port.postMessage({ gr: this.chain.takeGr() });
    }
    return true;
  }
}
registerProcessor('${NAME}', CueRiderFx);
`

const loaded = new WeakMap<BaseAudioContext, Promise<boolean>>()

/** loads the module into `ctx` (once); false where worklets are not available */
export function loadFxWorklet(ctx: BaseAudioContext): Promise<boolean> {
  let p = loaded.get(ctx)
  if (!p) {
    p = (async () => {
      try {
        if (!ctx.audioWorklet) return false
        const url = URL.createObjectURL(new Blob([SOURCE], { type: 'application/javascript' }))
        await ctx.audioWorklet.addModule(url)
        URL.revokeObjectURL(url)
        return true
      } catch (e) {
        console.warn('effects worklet', e)
        return false
      }
    })()
    loaded.set(ctx, p)
  }
  return p
}

/** the slots the Web Audio engine can run (CLAP plugins only play in the desktop engine) */
export function webSlots(list: FxSlot[] | undefined): FxSlot[] {
  return (list ?? []).filter((s) => s.kind !== 'clap')
}

/**
 * A chain of built-in effects between two nodes: `from` → [worklet] → `to`. Until the
 * worklet is loaded (and with no built-in effects) `from` goes straight to `to`.
 */
export class WebFxChain {
  private node: AudioWorkletNode | null = null
  private ctx: BaseAudioContext
  private from: AudioNode
  private to: AudioNode
  private effects: FxSlot[]
  private gone = false
  /** gain reduction per slot (dB, held until read) */
  gr: number[] = []

  constructor(ctx: BaseAudioContext, from: AudioNode, to: AudioNode, effects: FxSlot[] | undefined) {
    this.ctx = ctx
    this.from = from
    this.to = to
    this.effects = webSlots(effects)
    from.connect(to)
    if (this.effects.length) void this.attach()
  }

  private async attach() {
    if (this.node || this.gone || !(await loadFxWorklet(this.ctx)) || this.gone || this.node) return
    const node = new AudioWorkletNode(this.ctx, NAME, {
      numberOfInputs: 1,
      numberOfOutputs: 1,
      outputChannelCount: [2],
      channelCount: 2,
      channelCountMode: 'explicit',
      processorOptions: { effects: JSON.parse(JSON.stringify(this.effects)) },
    })
    node.port.onmessage = (e) => {
      const g = (e.data as { gr?: number[] }).gr
      if (g) this.gr = g.map((v, i) => Math.max(v, this.gr[i] ?? 0))
    }
    this.node = node
    this.from.connect(node)
    node.connect(this.to)
    try {
      this.from.disconnect(this.to)
    } catch {
      /* already apart */
    }
  }

  /** the chain changed (values move live; a different list makes it again) */
  set(effects: FxSlot[] | undefined) {
    this.effects = webSlots(effects)
    if (this.node) this.node.port.postMessage({ type: 'set', effects: JSON.parse(JSON.stringify(this.effects)) })
    else if (this.effects.length) void this.attach()
  }

  /** a Fade cue on effect parameters */
  fade(fades: { slot: string; param: string; value: number }[], seconds: number, curve: string, intensity: number) {
    if (!this.node || !fades.length) return
    this.node.port.postMessage({ type: 'fade', fades: fades.map((f) => ({ ...f, seconds })), curve, intensity })
  }

  takeGr(): number[] {
    const g = this.gr
    this.gr = []
    return g
  }

  disconnect() {
    this.gone = true
    try {
      this.node?.disconnect()
      this.from.disconnect()
    } catch {
      /* already */
    }
    this.node?.port.close()
    this.node = null
  }
}
