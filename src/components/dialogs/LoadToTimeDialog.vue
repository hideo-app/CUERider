<script setup lang="ts">
import { computed, ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { isMediaCue } from '../../types'
import { t } from '../../i18n'
import Modal from './Modal.vue'
import TimeInput from '../TimeInput.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()
const transport = useTransportStore()
const cue = computed(() => show.selected ?? show.playheadCue)
const time = ref(0)

function apply() {
  if (cue.value) transport.loadToTime(cue.value.id, time.value)
  emit('close')
}
</script>

<template>
  <Modal :title="t('loadTime.title')" @close="emit('close')">
    <p v-if="!cue || !isMediaCue(cue)" class="warn">{{ t('loadTime.needMedia') }}</p>
    <div v-else class="insp-grid">
      <label>{{ t('loadTime.cue') }}</label>
      <span>{{ cue.number }} · {{ cue.name }}</span>
      <label>{{ t('loadTime.time') }}</label>
      <div class="inline">
        <TimeInput v-model="time" :min="-86400" />
        <span class="muted small">{{ t('transport.loadTimeHint') }}</span>
      </div>
    </div>
    <p class="muted small">{{ t('loadTime.hint') }}</p>
    <template #actions>
      <button @click="emit('close')">{{ t('common.cancel') }}</button>
      <button class="primary" :disabled="!cue || !isMediaCue(cue)" @click="apply">{{ t('loadTime.apply') }}</button>
    </template>
  </Modal>
</template>
