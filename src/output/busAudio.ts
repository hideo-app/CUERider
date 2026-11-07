/**
 * Sound of the audio buses whose device is "Web output · <this output>": CueRider streams
 * 10 ms blocks of 48 kHz stereo over /audio/<id>; an AudioWorklet plays them with a small
 * buffer (~60 ms). In OBS the browser source carries it ("Control audio via OBS").
 */

const RATE = 48000
/** what the worklet runs: a ring of interleaved stereo samples */
const WORKLET = `
class BusAudio extends AudioWorkletProcessor {
  constructor() {
    super()
    this.buf = new Float32Array(${RATE} * 2)
    this.r = 0
    this.w = 0
    this.n = 0
    this.playing = false
    this.port.onmessage = (e) => {
      const d = e.data
      const len = this.buf.length
      for (let i = 0; i < d.length; i++) {
        this.buf[this.w] = d[i]
        this.w = (this.w + 1) % len
      }
      this.n = Math.min(len, this.n + d.length)
    }
  }
  process(_inputs, outputs) {
    const out = outputs[0]
    const L = out[0]
    const R = out[1] || out[0]
    const need = L.length * 2
    const len = this.buf.length
    // start (and restart after a gap) with ~60 ms in hand
    if (!this.playing && this.n >= ${RATE * 2 * 0.06}) this.playing = true
    if (!this.playing || this.n < need) {
      this.playing = false
      L.fill(0)
      if (R !== L) R.fill(0)
      return true
    }
    // more than ~250 ms behind (clocks drift, a tab was asleep): catch up to ~80 ms
    if (this.n > ${RATE * 2 * 0.25}) {
      let drop = this.n - ${RATE * 2 * 0.08}
      drop -= drop % 2
      this.r = (this.r + drop) % len
      this.n -= drop
    }
    for (let i = 0; i < L.length; i++) {
      L[i] = this.buf[this.r]
      R[i] = this.buf[(this.r + 1) % len]
      this.r = (this.r + 2) % len
    }
    this.n -= need
    return true
  }
}
registerProcessor('cuerider-bus-audio', BusAudio)
`

/** play this output's bus sound; returns its context (to resume it after a click) */
export async function startBusAudio(port: string, target: string): Promise<AudioContext | null> {
  let ctx: AudioContext
  try {
    ctx = new AudioContext({ sampleRate: RATE, latencyHint: 'interactive' })
    const url = URL.createObjectURL(new Blob([WORKLET], { type: 'application/javascript' }))
    await ctx.audioWorklet.addModule(url)
    URL.revokeObjectURL(url)
  } catch (e) {
    console.warn('bus audio', e)
    return null
  }
  const node = new AudioWorkletNode(ctx, 'cuerider-bus-audio', { numberOfInputs: 0, outputChannelCount: [2] })
  node.connect(ctx.destination)
  const connect = () => {
    const ws = new WebSocket(`ws://127.0.0.1:${port}/audio/${encodeURIComponent(target)}`)
    ws.binaryType = 'arraybuffer'
    ws.onmessage = (ev) => {
      if (ev.data instanceof ArrayBuffer) node.port.postMessage(new Float32Array(ev.data))
    }
    ws.onclose = () => setTimeout(connect, 1500)
  }
  connect()
  void ctx.resume().catch(() => {})
  return ctx
}
