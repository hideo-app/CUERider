<script setup lang="ts">
import { ref, watch } from 'vue'
import { formatTime, parseTime } from '../utils/format'

const props = withDefaults(defineProps<{ modelValue: number; placeholder?: string; min?: number }>(), { min: 0 })
const emit = defineEmits<{ 'update:modelValue': [number] }>()

const text = ref(formatTime(props.modelValue))
watch(
  () => props.modelValue,
  (v) => (text.value = formatTime(v)),
)

function commit() {
  const v = Math.max(props.min, parseTime(text.value))
  emit('update:modelValue', v)
  text.value = formatTime(v)
}
</script>

<template>
  <input class="mono time-input" v-model="text" :placeholder="placeholder" @blur="commit" @keydown.enter="($event.target as HTMLInputElement).blur()" />
</template>

<style scoped>
.time-input {
  width: 92px;
  text-align: right;
}
</style>
