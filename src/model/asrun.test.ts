import { describe, expect, it } from 'vitest'
import { dayKey, formatDuration, localIso, parseDay, toCsv, type AsRunRecord, type AsRunStart } from './asrun'

const start = (id: string, t: string, name = id): AsRunRecord => ({
  k: 'start',
  id,
  t,
  number: '1',
  name,
  type: 'audio',
  file: 'C:\\m\\' + name + '.wav',
  fileName: name + '.wav',
  list: 'Main',
  show: 'GR',
})
const end = (id: string, t: string, played: number, how: 'end' | 'stop' = 'end'): AsRunRecord => ({ k: 'end', id, t, played, how })
const lines = (...r: AsRunRecord[]) => r.map((x) => JSON.stringify(x)).join('\n') + '\n'

const labels = {
  headers: ['Date', 'Start', 'End', 'Duration', 'Number', 'Name', 'File', 'Type', 'List', 'Show', 'Outcome'],
  ended: 'completed',
  stopped: 'stopped',
  open: 'on air',
  types: { audio: 'Audio' },
}

describe('as-run log', () => {
  it('formats local days and times', () => {
    const d = new Date(2026, 10, 6, 9, 5, 3, 7)
    expect(dayKey(d)).toBe('2026-11-06')
    expect(localIso(d)).toMatch(/^2026-11-06T09:05:03\.007[+-]\d\d:\d\d$/)
  })

  it('joins start and end records, in start order, skipping bad lines', () => {
    const text =
      lines(start('b', '2026-11-06T12:00:10.000+01:00'), start('a', '2026-11-06T12:00:00.000+01:00'), end('a', '2026-11-06T12:03:05.000+01:00', 185)) +
      'not json\n' +
      lines(end('zzz', '2026-11-06T12:04:00.000+01:00', 1))
    const rows = parseDay(text)
    expect(rows.map((r) => r.id)).toEqual(['a', 'b'])
    expect(rows[0]).toMatchObject({ end: '2026-11-06T12:03:05.000+01:00', played: 185, how: 'end' })
    // no end record (still on air, or the app closed)
    expect(rows[1]).toMatchObject({ end: null, played: null, how: null })
  })

  it('formats durations', () => {
    expect(formatDuration(185.4)).toBe('3:05')
    expect(formatDuration(3723)).toBe('1:02:03')
    expect(formatDuration(null)).toBe('')
  })

  it('writes a ; separated CSV with quoting and a BOM', () => {
    const rows = parseDay(lines(start('a', '2026-11-06T12:00:00.000+01:00', 'Theme; "GR"'), end('a', '2026-11-06T12:00:30.000+01:00', 30, 'stop')))
    const csv = toCsv(rows, labels)
    expect(csv.startsWith('\uFEFFDate;Start;')).toBe(true)
    const row = csv.split('\r\n')[1]
    expect(row).toBe('2026-11-06;12:00:00;12:00:30;0:30;1;"Theme; ""GR""";"Theme; ""GR"".wav";Audio;Main;GR;stopped;')
    // a downloaded file: the page it came from, last
    const web = toCsv(parseDay(lines({ ...(start('w', '2026-11-06T12:01:00.000+01:00', 'Clip') as AsRunStart), source: 'https://youtu.be/x' })), labels)
    expect(web.split('\r\n')[1].endsWith(';on air;https://youtu.be/x')).toBe(true)
  })
})
