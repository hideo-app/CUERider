/**
 * Keys as printed on the user's keyboard. Shortcuts and hotkeys are matched by physical
 * key (KeyboardEvent.code, like QLab's US layout): on an Italian keyboard "BracketLeft" is
 * the "è" key, not "[". The keyboard layout map (Chromium / WebView2) gives the character
 * of each key; without it the US characters are shown.
 */
import { ref } from 'vue'

const layout = ref<ReadonlyMap<string, string> | null>(null)

interface KeyboardApi {
  getLayoutMap(): Promise<ReadonlyMap<string, string>>
  addEventListener?(type: 'layoutchange', cb: () => void): void
}

/** reads the keyboard layout (again when it changes); safe to call where it is missing */
export async function loadKeyboardLayout(): Promise<void> {
  const kb = (navigator as Navigator & { keyboard?: KeyboardApi }).keyboard
  if (!kb?.getLayoutMap) return
  const read = async () => {
    try {
      layout.value = await kb.getLayoutMap()
    } catch {
      /* not allowed here: the US names stay */
    }
  }
  await read()
  kb.addEventListener?.('layoutchange', () => void read())
}

/** US characters of the punctuation keys, when the layout is not known */
const US: Record<string, string> = {
  BracketLeft: '[',
  BracketRight: ']',
  Semicolon: ';',
  Quote: "'",
  Backquote: '`',
  Backslash: '\\',
  IntlBackslash: '\\',
  Comma: ',',
  Period: '.',
  Slash: '/',
  Minus: '-',
  Equal: '=',
}

/**
 * the label of one key of a hotkey string (`eventToHotkey` form: "A", "1", "F5",
 * "BracketLeft"…): the character on this keyboard, else the US one, else the name
 */
export function keyLabel(key: string): string {
  const code = /^[A-Z]$/.test(key) ? `Key${key}` : /^\d$/.test(key) ? `Digit${key}` : key
  const ch = layout.value?.get(code)
  if (ch && ch.trim()) return /^[a-z]$/.test(ch) ? ch.toUpperCase() : ch
  return US[key] ?? key
}

/** a hotkey for display: "Ctrl+Shift+BracketLeft" → "Ctrl+Shift+è" on an Italian keyboard */
export function hotkeyLabel(hotkey: string): string {
  if (!hotkey) return ''
  const parts = hotkey.split('+')
  const key = parts.pop()!
  return [...parts, keyLabel(key)].join('+')
}
