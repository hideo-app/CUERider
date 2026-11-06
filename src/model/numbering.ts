/**
 * QLab-style cue numbers: free text, unique in the workspace.
 * New cues get the next free whole number after the previous numbered cue,
 * or a decimal in between when the gap is full (2, 3 → 2.5).
 */

function num(s: string | undefined): number {
  if (s === undefined || s.trim() === '') return NaN
  return Number(s)
}

export function nextFreeNumber(used: Set<string>, prev?: string, next?: string): string {
  const p = num(prev)
  const n = num(next)
  const free = (v: number) => !used.has(String(v))
  if (!isNaN(p)) {
    const whole = Math.floor(p) + 1
    if ((isNaN(n) || whole < n) && free(whole)) return String(whole)
    if (!isNaN(n)) {
      // decimals between prev and next: x.5, then x.25 …
      for (const step of [0.5, 0.1, 0.01]) {
        for (let v = round(p + step); v < n; v = round(v + step)) if (free(v)) return String(v)
      }
      return ''
    }
    for (let v = whole; ; v++) if (free(v)) return String(v)
  }
  // no numbered cue before: first free whole number below next (or from 1)
  for (let v = 1; isNaN(n) || v < n; v++) if (free(v)) return String(v)
  return ''
}

function round(v: number) {
  return Math.round(v * 1000) / 1000
}

/**
 * Renumber cues in order starting at `start` with `increment`, skipping numbers
 * already used by cues that are not being renumbered (like QLab).
 */
export function renumber(numbers: string[], keep: Set<string>, start: number, increment: number): string[] {
  const out: string[] = []
  let v = start
  for (let i = 0; i < numbers.length; i++) {
    while (keep.has(String(round(v)))) v += increment
    out.push(String(round(v)))
    v += increment
  }
  return out
}
