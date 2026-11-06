<script setup lang="ts">
// Loudness of one or more media cues (EBU R128) and "Normalize" through their trim.
import { computed } from 'vue'
import type { MediaCue } from '../../types'
import { useShowStore } from '../../stores/show'
import { currentLoudness } from '../../model/loudness'
import { isTauri } from '../../platform'
import { t } from '../../i18n'

const props = defineProps<{ cues: MediaCue[] }>()
const show = useShowStore()

const target = computed(() => show.show.settings.loudnessTarget)
const busy = computed(() => props.cues.filter((c) => show.loudnessBusy.has(c.id)).length)
const measured = computed(() => props.cues.map(currentLoudness).filter((m): m is NonNullable<typeof m> => !!m))
const single = computed(() => (props.cues.length === 1 ? currentLoudness(props.cues[0]) : null))
const fmt = (v: number) => (v > 0 ? '+' : '') + v.toFixed(1)

function analyze() {
  show.analyzeLoudness(props.cues, true)
}

function normalize() {
  const r = show.normalizeLoudness(props.cues)
  const parts = [t('loudness.done', { n: r.done, target: target.value })]
  if (r.limited) parts.push(t('loudness.limited', { n: r.limited }))
  if (r.missing) parts.push(t('loudness.missing', { n: r.missing }))
  if (r.done) show.lastInfo = parts.join(' · ')
  else show.lastError = parts.slice(1).join(' · ') || t('loudness.missing', { n: r.missing })
}
</script>

<template>
  <label>{{ t('loudness.label') }}</label>
  <div class="loud">
    <template v-if="!isTauri">
      <span class="muted small">{{ t('settings.desktopOnly') }}</span>
    </template>
    <template v-else>
      <div class="value">
        <template v-if="busy">
          <span class="muted small">{{ t('loudness.busy') }}{{ cues.length > 1 ? ` (${busy})` : '' }}</span>
        </template>
        <template v-else-if="cues.length === 1">
          <template v-if="single && single.lufs !== null">
            <span class="mono">{{ single.lufs.toFixed(1) }} LUFS</span>
            <span v-if="single.peak !== null" class="muted small">{{ t('loudness.peak', { peak: single.peak.toFixed(1) }) }}</span>
          </template>
          <span v-else-if="single" class="muted small">{{ t('loudness.silent') }}</span>
          <span v-else class="muted small">{{ t('loudness.none') }}</span>
        </template>
        <span v-else class="muted small">{{ t('loudness.measured', { n: measured.length, total: cues.length }) }}</span>
      </div>
      <div v-if="cues.length === 1 && single && single.lufs !== null" class="muted small">
        {{ t('loudness.withTrim', { lufs: fmt(single.lufs + cues[0].trim) }) }}
      </div>
      <div class="buttons">
        <button :disabled="!!busy" @click="analyze">{{ t('loudness.analyze') }}</button>
        <button :disabled="!measured.length || !show.canEdit" @click="normalize" :title="t('loudness.normalizeTitle')">
          {{ t('loudness.normalize', { target }) }}
        </button>
      </div>
    </template>
  </div>
</template>

<style scoped>
.loud {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.value {
  display: flex;
  align-items: baseline;
  gap: 8px;
}
.buttons {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.small {
  font-size: 11px;
}
</style>
