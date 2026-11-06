<script setup lang="ts">
import { BUS_IDS, type BusId } from '../types'
import { useShowStore } from '../stores/show'

/** picks one of the audio buses; `autoLabel` adds an "Automatic" choice (value 'auto') */
defineProps<{ autoLabel?: string }>()
const model = defineModel<BusId | 'auto'>({ required: true })
const show = useShowStore()
</script>

<template>
  <select v-model="model">
    <option v-if="autoLabel" value="auto">{{ autoLabel }}</option>
    <option v-for="id in BUS_IDS" :key="id" :value="id">{{ show.busName(id) }}</option>
  </select>
</template>
