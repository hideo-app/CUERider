/**
 * File path helpers that work on Windows and POSIX paths alike (no Node `path` in the
 * WebView). Relative paths are stored with "/" so a show moves between systems.
 */

export function isLocalPath(p: string): boolean {
  return !!p && !/^(blob:|https?:|data:|asset:)/.test(p)
}

/** "C:\a\b.wav" → "C:\a" */
export function dirname(p: string): string {
  const i = Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\'))
  return i < 0 ? '' : i === 0 ? p.slice(0, 1) : p.slice(0, i)
}

export function basename(p: string): string {
  return p.split(/[\\/]/).pop() ?? p
}

const isWindowsPath = (p: string) => /^[a-z]:/i.test(p) || p.startsWith('\\\\')
const segments = (p: string) => p.split(/[\\/]+/).filter((s, i) => s !== '' || i === 0)

/**
 * `file` relative to the folder `dir` ("../media/a.wav"), or null when there is no
 * relative way (another drive)
 */
export function relativeTo(dir: string, file: string): string | null {
  if (!dir || !file) return null
  const win = isWindowsPath(dir) || isWindowsPath(file)
  const same = (a: string, b: string) => (win ? a.toLowerCase() === b.toLowerCase() : a === b)
  const d = segments(dir)
  const f = segments(file)
  if (!d.length || !f.length || !same(d[0], f[0])) return null
  let i = 0
  while (i < d.length && i < f.length - 1 && same(d[i], f[i])) i++
  return [...Array(d.length - i).fill('..'), ...f.slice(i)].join('/')
}

/** the folder `dir` + a relative path, with `dir`'s separator */
export function resolveFrom(dir: string, rel: string): string {
  const sep = dir.includes('\\') || isWindowsPath(dir) ? '\\' : '/'
  const out = segments(dir)
  for (const s of rel.split(/[\\/]+/)) {
    if (!s || s === '.') continue
    if (s === '..') {
      if (out.length > 1) out.pop()
    } else out.push(s)
  }
  const joined = out.join(sep)
  return joined === '' ? sep : joined
}

/**
 * how many trailing folders two paths share ("…/Show/media/a.wav" vs "…/media/a.wav" = 1):
 * picks the best candidate when a file name is found more than once
 */
export function sharedTail(a: string, b: string): number {
  const x = segments(a.toLowerCase()).reverse()
  const y = segments(b.toLowerCase()).reverse()
  let n = 0
  while (n < x.length && n < y.length && x[n] === y[n]) n++
  return n
}

/** a file name made unique against `taken` (lower case): "a.wav", "a (2).wav", … */
export function uniqueName(name: string, taken: Set<string>): string {
  const dot = name.lastIndexOf('.')
  const stem = dot > 0 ? name.slice(0, dot) : name
  const ext = dot > 0 ? name.slice(dot) : ''
  let candidate = name
  for (let n = 2; taken.has(candidate.toLowerCase()); n++) candidate = `${stem} (${n})${ext}`
  taken.add(candidate.toLowerCase())
  return candidate
}
