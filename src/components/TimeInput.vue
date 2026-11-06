<script setup lang="ts">
import { ref, watch } from 'vue'
import { formatTime, parseTime } from '../utils/format'
import { t } from '../i18n'

/** `mixed`: several cues with different values (multi-edit): empty with a "—" placeholder until typed into */
const props = withDefaults(defineProps<{ modelValue: number; placeholder?: string; min?: number; mixed?: boolean }>(), { min: 0 })
const emit = defineEmits<{ 'update:modelValue': [number] }>()

const fmt = (v: number) => (v < 0 ? '-' : '') + formatTime(Math.abs(v))
const parse = (s: string) => {
  const str = s.trim()
  return str.startsWith('-') ? -parseTime(str.slice(1)) : parseTime(str)
}
const shown = () => (props.mixed ? '' : fmt(props.modelValue))

const text = ref(shown())
/** the last typed text was not a time: it was rejected and the old value kept */
const invalid = ref(false)
/** what parseTime understands: [-]n[.cc] parts separated by ':' (an empty field means 0) */
const VALID = /^-?\s*(\d+([.,]\d*)?|[.,]\d+)(\s*:\s*(\d+([.,]\d*)?|[.,]\d+))*$/
watch(() => [props.modelValue, props.mixed], () => (text.value = shown()))

function commit() {
  if (props.mixed && !text.value.trim()) return
  // a typo must never silently become 0 (a fade that cuts, a pre-wait that fires at once)
  const s = text.value.trim()
  if (s && !VALID.test(s)) {
    invalid.value = true
    text.value = shown()
    return
  }
  invalid.value = false
  const v = Math.max(props.min, parse(text.value))
  emit('update:modelValue', v)
  text.value = fmt(v)
}
</script>

<template>
  <input
    class="mono time-input"
    :class="{ invalid }"
    v-model="text"
    :aria-invalid="invalid || undefined"
    :title="invalid ? t('time.invalid') : undefined"
    @input="invalid = false"
    :placeholder="mixed ? '—' : placeholder"
    @blur="commit"
    @keydown.enter="($event.target as HTMLInputElement).blur()"
  />
</template>

<style scoped>
.time-input {
  width: 92px;
  text-align: right;
}
.time-input.invalid {
  border-color: var(--warn);
}
</style>
