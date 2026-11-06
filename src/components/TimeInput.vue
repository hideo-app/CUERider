<script setup lang="ts">
import { ref, watch } from 'vue'
import { formatTime, parseTime } from '../utils/format'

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
watch(() => [props.modelValue, props.mixed], () => (text.value = shown()))

function commit() {
  if (props.mixed && !text.value.trim()) return
  const v = Math.max(props.min, parse(text.value))
  emit('update:modelValue', v)
  text.value = fmt(v)
}
</script>

<template>
  <input
    class="mono time-input"
    v-model="text"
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
</style>
