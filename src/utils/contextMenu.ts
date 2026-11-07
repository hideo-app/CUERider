/**
 * Right-click menus: one menu for the whole app (ContextMenu.vue, mounted in App.vue),
 * opened by each area with the items that fit what was clicked. The browser's own menu is
 * off everywhere except in text fields (cut / copy / paste stay there).
 */
import { reactive, type Component } from 'vue'

export interface MenuItem {
  label: string
  icon?: Component
  /** shown on the right, e.g. "Ctrl+D" */
  shortcut?: string
  action?: () => void
  disabled?: boolean
  /** destructive (delete, stop) */
  danger?: boolean
  /** a tick on the left (toggles, current choice) */
  checked?: boolean
}
export type MenuEntry = MenuItem | { section: string } | 'sep' | null | false | undefined

export interface MenuState {
  open: boolean
  x: number
  y: number
  items: (MenuItem | { section: string } | 'sep')[]
}

export const menuState = reactive<MenuState>({ open: false, x: 0, y: 0, items: [] })

/** open the menu at the pointer; falsy entries are skipped, separators tidied */
export function openContextMenu(e: MouseEvent, entries: MenuEntry[]) {
  e.preventDefault()
  e.stopPropagation()
  const items: MenuState['items'] = []
  for (const it of entries) {
    if (!it) continue
    if (it === 'sep' && (items.length === 0 || items[items.length - 1] === 'sep')) continue
    items.push(it)
  }
  while (items[items.length - 1] === 'sep') items.pop()
  if (!items.length) return
  menuState.items = items
  menuState.x = e.clientX
  menuState.y = e.clientY
  menuState.open = true
}

export function closeContextMenu() {
  menuState.open = false
}

function editable(t: EventTarget | null): boolean {
  const el = t as HTMLElement | null
  if (!el || !el.closest) return false
  const field = el.closest('input, textarea, [contenteditable=""], [contenteditable="true"]') as HTMLInputElement | null
  if (!field) return false
  // text-like inputs only (not checkboxes, ranges, buttons)
  return field.tagName !== 'INPUT' || ['text', 'search', 'number', 'url', 'email', 'password', 'tel', ''].includes(field.type)
}

/** no browser menu (Back, Reload, Inspect…) outside text fields */
export function blockNativeContextMenu() {
  document.addEventListener('contextmenu', (e) => {
    if (!editable(e.target)) e.preventDefault()
  })
}
