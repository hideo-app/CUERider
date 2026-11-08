// A menu that opens under its button and lives in <body> (panels clip with overflow: hidden):
// placed under the button, closed by a click outside, by Esc (capture phase: Esc must not reach
// the app's Esc = panic while the menu is open) and when the window is resized.
// The template names its parts with ref="popRoot" (the button's wrapper), ref="popMenu" (the
// menu) and ref="popTrigger" (the button, focused again when Esc closes the menu).
import { onBeforeUnmount, onMounted, ref, useTemplateRef } from 'vue'

export function usePopover() {
  const open = ref(false)
  const root = useTemplateRef<HTMLElement>('popRoot')
  const menuEl = useTemplateRef<HTMLElement>('popMenu')
  const trigger = useTemplateRef<HTMLButtonElement>('popTrigger')
  const pos = ref({ top: 0, right: 0, maxHeight: 400 })

  /** where the menu goes now: under the button, as tall as the window allows */
  function place() {
    if (!root.value) return
    const r = root.value.getBoundingClientRect()
    const top = r.bottom + 4
    pos.value = { top, right: Math.max(8, window.innerWidth - r.right), maxHeight: Math.max(160, window.innerHeight - top - 8) }
  }
  function close() {
    open.value = false
  }
  function outside(e: MouseEvent) {
    const n = e.target as Node
    if (open.value && !root.value?.contains(n) && !menuEl.value?.contains(n)) open.value = false
  }
  function onKey(e: KeyboardEvent) {
    if (!open.value || e.key !== 'Escape') return
    e.preventDefault()
    e.stopPropagation()
    open.value = false
    trigger.value?.focus()
  }
  onMounted(() => {
    document.addEventListener('mousedown', outside, true)
    document.addEventListener('keydown', onKey, true)
    window.addEventListener('resize', close)
  })
  onBeforeUnmount(() => {
    document.removeEventListener('mousedown', outside, true)
    document.removeEventListener('keydown', onKey, true)
    window.removeEventListener('resize', close)
  })
  return { open, pos, place, close }
}
