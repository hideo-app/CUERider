<script setup lang="ts">
import { computed } from 'vue'
import { CircleX, Flag } from 'lucide-vue-next'
import type { Cue } from '../../types'
import { useShowStore, CUE_COLORS, colorName } from '../../stores/show'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'

const props = defineProps<{ cue: Cue }>()
const show = useShowStore()
const dupNumber = computed(() => show.isNumberTaken(props.cue.number, props.cue.id))
const inCart = computed(() => show.listOfCue(props.cue.id)?.kind === 'cart')
</script>

<template>
  <div class="insp">
    <div class="insp-grid">
      <label>{{ t('insp.number') }}</label>
      <div class="inline">
        <input class="mono" v-model.trim="cue.number" style="width: 90px" />
        <span v-if="dupNumber" class="warn">{{ t('insp.numberTaken') }}</span>
      </div>
      <label>{{ t('insp.name') }}</label>
      <input v-model="cue.name" />
      <label>{{ t('insp.color') }}</label>
      <div class="colors">
        <button
          v-for="col in CUE_COLORS"
          :key="col"
          class="swatch"
          :class="{ on: cue.color === col }"
          :style="{ background: col || 'var(--bg)' }"
          :title="colorName(col)"
          @click="cue.color = col"
         :aria-label="colorName(col)" :aria-pressed="cue.color === col"></button>
      </div>
      <label>{{ t('insp.preWait') }}</label>
      <TimeInput v-model="cue.preWait" />
      <template v-if="!inCart">
        <label>{{ t('insp.continue') }}</label>
        <select v-model="cue.continueMode">
          <option value="none">{{ t('insp.contNone') }}</option>
          <option value="auto-continue">{{ t('insp.contAutoContinue') }}</option>
          <option value="auto-follow">{{ t('insp.contAutoFollow') }}</option>
        </select>
        <label>{{ t('insp.postWait') }}</label>
        <div class="inline">
          <TimeInput v-model="cue.postWait" :disabled="cue.continueMode !== 'auto-continue'" />
          <span class="muted small">{{ cue.continueMode === 'auto-follow' ? t('insp.postWaitFollow') : cue.continueMode === 'none' ? t('insp.postWaitNone') : '' }}</span>
        </div>
      </template>
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.armed" /> {{ t('insp.armed') }}</label>
      <label></label>
      <label class="check" :class="{ muted: cue.armed }"><input type="checkbox" v-model="cue.skipIfDisarmed" /> {{ t('insp.skipIfDisarmed') }}</label>
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.flagged" /> <Flag :size="13" /> {{ t('insp.flagged') }}</label>
    </div>
    <h4>{{ t('insp.notes') }}</h4>
    <textarea v-model="cue.notes" rows="4" :placeholder="t('insp.notesPlaceholder')"></textarea>
    <div v-if="show.issues.get(cue.id)?.length" class="issues">
      <div v-for="(i, k) in show.issues.get(cue.id)" :key="k" class="issue"><CircleX :size="13" /> {{ t(i.key, i.params) }}</div>
    </div>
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
.issues {
  padding: 8px 10px;
  border-radius: 6px;
  background: #3a1d20;
  border: 1px solid #6b2a2e;
  color: #ffb3b5;
  font-size: 12px;
}
</style>
