/**
 * SMPTE timecode, pure (testable): conversions (with 29.97 drop-frame), MIDI Time Code
 * encoding / decoding, and which cues an advancing timecode reaches.
 *
 * Frame numbers count timecode labels (drop-frame skips labels, not time): 01:00:00;00 at
 * 29.97 DF is frame 107892. Real time goes through `frameSeconds`.
 */

/** 29.97 = 29.97 drop-frame */
export type TcFps = 24 | 25 | 29.97 | 30
export const TC_RATES: TcFps[] = [24, 25, 29.97, 30]

export interface Tc {
  h: number
  m: number
  s: number
  f: number
}

/** labels per second (29.97 DF counts 30) */
export function nominal(fps: TcFps): number {
  return fps === 29.97 ? 30 : fps
}

export function isDrop(fps: TcFps): boolean {
  return fps === 29.97
}

/** real seconds per frame */
export function frameSeconds(fps: TcFps): number {
  return fps === 29.97 ? 1001 / 30000 : 1 / fps
}

/** frames in 24 hours (timecode wraps there) */
export function dayFrames(fps: TcFps): number {
  return tcToFrames({ h: 24, m: 0, s: 0, f: 0 }, fps)
}

export function tcToFrames(tc: Tc, fps: TcFps): number {
  const n = nominal(fps)
  const total = ((tc.h * 60 + tc.m) * 60 + tc.s) * n + tc.f
  if (!isDrop(fps)) return total
  // two labels dropped every minute except every tenth
  const minutes = tc.h * 60 + tc.m
  return total - 2 * (minutes - Math.floor(minutes / 10))
}

export function framesToTc(frames: number, fps: TcFps): Tc {
  const day = dayFrames(fps)
  let n = Math.floor(frames) % day
  if (n < 0) n += day
  const nom = nominal(fps)
  if (isDrop(fps)) {
    // 17982 frames per 10 minutes, 1798 per dropped minute
    const ten = Math.floor(n / 17982)
    const rest = n % 17982
    n += 18 * ten + (rest >= 2 ? 2 * Math.floor((rest - 2) / 1798) : 0)
  }
  const f = n % nom
  const secs = Math.floor(n / nom)
  return { h: Math.floor(secs / 3600) % 24, m: Math.floor(secs / 60) % 60, s: secs % 60, f }
}

const two = (v: number) => String(v).padStart(2, '0')

/** "HH:MM:SS:FF" ("HH:MM:SS;FF" for drop-frame) */
export function formatTc(tc: Tc, fps: TcFps): string {
  return `${two(tc.h)}:${two(tc.m)}:${two(tc.s)}${isDrop(fps) ? ';' : ':'}${two(tc.f)}`
}

/** "HH:MM:SS:FF" (any of : ; . as separators, missing parts = 0); null if out of range */
export function parseTc(text: string, fps: TcFps): Tc | null {
  const parts = text.trim().split(/[:;.,]/).map((p) => p.trim())
  if (!parts.length || parts.length > 4 || parts.some((p) => !/^\d{1,2}$/.test(p))) return null
  while (parts.length < 4) parts.push('0')
  const [h, m, s, f] = parts.map(Number)
  if (h > 23 || m > 59 || s > 59 || f >= nominal(fps)) return null
  // a label drop-frame skips: the next one
  if (isDrop(fps) && s === 0 && f < 2 && m % 10 !== 0) return { h, m, s, f: 2 }
  return { h, m, s, f }
}

/** a timecode text in frames (null if not valid) */
export function tcTextFrames(text: string, fps: TcFps): number | null {
  const tc = parseTc(text, fps)
  return tc ? tcToFrames(tc, fps) : null
}

// ---------------------------------------------------------------- MIDI Time Code

/** MTC rate code: 0 = 24, 1 = 25, 2 = 29.97 DF, 3 = 30 */
export function mtcRateCode(fps: TcFps): number {
  return fps === 24 ? 0 : fps === 25 ? 1 : fps === 29.97 ? 2 : 3
}

export function fpsOfRateCode(code: number): TcFps {
  return ([24, 25, 29.97, 30] as TcFps[])[code & 3]
}

