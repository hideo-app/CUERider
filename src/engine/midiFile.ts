/**
 * Standard MIDI Files (.mid, format 0 and 1): the events of every track merged in time
 * order, with the tempo map applied, as seconds from the start. Meta events (tempo, names)
 * are read, not sent; SysEx is sent as F0 … F7.
 */

export interface MidiFileEvent {
  /** seconds from the start of the file */
  time: number
  bytes: number[]
}

export interface MidiFileData {
  events: MidiFileEvent[]
  /** seconds to the last event (end of track included) */
  duration: number
}

class Reader {
  pos = 0
  private readonly b: Uint8Array
  constructor(b: Uint8Array) {
    this.b = b
  }
  get left() {
    return this.b.length - this.pos
  }
  u8() {
    if (this.pos >= this.b.length) throw new Error('MIDI file: truncated')
    return this.b[this.pos++]
  }
  u16() {
    return (this.u8() << 8) | this.u8()
  }
  u32() {
    return ((this.u8() << 24) >>> 0) + (this.u8() << 16) + (this.u8() << 8) + this.u8()
  }
  /** variable-length quantity */
  vlq() {
    let v = 0
    for (let i = 0; i < 4; i++) {
      const c = this.u8()
      v = (v << 7) | (c & 0x7f)
      if (!(c & 0x80)) return v
    }
    return v
  }
  bytes(n: number) {
    if (n > this.left) throw new Error('MIDI file: truncated')
    const out = Array.from(this.b.subarray(this.pos, this.pos + n))
    this.pos += n
    return out
  }
  text(n: number) {
    return String.fromCharCode(...this.bytes(n))
  }
}

/** data bytes after a status byte */
function dataLength(status: number): number {
  const hi = status & 0xf0
  return hi === 0xc0 || hi === 0xd0 ? 1 : 2
}

interface Raw {
  tick: number
  /** order within the file (keeps simultaneous events in their written order) */
  seq: number
  bytes?: number[]
  /** microseconds per quarter note */
  tempo?: number
  end?: boolean
}

export function parseMidiFile(data: ArrayBuffer | Uint8Array): MidiFileData {
  const r = new Reader(data instanceof Uint8Array ? data : new Uint8Array(data))
  if (r.text(4) !== 'MThd') throw new Error('Not a MIDI file')
  const hlen = r.u32()
  const format = r.u16()
  const tracks = r.u16()
  const division = r.u16()
  r.bytes(Math.max(0, hlen - 6))
  if (format > 1) throw new Error('MIDI file: format 2 is not supported')
  const raws: Raw[] = []
  let seq = 0
  for (let t = 0; t < tracks && r.left >= 8; t++) {
    const id = r.text(4)
    const len = r.u32()
    if (id !== 'MTrk') {
      r.bytes(Math.min(len, r.left))
      t--
      continue
    }
    const end = r.pos + len
    let tick = 0
    let running = 0
    while (r.pos < end) {
      tick += r.vlq()
      let status = r.u8()
      if (status === 0xff) {
        const type = r.u8()
        const n = r.vlq()
        const body = r.bytes(n)
        if (type === 0x51 && n === 3) raws.push({ tick, seq: seq++, tempo: (body[0] << 16) | (body[1] << 8) | body[2] })
        else if (type === 0x2f) raws.push({ tick, seq: seq++, end: true })
        continue
      }
      if (status === 0xf0 || status === 0xf7) {
        const n = r.vlq()
        const body = r.bytes(n)
        // F0 <data> F7 (the length counts the F7); F7 alone = an escape, sent as written
        raws.push({ tick, seq: seq++, bytes: status === 0xf0 ? [0xf0, ...body] : body })
        continue
      }
      let first: number | null = null
      if (status < 0x80) {
        // running status: this byte is data
        if (!running) throw new Error('MIDI file: data without a status')
        first = status
        status = running
      } else running = status
      const n = dataLength(status)
      const d1 = first ?? r.u8()
      const bytes = n === 1 ? [status, d1] : [status, d1, r.u8()]
      raws.push({ tick, seq: seq++, bytes })
    }
    r.pos = end
  }
  raws.sort((a, b) => a.tick - b.tick || a.seq - b.seq)

  // ticks → seconds: SMPTE division (fps × ticks per frame) or ticks per quarter + tempo map
  const smpte = division & 0x8000
  const tickSeconds = smpte ? () => 1 / ((256 - (division >> 8)) * (division & 0xff)) : (tempo: number) => tempo / 1e6 / (division || 480)
  let tempo = 500000
  let lastTick = 0
  let time = 0
  let duration = 0
  const events: MidiFileEvent[] = []
  for (const e of raws) {
    time += (e.tick - lastTick) * tickSeconds(tempo)
    lastTick = e.tick
    duration = Math.max(duration, time)
    if (e.tempo) tempo = e.tempo
    else if (e.bytes) events.push({ time, bytes: e.bytes })
  }
  return { events, duration }
}

/** what silences a device: note offs for what is still held, then All Notes Off on every channel */
export function silence(held: Set<number>): number[][] {
  const out: number[][] = []
  for (const k of held) out.push([0x80 | (k >> 7), k & 0x7f, 0])
  for (let ch = 0; ch < 16; ch++) out.push([0xb0 | ch, 123, 0])
  return out
}

/** keeps track of the notes on (channel << 7 | note) as the events are sent */
export function trackNotes(held: Set<number>, bytes: number[]) {
  const s = bytes[0] & 0xf0
  const key = ((bytes[0] & 0x0f) << 7) | (bytes[1] & 0x7f)
  if (s === 0x90 && bytes[2] > 0) held.add(key)
  else if (s === 0x80 || s === 0x90) held.delete(key)
}
