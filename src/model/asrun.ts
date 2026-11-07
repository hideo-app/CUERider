/**
 * As-run log: what went on air and when (for the station log and music reporting).
 * One file per day, one JSON object per line: a "start" record when a cue goes on air
 * and an "end" record when it leaves, so nothing is lost if the app closes mid-cue.
 */
import type { CueType } from '../types'

export interface AsRunStart {
  k: 'start'
  /** instance id: links the end record */
  id: string
  /** local time, ISO 8601 */
  t: string
  number: string
  name: string
  type: CueType
  file: string
  fileName: string
  /** the web page a downloaded file came from */
  source?: string
  list: string
  show: string
}

export interface AsRunEnd {
  k: 'end'
  id: string
  t: string
  /** seconds actually played */
  played: number
  /** ended by itself, or stopped (operator, panic, another cue) */
  how: 'end' | 'stop'
}

export type AsRunRecord = AsRunStart | AsRunEnd

export interface AsRunRow extends Omit<AsRunStart, 'k'> {
  end: string | null
  played: number | null
  how: AsRunEnd['how'] | null
}

const pad = (n: number, w = 2) => String(n).padStart(w, '0')

/** "2026-11-06": the day file a record goes to (local time) */
export function dayKey(d: Date): string {
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
}

/** local ISO time with offset, e.g. "2026-11-06T12:00:03.250+01:00" */
export function localIso(d: Date): string {
  const off = -d.getTimezoneOffset()
  const sign = off >= 0 ? '+' : '-'
  const abs = Math.abs(off)
  return (
    `${dayKey(d)}T${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}` +
    `${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`
  )
}

/** "12:00:03" from a record time */
export function clockOf(iso: string | null): string {
  return iso ? iso.slice(11, 19) : ''
}

/** rows in start order from the lines of a day file; bad lines are skipped */
export function parseDay(text: string): AsRunRow[] {
  const rows = new Map<string, AsRunRow>()
  for (const line of text.split('\n')) {
    if (!line.trim()) continue
    let r: AsRunRecord
    try {
      r = JSON.parse(line)
    } catch {
      continue
    }
    if (r?.k === 'start' && r.id) {
      const { k: _k, ...rest } = r
      rows.set(r.id, { ...rest, end: null, played: null, how: null })
    } else if (r?.k === 'end' && rows.has(r.id)) {
      Object.assign(rows.get(r.id)!, { end: r.t, played: r.played, how: r.how })
    }
  }
  return [...rows.values()].sort((a, b) => a.t.localeCompare(b.t))
}

/** "3:05" / "1:02:03" (whole seconds) */
export function formatDuration(sec: number | null): string {
  if (sec === null || !isFinite(sec)) return ''
  const s = Math.max(0, Math.round(sec))
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const ss = pad(s % 60)
  return h ? `${h}:${pad(m)}:${ss}` : `${m}:${ss}`
}

export interface CsvLabels {
  headers: string[]
  ended: string
  stopped: string
  open: string
  types: Record<string, string>
}

function csvCell(v: string): string {
  return /[";\n\r]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v
}

/**
 * CSV for spreadsheets: ";" separated (opens in Excel with Italian settings), UTF-8 with
 * BOM. Columns: date, start, end, duration, number, name, file, type, list, show, outcome,
 * source (the web page of a downloaded file).
 */
export function toCsv(rows: AsRunRow[], l: CsvLabels): string {
  const lines = [l.headers.map(csvCell).join(';')]
  for (const r of rows)
    lines.push(
      [
        r.t.slice(0, 10),
        clockOf(r.t),
        clockOf(r.end),
        formatDuration(r.played),
        r.number,
        r.name,
        r.fileName,
        l.types[r.type] ?? r.type,
        r.list,
        r.show,
        r.how === 'end' ? l.ended : r.how === 'stop' ? l.stopped : l.open,
        r.source ?? '',
      ]
        .map(csvCell)
        .join(';'),
    )
  return '﻿' + lines.join('\r\n') + '\r\n'
}
