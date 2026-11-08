import { describe, expect, it } from 'vitest'
import { APP_VERSION, compareVersions } from './version'

describe('program version', () => {
  it('is built in from package.json', () => {
    expect(APP_VERSION).toMatch(/^\d+\.\d+\.\d+/)
  })
  it('compares number by number', () => {
    expect(compareVersions('1.10.0', '1.2.10')).toBeGreaterThan(0)
    expect(compareVersions('0.1.0', '0.1')).toBe(0)
    expect(compareVersions('v0.2.0', '0.10.0')).toBeLessThan(0)
    expect(compareVersions('1.0.0-beta.1', '1.0.0')).toBe(0)
  })
})
