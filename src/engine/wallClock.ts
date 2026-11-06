/**
 * Wall-clock triggers: start cues at a time of day (e.g. the news jingle at 12:00:00),
 * optionally only on some weekdays. Checked 4 times a second; each cue fires once per day/time.
 */
import type { Cue } from '../types'
import type { useShowStore } from '../stores/show'
import type { useTransportStore } from '../stores/transport'

export function hms(d: Date): string {
  return [d.getHours(), d.getMinutes(), d.getSeconds()].map((n) => String(n).padStart(2, '0')).join(':')
}

/** normalise "9:5" / "09:05" / "09:05:00" → "09:05:00" */
export function normTime(s: string): string {
  const p = s.split(':').map((x) => parseInt(x, 10) || 0)
  while (p.length < 3) p.push(0)
  return p
    .slice(0, 3)
    .map((n) => String(n).padStart(2, '0'))
    .join(':')
}

export function dueNow(c: Cue, now: Date): boolean {
  const w = c.triggers.wallClock
  if (!w.enabled) return false
  if (w.days.length && !w.days.includes(now.getDay())) return false
  return normTime(w.time) === hms(now)
}

/** next time a wall-clock cue will fire (for the UI), null if never */
export function nextFire(c: Cue, from = new Date()): Date | null {
  const w = c.triggers.wallClock
  if (!w.enabled) return null
  const [h, m, s] = normTime(w.time).split(':').map(Number)
  for (let d = 0; d < 8; d++) {
    const t = new Date(from)
    t.setDate(from.getDate() + d)
    t.setHours(h, m, s, 0)
    if (t <= from) continue
    if (w.days.length && !w.days.includes(t.getDay())) continue
    return t
  }
  return null
}

export function startWallClock(show: ReturnType<typeof useShowStore>, transport: ReturnType<typeof useTransportStore>) {
  const fired = new Set<string>()
  let lastSecond = ''
  setInterval(() => {
    const now = new Date()
    const sec = hms(now)
    if (sec === lastSecond) return
    lastSecond = sec
    const day = now.toDateString()
    for (const c of show.allCues) {
      if (!dueNow(c, now)) continue
      const key = `${c.id}@${day} ${sec}`
      if (fired.has(key)) continue
      fired.add(key)
      transport.triggerCue(c)
    }
    if (fired.size > 500) fired.clear()
  }, 250)
}
