<script setup lang="ts">
import { computed, ref } from 'vue'
import type { Cue, FadeCurve, GroupMode } from '../../types'
import { hasTarget, isMediaCue } from '../../types'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { formatDb } from '../../utils/format'
import { flattenAll } from '../../model/tree'
import { t, type MessageKey } from '../../i18n'
import TimeInput from '../TimeInput.vue'
import TextEditor from './TextEditor.vue'
import MidiCueEditor from './MidiCueEditor.vue'
import TimecodeCueEditor from './TimecodeCueEditor.vue'
import MicCueEditor from './MicCueEditor.vue'
import MatrixEditor from '../MatrixEditor.vue'
import FadeFxEditor from './FadeFxEditor.vue'
import FadeGeometryEditor from './FadeGeometryEditor.vue'
import GroupTimeline from './GroupTimeline.vue'
import { busOf } from '../../stores/transport'
import { OSC_PRESETS } from '../../engine/oscControl'
import { isBusId, patchOf, QUEUE_BUS, type Crosspoints } from '../../types'

import { cueChannels, cueMatrix, resizeMatrix } from '../../model/matrix'

/** a ready-made OSC command into the Network cue (its address and arguments) */
function applyOscPreset(c: Cue, index: string) {
  const p = OSC_PRESETS[Number(index)]
  if (!p || c.type !== 'network') return
  c.address = p.address
  c.args = p.args
}

const props = defineProps<{ cue: Cue }>()
const show = useShowStore()
const transport = useTransportStore()

const MODES: GroupMode[] = ['timeline', 'playlist', 'startFirstEnter', 'startFirst', 'random']
const CURVES: FadeCurve[] = ['scurve', 'linear', 'parametric']

/** every cue in the workspace that can be targeted, grouped by list */
const targetOptions = computed(() =>
  show.lists.map((l) => ({
    list: l,
    cues: flattenAll(l.cues)
      .map((r) => r.cue)
      .filter((c) => c.id !== props.cue.id && acceptsTarget(c)),
  })),
)

function acceptsTarget(c: Cue): boolean {
  switch (props.cue.type) {
    case 'fade':
      return isMediaCue(c) || c.type === 'text' || c.type === 'group' || c.type === 'mic'
    case 'devamp':
    case 'load':
      return isMediaCue(c)
    default:
      return true
  }
}


// ---------- matrix fade: sized on the target (its channels × its bus's outputs) ----------
/** the target's routing (a media cue: its file's channels; a Mic cue: its input's) */
const fadeTarget = computed<{ fileChannels: number; matrix: Crosspoints; outLevels: number[]; outputs: number } | null>(() => {
  if (props.cue.type !== 'fade') return null
  const c = show.cueById(props.cue.targetId)
  const s = show.show.settings
  if (c && isMediaCue(c)) return { fileChannels: c.fileChannels, matrix: c.matrix, outLevels: c.outLevels, outputs: patchOf(s, busOf(c, show.listOfCue(c.id), s))?.outputs ?? 2 }
  if (c?.type === 'mic') {
    const list = show.listOfCue(c.id)
    const bus = c.bus !== 'auto' && isBusId(c.bus, s) ? c.bus : list && isBusId(list.bus, s) ? list.bus : QUEUE_BUS
    const channels = s.inputs.find((i) => i.id === c.input)?.channels.length ?? 1
    return { fileChannels: channels, matrix: c.matrix, outLevels: c.outLevels, outputs: patchOf(s, bus)?.outputs ?? 2 }
  }
  return null
})
const targetOutputs = computed(() => fadeTarget.value?.outputs ?? 2)
const fxFade = ref<InstanceType<typeof FadeFxEditor> | null>(null)
const geoFade = ref<InstanceType<typeof FadeGeometryEditor> | null>(null)
const fadeRows = computed(() => {
  const n = fadeTarget.value ? cueChannels(fadeTarget.value) : 2
  return n === 1 ? [t('matrix.mono')] : n === 2 ? ['L', 'R'] : Array.from({ length: n }, (_, i) => String(i + 1))
})
const fadeCols = computed(() => Array.from({ length: targetOutputs.value }, (_, i) => String(i + 1)))
/** what the fade goes to: its own crosspoints, or the target's until it has some */
const fadeMatrix = computed<Crosspoints>(() => {
  if (props.cue.type !== 'fade' || !fadeTarget.value) return []
  const m = props.cue.matrix.matrix
  return m.length ? resizeMatrix(m, fadeRows.value.length, targetOutputs.value) : cueMatrix(fadeTarget.value, targetOutputs.value)
})
const fadeLevels = computed(() => {
  const c = props.cue
  if (c.type !== 'fade') return []
  return fadeCols.value.map((_, i) => c.matrix.outLevels[i] ?? fadeTarget.value?.outLevels[i] ?? 0)
})
function setFadeMatrix(m: Crosspoints) {
  if (props.cue.type !== 'fade') return
  props.cue.matrix.matrix = m
  if (!props.cue.matrix.outLevels.length) props.cue.matrix.outLevels = fadeLevels.value
}
function setFadeLevels(l: number[]) {
  if (props.cue.type !== 'fade') return
  props.cue.matrix.outLevels = l
  if (!props.cue.matrix.matrix.length) props.cue.matrix.matrix = fadeMatrix.value
}

