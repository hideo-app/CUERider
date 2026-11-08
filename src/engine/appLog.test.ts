import { beforeEach, describe, expect, it } from 'vitest'
import { appLog, clearLog, LOG_MAX, logMessage, logText, markLogSeen } from './appLog'

describe('program log', () => {
  beforeEach(clearLog)

  it('keeps messages in order and counts unseen errors', () => {
    logMessage('info', 'saved', 1000)
    logMessage('error', ' device lost ', 2000)
    logMessage('info', '   ')
    expect(appLog.entries.map((e) => [e.level, e.text])).toEqual([['info', 'saved'], ['error', 'device lost']])
    expect(appLog.unseenErrors).toBe(1)
    markLogSeen()
    expect(appLog.unseenErrors).toBe(0)
    expect(logText()).toContain('ERROR device lost')
  })

  it('logs a message repeating on its own only once', () => {
    for (let i = 0; i < 50; i++) logMessage('error', 'TypeError: x is undefined', 1000 + i)
    expect(appLog.entries.length).toBe(1)
    expect(appLog.unseenErrors).toBe(1)
    // the same again later: a new entry
    logMessage('error', 'TypeError: x is undefined', 5000)
    expect(appLog.entries.length).toBe(2)
  })

  it('keeps the newest when it grows past the limit', () => {
    for (let i = 0; i < LOG_MAX + 5; i++) logMessage('info', `m${i}`, i * 10000)
    expect(appLog.entries.length).toBe(LOG_MAX)
    expect(appLog.entries[0].text).toBe('m5')
  })
})
