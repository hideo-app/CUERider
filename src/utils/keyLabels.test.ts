import { describe, expect, it, vi } from 'vitest'
import { hotkeyLabel, keyLabel, loadKeyboardLayout } from './keyLabels'

describe('key labels', () => {
  it('falls back to the US characters and key names', () => {
    expect(keyLabel('BracketLeft')).toBe('[')
    expect(hotkeyLabel('Ctrl+Shift+BracketRight')).toBe('Ctrl+Shift+]')
    expect(hotkeyLabel('F5')).toBe('F5')
    expect(hotkeyLabel('')).toBe('')
  })

  it('shows the keys of the user layout (Italian: è and +)', async () => {
    const it = new Map([
      ['BracketLeft', 'è'],
      ['BracketRight', '+'],
      ['KeyA', 'a'],
      ['Digit1', '1'],
    ])
    vi.stubGlobal('navigator', { keyboard: { getLayoutMap: async () => it } })
    await loadKeyboardLayout()
    expect(keyLabel('BracketLeft')).toBe('è')
    expect(hotkeyLabel('Ctrl+Shift+BracketRight')).toBe('Ctrl+Shift++')
    expect(hotkeyLabel('Alt+A')).toBe('Alt+A')
    expect(hotkeyLabel('1')).toBe('1')
    vi.unstubAllGlobals()
  })
})
