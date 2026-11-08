<script setup lang="ts">
// A list's default video output: where its Video and Text cues on "Automatic" play
// ('' = the show's own default, Settings → Video)
import { computed } from 'vue'
import type { CueList } from '../types'
import { useShowStore } from '../stores/show'
import { t } from '../i18n'

const props = defineProps<{ list: CueList }>()
const show = useShowStore()

const value = computed({
  get: () => props.list.videoTarget ?? '',
  set: (v: string) => {
    if (v) props.list.videoTarget = v
    else delete props.list.videoTarget
  },
})
const showDefault = computed(() => show.targetName(show.show.settings.videoTarget))
</script>

<template>
  <select v-model="value" :aria-label="t('video.listDefaultTitle')">
    <option value="">{{ t('video.listDefaultShow', { name: showDefault }) }}</option>
    <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
  </select>
</template>
