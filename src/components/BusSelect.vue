<script setup lang="ts">
import type { BusId } from '../types'
import { useShowStore } from '../stores/show'
import { t } from '../i18n'

/**
 * picks one of the audio buses; `autoLabel` adds an "Automatic" choice (value 'auto'),
 * `embedLabel` a "sound inside OBS" choice (value 'embed')
 */
defineProps<{ autoLabel?: string; embedLabel?: string }>()
const model = defineModel<BusId | 'auto' | 'embed'>({ required: true })
const show = useShowStore()
</script>

<template>
  <select v-model="model">
    <option v-if="autoLabel" value="auto">{{ autoLabel }}</option>
    <option v-if="embedLabel" value="embed">{{ embedLabel }}</option>
    <option v-for="id in show.visibleBuses" :key="id" :value="id">{{ show.show.settings.buses[id]?.enabled === false ? t('settings.offLabel', { name: show.busName(id) }) : show.busName(id) }}</option>
  </select>
</template>
