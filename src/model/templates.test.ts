import { describe, expect, it } from 'vitest'
import { applyTemplate, makeTemplate, passcodeHash } from './templates'
import { createCue } from './factory'
import type { AudioCue, TextCue } from '../types'

describe('cue templates', () => {
  it('carry the settings, not what belongs to one cue', () => {
    const src = createCue('audio', '7', () => 'Jingle') as AudioCue
    src.file = 'C:/a.wav'
    src.volume = -9
    src.fadeIn = 0.5
    src.color = '#46a758'
    src.triggers.hotkey = 'F1'
    src.triggers.secondTrigger = 'panic'
    const tpl = makeTemplate(src)
    expect(tpl).not.toHaveProperty('file')
    expect(tpl).not.toHaveProperty('number')

    const c = applyTemplate(createCue('audio', '8', () => 'Audio'), tpl) as AudioCue
    expect([c.number, c.name, c.file]).toEqual(['8', 'Audio', ''])
    expect([c.volume, c.fadeIn, c.color]).toEqual([-9, 0.5, '#46a758'])
    expect(c.triggers.secondTrigger).toBe('panic')
    expect(c.triggers.hotkey).toBe('')
    // its own copy
    expect(c.triggers.duck).not.toBe(src.triggers.duck)
  })

  it('only apply to their type', () => {
    const t = createCue('text', '1', () => 'T') as TextCue
    t.style.size = 99
    const a = applyTemplate(createCue('audio', '2', () => 'A'), makeTemplate(t))
    expect(a).not.toHaveProperty('style')
    const t2 = applyTemplate(createCue('text', '3', () => 'T2'), makeTemplate(t)) as TextCue
    expect(t2.style.size).toBe(99)
    expect(t2.text).not.toBe(undefined)
  })

  it('hash the passcode', async () => {
    const h = await passcodeHash('1234')
    expect(h).toMatch(/^[0-9a-f]{64}$/)
    expect(await passcodeHash('1234')).toBe(h)
    expect(await passcodeHash('1235')).not.toBe(h)
  })
})
