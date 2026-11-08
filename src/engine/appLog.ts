/**
 * The program's log: every error and notice of this session (what the toasts showed, and
 * errors nothing caught), kept in memory for the Log window. Not saved: a new start begins
 * empty. The newest are kept when it grows past LOG_MAX.
 */
import { reactive } from 'vue'

export type LogLevel = 'error' | 'info'

export interface LogEntry {
  id: number
  /** ms since the epoch */
  at: number
  level: LogLevel
  text: string
}

export const LOG_MAX = 1000

export const appLog = reactive({
  entries: [] as LogEntry[],
  /** errors added since the window was last opened (the footer's badge) */
  unseenErrors: 0,
})

let seq = 0

/** the same message again within this long is not logged again */
const REPEAT_MS = 2000

export function logMessage(level: LogLevel, text: string, at = Date.now()) {
  const t = text.trim()
  if (!t) return
  // an error repeating on its own (a render that fails every time the log, shown in the
  // footer, changes) must not feed itself: logged once, not on every turn
  const last = appLog.entries[appLog.entries.length - 1]
  if (last && last.text === t && last.level === level && at - last.at < REPEAT_MS) return
  appLog.entries.push({ id: ++seq, at, level, text: t })
  if (appLog.entries.length > LOG_MAX) appLog.entries.splice(0, appLog.entries.length - LOG_MAX)
  if (level === 'error') appLog.unseenErrors++
}

export function markLogSeen() {
  appLog.unseenErrors = 0
}

export function clearLog() {
  appLog.entries.splice(0)
  appLog.unseenErrors = 0
}

/** "14:03:27" */
export function logTime(at: number): string {
  const d = new Date(at)
  return [d.getHours(), d.getMinutes(), d.getSeconds()].map((n) => String(n).padStart(2, '0')).join(':')
}

/** the whole log as text (to paste in a bug report): oldest first */
export function logText(entries: LogEntry[] = appLog.entries): string {
  return entries.map((e) => `${new Date(e.at).toISOString()} ${e.level.toUpperCase().padEnd(5)} ${e.text}`).join('\n')
}

let catching = false
/** errors no code caught (a failed promise, an exception in a handler): into the log, no toast */
export function catchUncaught() {
  if (catching || typeof window === 'undefined') return
  catching = true
  // logged a moment later, never inside the code that failed (a render, a watcher)
  const later = (text: string) => setTimeout(() => logMessage('error', text), 0)
  window.addEventListener('error', (e) => later(e.error instanceof Error ? `${e.error.name}: ${e.error.message}` : String(e.message || 'error')))
  window.addEventListener('unhandledrejection', (e) => {
    const r = e.reason
    later(r instanceof Error ? `${r.name}: ${r.message}` : String(r))
  })
}
