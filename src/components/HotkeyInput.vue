<script setup lang="ts">
import { ref } from 'vue'
import { eventToHotkey } from '../utils/format'
import { hotkeyLabel } from '../utils/keyLabels'
import { t } from '../i18n'

defineProps<{ modelValue: string }>()
const emit = defineEmits<{ 'update:modelValue': [string] }>()
const listening = ref(false)

const RESERVED = ['Space', 'Escape']

function onKey(e: KeyboardEvent) {
  if (e.key === 'Tab') return // let focus move on (also Shift+Tab); never bind Tab
  if (e.code === 'Escape') {
    // cancel, like Esc in text fields
    e.preventDefault()
    ;(e.target as HTMLElement).blur()
    return
  }
  e.preventDefault()
  e.stopPropagation()
  if (e.code === 'Backspace' || e.code === 'Delete') {
    emit('update:modelValue', '')
    ;(e.target as HTMLElement).blur()
    return
  }
  const hk = eventToHotkey(e)
  if (!hk || RESERVED.includes(hk)) return
  emit('update:modelValue', hk)
  ;(e.target as HTMLElement).blur()
}
</script>

<template>
  <input
    class="mono hotkey"
    readonly
    :value="listening ? t('hotkey.listening') : hotkeyLabel(modelValue)"
    placeholder="—"
    :title="t('hotkey.title')"
    @focus="listening = true"
    @blur="listening = false"
    @keydown="onKey"
  />
</template>

<style scoped>
.hotkey {
  width: 110px;
  text-align: center;
  cursor: pointer;
  caret-color: transparent;
}
</style>
