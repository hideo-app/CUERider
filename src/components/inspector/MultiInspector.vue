<script setup lang="ts">
import { isWebTarget } from '../../types'
// Inspector for several selected cues: the properties they share, "—" where the values differ.
import { computed } from 'vue'
import { Flag } from 'lucide-vue-next'
import type { Cue, CueType, SecondTrigger } from '../../types'
import { useShowStore, cueTypeLabel, CUE_COLORS, colorName } from '../../stores/show'
import { TRANSITION_MODES, transitionLabel } from '../../stores/transport'
import { t, type MessageKey } from '../../i18n'
import TimeInput from '../TimeInput.vue'
import LoudnessControl from './LoudnessControl.vue'
import { isMediaCue } from '../../types'

const show = useShowStore()
const cues = computed(() => show.selectedIds.map((id) => show.cueById(id)).filter((c): c is Cue => !!c))

const typeSummary = computed(() => {
  const n = new Map<CueType, number>()
  for (const c of cues.value) n.set(c.type, (n.get(c.type) ?? 0) + 1)
  return [...n].map(([type, k]) => `${k} ${cueTypeLabel(type)}`).join(' · ')
})

type Kind = 'number' | 'string' | 'boolean'
type Obj = Record<string, unknown>

function read(c: Cue, path: string): unknown {
  let cur: unknown = c
  for (const k of path.split('.')) {
    if (!cur || typeof cur !== 'object') return undefined
    cur = (cur as Obj)[k]
  }
  return cur
}

interface Field<T> {
  /** selected cues that have this property */
  count: number
  /** the shared value; undefined when the values differ */
  value: T | undefined
  mixed: boolean
  set: (v: T) => void
}

/** one property across the selection; only cues where it is a plain value of `kind` take part */
function field<T extends number | string | boolean>(path: string, kind: Kind): Field<T> {
  const targets = cues.value.filter((c) => typeof read(c, path) === kind)
  const values = new Set(targets.map((c) => read(c, path)))
  return {
    count: targets.length,
    value: values.size === 1 ? (values.values().next().value as T) : undefined,
    mixed: values.size > 1,
    set: (v: T) => {
      for (const c of targets) {
        const keys = path.split('.')
        let o = c as unknown as Obj
        for (const k of keys.slice(0, -1)) o = o[k] as Obj
        o[keys[keys.length - 1]] = v
      }
    },
  }
}

const f = computed(() => ({
  color: field<string>('color', 'string'),
  preWait: field<number>('preWait', 'number'),
  postWait: field<number>('postWait', 'number'),
  continueMode: field<string>('continueMode', 'string'),
  armed: field<boolean>('armed', 'boolean'),
  skipIfDisarmed: field<boolean>('skipIfDisarmed', 'boolean'),
  flagged: field<boolean>('flagged', 'boolean'),
  secondTrigger: field<string>('triggers.secondTrigger', 'string'),
  volume: field<number>('volume', 'number'),
  trim: field<number>('trim', 'number'),
  pan: field<number>('pan', 'number'),
  fadeIn: field<number>('fadeIn', 'number'),
  fadeOut: field<number>('fadeOut', 'number'),
  rate: field<number>('rate', 'number'),
  bus: field<string>('bus', 'string'),
  transition: field<string>('transition', 'string'),
  target: field<string>('target', 'string'),
  opacity: field<number>('opacity', 'number'),
  duration: field<number>('duration', 'number'),
}))

const total = computed(() => cues.value.length)
/** "(3/5)" when only some of the selected cues have the property */
const part = (x: { count: number }) => (x.count < total.value ? ` (${x.count}/${total.value})` : '')

const SECOND: SecondTrigger[] = ['nothing', 'panic', 'stop', 'hardStop', 'hardStopRestart', 'devamp', 'newInstance']

function num(x: Field<number>, e: Event, min = -Infinity, max = Infinity) {
  const raw = (e.target as HTMLInputElement).value
  if (raw.trim() === '') return
  const v = Number(raw)
  if (Number.isFinite(v)) x.set(Math.min(max, Math.max(min, v)))
}
const pick = (x: Field<string>, e: Event) => {
  const v = (e.target as HTMLSelectElement).value
  if (v) x.set(v)
}
const check = (x: Field<boolean>, e: Event) => x.set((e.target as HTMLInputElement).checked)

/** "sound inside OBS" only exists for videos on OBS (as in the single-cue inspector) */
function pickTarget(e: Event) {
  pick(f.value.target, e)
  for (const c of cues.value) if (c.type === 'video' && !isWebTarget(show.videoTargetOf(c), show.show.settings) && c.bus === 'embed') c.bus = 'auto'
}
</script>

