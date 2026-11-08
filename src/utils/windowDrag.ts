// Mouse drags followed on the window (the pointer may leave the element): the listeners go
// when the button is released, and also when the component goes away in the middle of a drag
// (inspector switching cue, panel closed by a shortcut), so none is left behind.
import { getCurrentInstance, onBeforeUnmount, ref } from 'vue'

export function useWindowDrag() {
  let off: (() => void) | null = null
  function stop() {
    off?.()
    off = null
  }
  /** follows the mouse with `move` until the button goes up, then `up` */
  function follow(move: (e: MouseEvent) => void, up?: (e: MouseEvent) => void) {
    stop()
    const onUp = (e: MouseEvent) => {
      stop()
      up?.(e)
    }
    window.addEventListener('mousemove', move)
    window.addEventListener('mouseup', onUp)
    off = () => {
      window.removeEventListener('mousemove', move)
      window.removeEventListener('mouseup', onUp)
    }
  }
  // gone mid-drag: the drag is dropped (its `up` is not called on a component that is gone)
  if (getCurrentInstance()) onBeforeUnmount(stop)
  return { follow, stop }
}

/** a floating panel moved by its header, kept inside the window (Performance, Bus preview) */
export function usePanelDrag(start: { right: number; bottom: number }) {
  const pos = ref({ ...start })
  const { follow } = useWindowDrag()
  function startDrag(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('button')) return
    const from = { x: e.clientX, y: e.clientY, ...pos.value }
    follow((ev) => {
      pos.value = {
        right: Math.max(0, Math.min(window.innerWidth - 120, from.right - (ev.clientX - from.x))),
        bottom: Math.max(0, Math.min(window.innerHeight - 60, from.bottom - (ev.clientY - from.y))),
      }
    })
  }
  return { pos, startDrag }
}
