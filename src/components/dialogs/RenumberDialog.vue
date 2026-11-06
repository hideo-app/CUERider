<script setup lang="ts">
import { ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()
const start = ref(1)
const increment = ref(1)
const selectedOnly = ref(show.selectedIds.length > 1)

function apply() {
  show.renumberCues({ start: start.value, increment: increment.value || 1, selectedOnly: selectedOnly.value })
  emit('close')
}
</script>

<template>
  <Modal :title="t('renumber.title')" @close="emit('close')">
    <div class="insp-grid">
      <label>{{ t('renumber.start') }}</label>
      <input type="number" step="any" v-model.number="start" style="width: 100px" />
      <label>{{ t('renumber.increment') }}</label>
      <input type="number" step="any" min="0.001" v-model.number="increment" style="width: 100px" />
      <label></label>
      <label class="check"><input type="checkbox" v-model="selectedOnly" :disabled="!show.selectedIds.length" /> {{ t('renumber.selectedOnly') }}</label>
    </div>
    <p class="muted small">{{ t('renumber.hint') }}</p>
    <template #actions>
      <button @click="emit('close')">{{ t('common.cancel') }}</button>
      <button class="primary" @click="apply">{{ t('renumber.apply') }}</button>
    </template>
  </Modal>
</template>