/** QLab "Set from target": copy the target's current/configured level */
function setFromTarget() {
  const c = props.cue
  if (c.type !== 'fade') return
  const target = show.cueById(c.targetId)
  const live = transport.runtime.currentLevel(c.targetId)
  if (live !== undefined) c.level.value = Math.round(live * 10) / 10
  else if (target && isMediaCue(target)) c.level.value = target.volume
  if (target && isMediaCue(target)) {
    c.pan.value = target.pan
    c.rate.value = target.rate
  }
  if (target?.type === 'mic') {
    if (live === undefined) c.level.value = target.volume
    c.pan.value = target.pan
  }
  const r = fadeTarget.value
  if (r) {
    c.matrix.matrix = cueMatrix(r, targetOutputs.value)
    c.matrix.outLevels = fadeCols.value.map((_, i) => r.outLevels[i] ?? 0)
  }
  fxFade.value?.setFromTarget()
  geoFade.value?.setFromTarget()
}
</script>

<template>
  <div class="insp">
    <!-- GROUP -->
    <template v-if="cue.type === 'group'">
      <div class="modes">
        <label v-for="m in MODES" :key="m" class="mode" :class="{ on: cue.mode === m }">
          <input type="radio" :value="m" v-model="cue.mode" />
          <span class="name">{{ t(`group.mode.${m}` as MessageKey) }}</span>
          <span class="muted small">{{ t(`group.modeHint.${m}` as MessageKey) }}</span>
        </label>
      </div>
      <template v-if="cue.mode === 'playlist'">
        <h4>{{ t('group.playlist') }}</h4>
        <div class="insp-grid">
          <label></label>
          <label class="check"><input type="checkbox" v-model="cue.shuffle" /> {{ t('group.shuffle') }}</label>
          <label></label>
          <label class="check"><input type="checkbox" v-model="cue.loop" /> {{ t('group.loop') }}</label>
          <label></label>
          <label class="check"><input type="checkbox" v-model="cue.crossfade" /> {{ t('group.crossfade') }}</label>
          <template v-if="cue.crossfade">
            <label>{{ t('insp.duration') }}</label>
            <TimeInput v-model="cue.crossfadeTime" />
          </template>
        </div>
      </template>
      <template v-if="cue.mode === 'timeline' && cue.children.length">
        <h4>{{ t('group.timeline') }}</h4>
        <GroupTimeline :cue="cue" />
      </template>
      <p class="muted small">{{ t('group.children', { n: cue.children.length }) }}</p>
    </template>

    <!-- TARGET (fade & transport cues) -->
    <div v-if="hasTarget(cue)" class="insp-grid">
      <label>{{ t('insp.cueTarget') }}</label>
      <select v-model="cue.targetId">
        <option value="">{{ cue.type === 'stop' || cue.type === 'pause' ? t('insp.stopEverything') : t('insp.chooseTarget') }}</option>
        <optgroup v-for="g in targetOptions" :key="g.list.id" :label="g.list.name">
          <option v-for="tg in g.cues" :key="tg.id" :value="tg.id">{{ tg.number }} · {{ tg.name }} ({{ cueTypeLabel(tg.type) }})</option>
        </optgroup>
      </select>
      <template v-if="show.targetOverride[cue.id]">
        <label></label>
        <span class="warn">{{ t('insp.targetOverridden') }}</span>
      </template>
    </div>

    <!-- FADE -->
    <template v-if="cue.type === 'fade'">
      <div class="insp-grid">
        <label>{{ t('insp.duration') }}</label>
        <TimeInput v-model="cue.duration" />
        <label>{{ t('fade.curve') }}</label>
        <select v-model="cue.curve">
          <option v-for="c in CURVES" :key="c" :value="c">{{ t(`fade.curve.${c}` as MessageKey) }}</option>
        </select>
        <template v-if="cue.curve === 'parametric'">
          <label>{{ t('fade.intensity') }}</label>
          <div class="slider">
            <input type="range" min="0" max="1" step="0.01" v-model.number="cue.intensity" />
            <span class="val">{{ Math.round(cue.intensity * 100) }}%</span>
          </div>
        </template>
        <label>{{ t('fade.mode') }}</label>
        <select v-model="cue.relative">
          <option :value="false">{{ t('fade.absolute') }}</option>
          <option :value="true">{{ t('fade.relative') }}</option>
        </select>
      </div>
      <h4>{{ t('fade.params') }}</h4>
      <div class="insp-grid">
        <label class="check"><input type="checkbox" v-model="cue.level.enabled" /> {{ t('insp.volume') }}</label>
        <div class="slider">
          <input type="range" :min="cue.relative ? -40 : -60" :max="cue.relative ? 40 : 12" step="0.5" v-model.number="cue.level.value" :disabled="!cue.level.enabled" />
          <span class="val">{{ cue.relative ? (cue.level.value > 0 ? '+' : '') + cue.level.value.toFixed(1) + ' dB' : formatDb(cue.level.value) }}</span>
        </div>
        <label class="check"><input type="checkbox" v-model="cue.pan.enabled" /> {{ t('insp.pan') }}</label>
        <div class="slider">
          <input type="range" min="-1" max="1" step="0.05" v-model.number="cue.pan.value" :disabled="!cue.pan.enabled" />
          <span class="val">{{ cue.pan.value.toFixed(2) }}</span>
        </div>
        <label class="check"><input type="checkbox" v-model="cue.rate.enabled" /> {{ t('insp.rate') }}</label>
        <input type="number" min="0.03" max="33" step="0.01" v-model.number="cue.rate.value" :disabled="!cue.rate.enabled" style="width: 80px" />
        <label class="check"><input type="checkbox" v-model="cue.opacity.enabled" /> {{ t('insp.opacity') }}</label>
        <div class="slider">
          <input type="range" min="0" max="1" step="0.01" v-model.number="cue.opacity.value" :disabled="!cue.opacity.enabled" />
          <span class="val">{{ Math.round(cue.opacity.value * 100) }}%</span>
        </div>
        <template v-if="fadeTarget">
          <label class="check"><input type="checkbox" v-model="cue.matrix.enabled" /> {{ t('matrix.title') }}</label>
          <div class="fade-matrix">
            <MatrixEditor
              :model-value="fadeMatrix"
              :levels="fadeLevels"
              :row-labels="fadeRows"
              :col-labels="fadeCols"
              :corner="t('matrix.corner')"
              :disabled="!cue.matrix.enabled"
              @update:model-value="setFadeMatrix"
              @update:levels="setFadeLevels"
            />
            <span v-if="cue.matrix.enabled && cue.relative" class="muted small">{{ t('matrix.fadeAbsolute') }}</span>
          </div>
        </template>
        <FadeGeometryEditor ref="geoFade" :cue="cue" :target="show.cueById(cue.targetId)" />
        <FadeFxEditor ref="fxFade" :cue="cue" :target="show.cueById(cue.targetId)" />
        <label></label>
        <label class="check"><input type="checkbox" v-model="cue.stopWhenDone" /> {{ t('insp.stopWhenDone') }}</label>
      </div>
      <div class="inline">
        <button :disabled="!cue.targetId" @click="setFromTarget">{{ t('fade.setFromTarget') }}</button>
      </div>
    </template>

    <!-- STOP -->
    <div v-if="cue.type === 'stop'" class="insp-grid">
      <label>Fade out</label>
      <TimeInput v-model="cue.fadeTime" />
    </div>

    <!-- LOAD -->
    <div v-if="cue.type === 'load'" class="insp-grid">
      <label>{{ t('transport.loadTime') }}</label>
      <div class="inline">
        <TimeInput v-model="cue.loadTime" :min="-86400" />
        <span class="muted small">{{ t('transport.loadTimeHint') }}</span>
      </div>
    </div>

    <!-- DEVAMP -->
    <template v-if="cue.type === 'devamp'">
      <div class="insp-grid">
        <label>{{ t('transport.devampMode') }}</label>
        <select v-model="cue.devampMode">
          <option value="slice">{{ t('transport.devampSlice') }}</option>
          <option value="cue">{{ t('transport.devampCue') }}</option>
        </select>
        <label></label>
        <label class="check"><input type="checkbox" v-model="cue.startNext" /> {{ t('transport.devampStartNext') }}</label>
        <label></label>
        <label class="check" :class="{ muted: !cue.startNext }"><input type="checkbox" v-model="cue.stopTarget" :disabled="!cue.startNext" /> {{ t('transport.devampStopTarget') }}</label>
      </div>
    </template>

    <!-- TARGET CUE -->
    <div v-if="cue.type === 'target'" class="insp-grid">
      <label>{{ t('transport.newTarget') }}</label>
      <select v-model="cue.newTargetId">
        <option value="">—</option>
        <optgroup v-for="g in targetOptions" :key="g.list.id" :label="g.list.name">
          <option v-for="tg in g.cues" :key="tg.id" :value="tg.id">{{ tg.number }} · {{ tg.name }}</option>
        </optgroup>
      </select>
    </div>

    <!-- WAIT -->
    <div v-if="cue.type === 'wait'" class="insp-grid">
      <label>{{ t('insp.duration') }}</label>
      <TimeInput v-model="cue.duration" />
    </div>

    <p v-if="hasTarget(cue) || cue.type === 'wait'" class="muted small">{{ t(`transport.hint.${cue.type}` as MessageKey) }}</p>

    <!-- TEXT -->
    <TextEditor v-if="cue.type === 'text'" :cue="cue" />

    <!-- MIDI -->
    <MidiCueEditor v-if="cue.type === 'midi'" :cue="cue" />
    <TimecodeCueEditor v-if="cue.type === 'timecode'" :cue="cue" />
    <MicCueEditor v-if="cue.type === 'mic'" :cue="cue" />

    <!-- NETWORK -->
    <template v-if="cue.type === 'network'">
      <div class="insp-grid">
        <label>{{ t('net.protocol') }}</label>
        <select v-model="cue.protocol">
          <option value="osc">OSC (UDP)</option>
          <option value="udp">{{ t('net.udp') }}</option>
          <option value="http">HTTP</option>
        </select>
        <template v-if="cue.protocol === 'osc'">
          <label>{{ t('net.preset') }}</label>
          <select value="" @change="applyOscPreset(cue, ($event.target as HTMLSelectElement).value); ($event.target as HTMLSelectElement).value = ''">
            <option value="" disabled>{{ t('net.presetPick') }}</option>
            <option v-for="(p, i) in OSC_PRESETS" :key="p.address + i" :value="i">{{ t(p.key as MessageKey) }} — {{ p.address }} {{ p.args }}</option>
          </select>
          <label>{{ t('net.host') }}</label>
          <div class="inline">
            <input v-model.trim="cue.host" style="width: 150px" />
            <span class="muted">:</span>
            <input type="number" min="1" max="65535" v-model.number="cue.port" style="width: 80px" />
          </div>
          <label>{{ t('net.address') }}</label>
          <input class="mono" v-model.trim="cue.address" placeholder="/cue/1/start" />
          <label>{{ t('net.args') }}</label>
          <input class="mono" v-model="cue.args" placeholder='1 0.5 "text"' />
        </template>
        <template v-else-if="cue.protocol === 'udp'">
          <label>{{ t('net.host') }}</label>
          <div class="inline">
            <input v-model.trim="cue.host" style="width: 150px" />
            <span class="muted">:</span>
            <input type="number" min="1" max="65535" v-model.number="cue.port" style="width: 80px" />
          </div>
          <label>{{ t('net.text') }}</label>
          <input class="mono" v-model="cue.text" placeholder="GO" spellcheck="false" />
          <label>{{ t('net.textEnd') }}</label>
          <select v-model="cue.textEnd" style="width: 150px">
            <option value="">{{ t('net.endNone') }}</option>
            <option value="cr">CR</option>
            <option value="lf">LF</option>
            <option value="crlf">CR LF</option>
          </select>
        </template>
        <template v-else>
          <label>{{ t('net.method') }}</label>
          <select v-model="cue.method">
            <option>GET</option>
            <option>POST</option>
            <option>PUT</option>
          </select>
          <label>URL</label>
          <input class="mono" v-model.trim="cue.url" placeholder="http://192.168.1.10/api/…" />
          <template v-if="cue.method !== 'GET'">
            <label>{{ t('net.body') }}</label>
            <textarea class="mono" v-model="cue.body" rows="4"></textarea>
          </template>
        </template>
      </div>
      <p class="muted small">{{ t('net.hint') }}</p>
    </template>

    <slot name="extra"></slot>
  </div>
</template>

<style scoped>
.fade-matrix {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.modes {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.mode {
  display: grid;
  grid-template-columns: 18px 1fr;
  gap: 0 6px;
  padding: 6px 8px;
  border: 1px solid var(--line);
  border-radius: 6px;
  cursor: pointer;
}
.mode.on {
  border-color: var(--accent);
  background: rgba(0, 144, 255, 0.08);
}
.mode input {
  grid-row: span 2;
}
.mode .name {
  font-weight: 600;
}
</style>
