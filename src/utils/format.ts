export const SILENCE_DB = -60

/** dB as a linear gain: 0 at silence (-60 dB and below), and for a missing or broken value */
export function dbToGain(db: number | null | undefined): number {
  if (db == null || !Number.isFinite(db) || db <= SILENCE_DB) return 0
  return Math.pow(10, db / 20)
}

export function gainToDb(g: number): number {
  if (g <= 0.001) return SILENCE_DB
  return 20 * Math.log10(g)
}

/** a level in dB as the filled part of a meter: 0 at silence (-60 dB), 1 at 0 dB */
export function meterFraction(db: number): number {
  return Math.max(0, Math.min(1, (db - SILENCE_DB) / -SILENCE_DB))
}

/** level in dB for display: "-∞ dB" at silence, signed with one decimal otherwise */
export function formatDb(v: number): string {
  return v <= SILENCE_DB ? '-∞ dB' : `${v > 0 ? '+' : ''}${v.toFixed(1)} dB`
}

/** 83.4 → "01:23.4" ; 3725 → "1:02:05.0" */
export function formatTime(sec: number, tenths = true): string {
  if (!isFinite(sec) || sec < 0) sec = 0
  const h = Math.floor(sec / 3600)
  const m = Math.floor((sec % 3600) / 60)
  const s = sec % 60
  const ss = tenths ? (Math.floor(s * 10) / 10).toFixed(1).padStart(4, '0') : String(Math.floor(s)).padStart(2, '0')
  const mm = String(m).padStart(2, '0')
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`
}

/** parse "1:23.5", "83.5", "1:02:03" → seconds */
export function parseTime(str: string): number {
  const parts = str.trim().split(':').map((p) => parseFloat(p.replace(',', '.')))
  if (parts.some((p) => isNaN(p))) return 0
  return parts.reduce((acc, p) => acc * 60 + p, 0)
}

export function uid(): string {
  return Math.random().toString(36).slice(2, 10) + Date.now().toString(36).slice(-4)
}

export function baseName(path: string): string {
  const clean = decodeURIComponent(path.split(/[?#]/)[0])
  const name = clean.split(/[\\/]/).pop() ?? clean
  return name.replace(/\.[^.]+$/, '')
}

const VIDEO_EXT = ['mp4', 'm4v', 'webm', 'mov', 'mkv', 'ogv']
/** still pictures: a Video cue shows them until stopped (or for its duration) */
const IMAGE_EXT = ['png', 'jpg', 'jpeg', 'gif', 'bmp', 'tif', 'tiff', 'webp']
const extOf = (name: string) => decodeURIComponent(name.split(/[?#]/)[0]).split('.').pop()?.toLowerCase() ?? ''

/** a file for a Video cue: a video or a still picture */
export function isVideoFile(name: string): boolean {
  const ext = extOf(name)
  return VIDEO_EXT.includes(ext) || IMAGE_EXT.includes(ext)
}

export function isImageFile(name: string): boolean {
  return IMAGE_EXT.includes(extOf(name))
}

export const AUDIO_EXTENSIONS = ['mp3', 'wav', 'ogg', 'oga', 'flac', 'm4a', 'aac', 'opus', 'webm']
export const VIDEO_EXTENSIONS = [...VIDEO_EXT, ...IMAGE_EXT]

/** normalize a KeyboardEvent to a hotkey string like "Ctrl+Shift+A", "F1", "1", "Numpad5" */
export function eventToHotkey(e: KeyboardEvent): string {
  const mods: string[] = []
  if (e.ctrlKey || e.metaKey) mods.push('Ctrl')
  if (e.altKey) mods.push('Alt')
  if (e.shiftKey) mods.push('Shift')
  let key = e.code
  if (key.startsWith('Key')) key = key.slice(3)
  else if (key.startsWith('Digit')) key = key.slice(5)
  if (['ControlLeft', 'ControlRight', 'ShiftLeft', 'ShiftRight', 'AltLeft', 'AltRight', 'MetaLeft', 'MetaRight'].includes(key)) return ''
  return [...mods, key].join('+')
}

/** a video output's frame rate as shown: 29 and 59 stand for the NTSC 29.97 / 59.94 */
export function videoFpsLabel(fps: number): string {
  return fps === 29 ? '29.97' : fps === 59 ? '59.94' : String(fps)
}

/** a pan position (-1 … 1) as shown: "C", "L40", "R25" */
export function formatPan(pan: number): string {
  return pan === 0 ? 'C' : pan < 0 ? `L${Math.round(-pan * 100)}` : `R${Math.round(pan * 100)}`
}
