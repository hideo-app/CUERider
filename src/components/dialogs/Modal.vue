<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, useId } from 'vue'

/** `width`: the design width, every dialog drawn a fifth wider (and never wider than the
 * window); `tall`: the full height (up to 860px) whatever its content, so opening and
 * closing sections does not resize it */
const props = withDefaults(defineProps<{ title: string; width?: number; tall?: boolean }>(), { width: 460, tall: false })
const WIDER = 1.2
const emit = defineEmits<{ close: [] }>()

// an accessible dialog: named by its title, focus moves in on open (first field, else
// the dialog itself), Tab stays inside, and focus goes back where it was on close
const titleId = useId()
const box = ref<HTMLElement>()
const head = ref<HTMLElement>()
let returnTo: HTMLElement | null = null

const FOCUSABLE = 'input:not([disabled]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])'

onMounted(() => {
  returnTo = document.activeElement instanceof HTMLElement ? document.activeElement : null
  // a field when there is one (a text box, a select), else the dialog: never a button,
  // so Space / Enter do not trigger something by accident. Controls in the head slot are
  // skipped (e.g. the language select in Settings: an arrow key there would switch it live)
  const field = [
    ...(box.value?.querySelectorAll<HTMLElement>('input:not([type=checkbox]):not([type=range]):not([disabled]), select:not([disabled]), textarea:not([disabled])') ?? []),
  ].find((el) => !head.value?.contains(el))
  ;(field ?? box.value)?.focus()
})
onBeforeUnmount(() => {
  if (returnTo?.isConnected) returnTo.focus()
})

function trapTab(e: KeyboardEvent) {
  if (e.key !== 'Tab' || !box.value) return
  const items = [...box.value.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null)
  if (!items.length) return
  const first = items[0]
  const last = items[items.length - 1]
  if (e.shiftKey && (document.activeElement === first || document.activeElement === box.value)) {
    e.preventDefault()
    last.focus()
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault()
    first.focus()
  }
}
</script>

<template>
  <div class="modal-bg" @mousedown.self="emit('close')" @keydown.esc.stop="emit('close')" @keydown="trapTab">
    <div ref="box" class="modal insp" role="dialog" aria-modal="true" :aria-labelledby="titleId" tabindex="-1" :style="{ width: Math.round(props.width * WIDER) + 'px' }" :class="{ tall: props.tall }">
      <div ref="head" class="head">
        <h3 :id="titleId">{{ title }}</h3>
        <slot name="head"></slot>
      </div>
      <div class="body"><slot></slot></div>
      <div class="actions">
        <slot name="actions"></slot>
      </div>
    </div>
  </div>
</template>

<style scoped>
.modal-bg {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.55);
  display: grid;
  place-items: center;
  z-index: 50;
}
.modal:focus {
  outline: none;
}
.modal {
  max-width: calc(100vw - 32px);
  max-height: calc(100vh - 32px);
  /* head and actions stay pinned, only the body scrolls */
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 10px;
  padding: 16px;
}
.modal.tall {
  height: min(860px, calc(100vh - 32px));
}
.head,
.actions {
  flex-shrink: 0;
}
.body {
  flex: 1 1 auto;
  min-height: 0;
  overflow: auto;
  display: flex;
  flex-direction: column;
}
/* slotted content carries the parent's scope id, hence :deep */
.body > :deep(:first-child) {
  margin-top: 0;
}
.body > :deep(:last-child) {
  margin-bottom: 0;
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 12px;
}
h3 {
  margin: 0;
  font-size: 15px;
}
.actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 14px;
}
.actions:empty {
  display: none;
}
</style>
