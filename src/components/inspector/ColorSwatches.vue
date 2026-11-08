<script setup lang="ts">
// A cue's colour: one swatch per colour of the show (single and multi-cue inspector).
import { CUE_COLORS, colorName } from '../../stores/show'

defineProps<{ modelValue: string | undefined }>()
const emit = defineEmits<{ 'update:modelValue': [string] }>()
</script>

<template>
  <div class="colors">
    <button
      v-for="col in CUE_COLORS"
      :key="col"
      class="swatch"
      :class="{ on: modelValue === col }"
      :style="{ background: col || 'var(--bg)' }"
      :title="colorName(col)"
      :aria-label="colorName(col)"
      :aria-pressed="modelValue === col"
      @click="emit('update:modelValue', col)"
    ></button>
  </div>
</template>

<style scoped>
.colors {
  display: flex;
  gap: 4px;
  flex-wrap: wrap;
}
.swatch {
  width: 20px;
  height: 20px;
  padding: 0;
  border-radius: 4px;
}
.swatch.on {
  outline: 2px solid #fff;
  outline-offset: 1px;
}
</style>