/** the eight quarter-frame messages for `tc` (sent over two frames, from its start) */
export function quarterFrames(tc: Tc, fps: TcFps): number[][] {
  const hi = (tc.h & 0x1f) | (mtcRateCode(fps) << 5)
  const values = [tc.f & 0xf, tc.f >> 4, tc.s & 0xf, tc.s >> 4, tc.m & 0xf, tc.m >> 4, hi & 0xf, hi >> 4]
  return values.map((v, piece) => [0xf1, (piece << 4) | (v & 0xf)])
}

/** full-frame SysEx (a locate: the position without running) */
export function fullFrame(tc: Tc, fps: TcFps): number[] {
  return [0xf0, 0x7f, 0x7f, 0x01, 0x01, (tc.h & 0x1f) | (mtcRateCode(fps) << 5), tc.m, tc.s, tc.f, 0xf7]
}

export interface MtcFrame {
  /** frame number at this moment */
  frames: number
  fps: TcFps
  /** a full-frame locate: a jump, never a run */
  locate: boolean
}

/**
 * Builds the timecode from incoming quarter frames: a complete set of eight (forward)
 * gives the time its first one was sent, two frames ago. A frame is reported every four
 * quarter frames, i.e. every frame while it runs.
 */
export class MtcDecoder {
  private pieces = new Array<number>(8).fill(0)
  private seen = 0
  private expect = 0
  /** frame number at the last complete set (+2), and quarter frames since */
  private base: number | null = null
  private since = 0
  fps: TcFps = 25

  /** a quarter frame (its data byte); a frame number when one is complete */
  quarter(data: number): MtcFrame | null {
    const piece = (data >> 4) & 7
    const v = data & 0xf
    if (piece !== this.expect) {
      // out of order (backwards, or a dropped message): start again from piece 0
      this.seen = 0
      this.base = null
      this.expect = 0
      if (piece !== 0) return null
    }
    this.pieces[piece] = v
    this.seen |= 1 << piece
    this.expect = (piece + 1) & 7
    this.since++
    if (piece === 7 && this.seen === 0xff) {
      const p = this.pieces
      const hi = p[6] | (p[7] << 4)
      this.fps = fpsOfRateCode(hi >> 5)
      const tc = { h: hi & 0x1f, m: p[4] | (p[5] << 4), s: p[2] | (p[3] << 4), f: p[0] | (p[1] << 4) }
      if (tc.h > 23 || tc.m > 59 || tc.s > 59 || tc.f >= nominal(this.fps)) return null
      this.base = tcToFrames(tc, this.fps) + 2
      this.since = 0
      this.seen = 0
      return { frames: this.base, fps: this.fps, locate: false }
    }
    // halfway through the next set: one frame on
    if (piece === 3 && this.base !== null && this.since === 4) return { frames: this.base + 1, fps: this.fps, locate: false }
    return null
  }

  /** a SysEx message: a full-frame locate, else null */
  sysex(bytes: ArrayLike<number>): MtcFrame | null {
    if (bytes.length < 10 || bytes[0] !== 0xf0 || bytes[1] !== 0x7f || bytes[3] !== 0x01 || bytes[4] !== 0x01) return null
    const hi = bytes[5]
    this.fps = fpsOfRateCode(hi >> 5)
    const tc = { h: hi & 0x1f, m: bytes[6], s: bytes[7], f: bytes[8] }
    this.base = null
    this.seen = 0
    this.expect = 0
    return { frames: tcToFrames(tc, this.fps), fps: this.fps, locate: true }
  }
}

// ---------------------------------------------------------------- triggers

/**
 * cues whose timecode is reached going from `prev` to `cur` (frames): only when the
 * timecode runs on (forward, at most `maxStep` frames); a jump starts nothing
 */
export function dueTimecodeCues<T extends { frames: number }>(prev: number | null, cur: number, cues: T[], maxStep: number): T[] {
  if (prev === null || cur <= prev || cur - prev > maxStep) return []
  return cues.filter((c) => c.frames > prev && c.frames <= cur)
}
