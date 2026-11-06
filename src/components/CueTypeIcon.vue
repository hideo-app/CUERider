<script setup lang="ts">
import type { CueType } from '../types'
import { TYPE_ICON } from '../utils/cueIcons'

withDefaults(defineProps<{ type: CueType; size?: number }>(), { size: 15 })
</script>

<template>
  <component :is="TYPE_ICON[type]" :size="size" class="cue-type-icon" aria-hidden="true" />
</template>