<template>
  <div class="insp">
    <div class="summary">
      <strong>{{ t('insp.multiSelected', { n: total }) }}</strong>
      <span class="muted small">{{ typeSummary }}</span>
    </div>
    <p class="muted small">{{ t('multi.hint') }}</p>

    <div class="insp-grid">
      <label>{{ t('insp.color') }}</label>
      <div class="colors">
        <button
          v-for="col in CUE_COLORS"
          :key="col"
          class="swatch"
          :class="{ on: f.color.value === col }"
          :style="{ background: col || 'var(--bg)' }"
          :title="colorName(col)"
          @click="f.color.set(col)"
         :aria-label="colorName(col)" :aria-pressed="f.color.value === col"></button>
      </div>

      <label>{{ t('insp.preWait') }}</label>
      <TimeInput :model-value="f.preWait.value ?? 0" :mixed="f.preWait.mixed" @update:model-value="f.preWait.set" />

      <template v-if="!show.isCart">
        <label>{{ t('insp.continue') }}</label>
        <select :value="f.continueMode.value ?? ''" @change="pick(f.continueMode, $event)">
          <option v-if="f.continueMode.mixed" value="" disabled>—</option>
          <option value="none">{{ t('insp.contNone') }}</option>
          <option value="auto-continue">{{ t('insp.contAutoContinue') }}</option>
          <option value="auto-follow">{{ t('insp.contAutoFollow') }}</option>
        </select>
        <label>{{ t('insp.postWait') }}</label>
        <TimeInput :model-value="f.postWait.value ?? 0" :mixed="f.postWait.mixed" @update:model-value="f.postWait.set" />
      </template>

      <label></label>
      <label class="check"><input type="checkbox" :checked="f.armed.value === true" :indeterminate="f.armed.mixed" @change="check(f.armed, $event)" /> {{ t('insp.armed') }}</label>
      <label></label>
      <label class="check"><input type="checkbox" :checked="f.skipIfDisarmed.value === true" :indeterminate="f.skipIfDisarmed.mixed" @change="check(f.skipIfDisarmed, $event)" /> {{ t('insp.skipIfDisarmed') }}</label>
      <label></label>
      <label class="check"><input type="checkbox" :checked="f.flagged.value === true" :indeterminate="f.flagged.mixed" @change="check(f.flagged, $event)" /> <Flag :size="13" /> {{ t('insp.flagged') }}</label>

      <label>{{ t('trig.second') }}</label>
      <select :value="f.secondTrigger.value ?? ''" @change="pick(f.secondTrigger, $event)">
        <option v-if="f.secondTrigger.mixed" value="" disabled>—</option>
        <option v-for="s in SECOND" :key="s" :value="s">{{ t(`trig.second.${s}` as MessageKey) }}</option>
      </select>
    </div>

    <template v-if="f.volume.count">
      <h4>{{ t('insp.tab.levels') }}{{ part(f.volume) }}</h4>
      <div class="insp-grid">
        <label>{{ t('insp.volume') }}</label>
        <div class="inline">
          <input type="number" step="0.5" min="-60" max="12" class="mono n" :value="f.volume.value ?? ''" placeholder="—" @change="num(f.volume, $event, -60, 12)" /> dB
        </div>
        <label>{{ t('insp.trim') }}</label>
        <div class="inline">
          <input type="number" step="0.5" min="-24" max="12" class="mono n" :value="f.trim.value ?? ''" placeholder="—" @change="num(f.trim, $event, -24, 12)" /> dB
        </div>
        <LoudnessControl :cues="cues.filter(isMediaCue)" />
        <label>{{ t('insp.pan') }}</label>
        <input type="number" step="0.05" min="-1" max="1" class="mono n" :value="f.pan.value ?? ''" placeholder="—" @change="num(f.pan, $event, -1, 1)" />
        <label>{{ t('insp.rate') }}</label>
        <input type="number" step="0.01" min="0.03" max="33" class="mono n" :value="f.rate.value ?? ''" placeholder="—" @change="num(f.rate, $event, 0.03, 33)" />
        <label>{{ t('insp.output') }}</label>
        <select :value="f.bus.value ?? ''" @change="pick(f.bus, $event)">
          <option v-if="f.bus.mixed || f.bus.value === 'embed'" value="" disabled>—</option>
          <option value="auto">{{ t('insp.outputAuto') }}</option>
          <option v-for="id in show.visibleBuses" :key="id" :value="id">{{ show.busName(id) }}</option>
        </select>
        <label>{{ t('insp.transition') }}</label>
        <select :value="f.transition.value ?? ''" @change="pick(f.transition, $event)">
          <option v-if="f.transition.mixed" value="" disabled>—</option>
          <option value="default">{{ t('insp.transitionDefault', { mode: transitionLabel(show.show.settings.transition) }) }}</option>
          <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
        </select>
      </div>
    </template>

    <template v-if="f.fadeIn.count || f.duration.count">
      <h4>{{ t('insp.duration') }} / fade</h4>
      <div class="insp-grid">
        <template v-if="f.fadeIn.count">
          <label>Fade in{{ part(f.fadeIn) }}</label>
          <TimeInput :model-value="f.fadeIn.value ?? 0" :mixed="f.fadeIn.mixed" @update:model-value="f.fadeIn.set" />
          <label>Fade out{{ part(f.fadeOut) }}</label>
          <TimeInput :model-value="f.fadeOut.value ?? 0" :mixed="f.fadeOut.mixed" @update:model-value="f.fadeOut.set" />
        </template>
        <template v-if="f.duration.count">
          <label>{{ t('insp.duration') }}{{ part(f.duration) }}</label>
          <TimeInput :model-value="f.duration.value ?? 0" :mixed="f.duration.mixed" @update:model-value="f.duration.set" />
        </template>
      </div>
    </template>

    <template v-if="f.target.count">
      <h4>{{ t('insp.target') }}{{ part(f.target) }}</h4>
      <div class="insp-grid">
        <label>{{ t('insp.target') }}</label>
        <select :value="f.target.value ?? ''" @change="pickTarget">
          <option v-if="f.target.mixed" value="" disabled>—</option>
          <option value="auto">{{ t('insp.targetAutoList') }}</option>
          <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
        </select>
        <label>{{ t('insp.opacity') }}</label>
        <input type="number" step="0.05" min="0" max="1" class="mono n" :value="f.opacity.value ?? ''" placeholder="—" @change="num(f.opacity, $event, 0, 1)" />
      </div>
    </template>
  </div>
</template>

<style scoped>
.summary {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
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
.n {
  width: 90px;
  text-align: right;
}
</style>
