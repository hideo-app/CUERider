<script setup lang="ts">
withDefaults(defineProps<{ title: string; width?: number }>(), { width: 460 })
const emit = defineEmits<{ close: [] }>()
</script>

<template>
  <div class="modal-bg" @mousedown.self="emit('close')" @keydown.esc.stop="emit('close')">
    <div class="modal insp" :style="{ width: width + 'px' }">
      <div class="head">
        <h3>{{ title }}</h3>
        <slot name="head"></slot>
      </div>
      <slot></slot>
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
.modal {
  max-width: calc(100vw - 32px);
  max-height: calc(100vh - 32px);
  overflow: auto;
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 10px;
  padding: 16px;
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
