<script setup lang="ts">
import BusSelect from '../BusSelect.vue'
import { Plus, X } from 'lucide-vue-next'
import { computed, watch } from 'vue'
import type { MediaCue } from '../../types'
import { mediaEnd, mediaLength } from '../../types'
import { useShowStore } from '../../stores/show'
import { isWebTarget } from '../../types'
import { TRANSITION_MODES, transitionLabel, useTransportStore } from '../../stores/transport'
import { formatDb, formatTime, isImageFile } from '../../utils/format'
import { isTauri, pickMediaFiles } from '../../platform'
import { cancel, failureOf, fetchFor, jobOfCue, webMedia } from '../../engine/webMedia'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'
import Waveform from '../Waveform.vue'
import LoudnessControl from './LoudnessControl.vue'
import MatrixEditor from '../MatrixEditor.vue'
import GeometryEditor from './GeometryEditor.vue'
import EnvelopeEditor from './EnvelopeEditor.vue'
import { busOf } from '../../stores/transport'
import { patchOf, type Crosspoints } from '../../types'
import { cueChannels, cueMatrix, isDefaultRouting } from '../../model/matrix'

const props = defineProps<{ cue: MediaCue; section: 'time' | 'levels' }>()
const show = useShowStore()
const transport = useTransportStore()

// "embedded in OBS" only exists for videos on OBS: moving the video to the window resets it
watch(
  () => props.cue.type === 'video' && show.videoTargetOf(props.cue),
  (target) => {
    if (target && !isWebTarget(target, show.show.settings) && props.cue.bus === 'embed') props.cue.bus = 'auto'
  },
)

const effectiveTransition = computed(() => (props.cue.transition !== 'default' ? props.cue.transition : show.show.settings.transition))
const fileEnd = computed(() => mediaEnd(props.cue))
const effectiveLength = computed(() => mediaLength(props.cue))
/** a Video cue on a still picture: no sound, no clock; `endAt` = how long it shows */
const still = computed(() => props.cue.type === 'video' && isImageFile(props.cue.file))
const infinite = computed({
  get: () => props.cue.playCount === 0,
  set: (v: boolean) => (props.cue.playCount = v ? 0 : 1),
})

// ---------- crosspoint matrix: file channels → outputs of the bus's patch ----------
/** the bus the cue plays on, and that bus's patch (none: the sound stays inside OBS) */
const patch = computed(() => {
  if (props.cue.bus === 'embed') return null
  const s = show.show.settings
  return patchOf(s, busOf(props.cue, show.listOfCue(props.cue.id), s)) ?? null
})
const outputs = computed(() => patch.value?.outputs ?? 2)
/** names of the file's channels: L / R for stereo, numbers otherwise */
const rowLabels = computed(() => {
  const n = cueChannels(props.cue)
  if (n === 1) return [t('matrix.mono')]
  if (n === 2) return ['L', 'R']
  return Array.from({ length: n }, (_, i) => String(i + 1))
})
const colLabels = computed(() => Array.from({ length: outputs.value }, (_, i) => String(i + 1)))
const shownMatrix = computed(() => cueMatrix(props.cue, outputs.value))
const shownLevels = computed(() => colLabels.value.map((_, i) => props.cue.outLevels[i] ?? 0))
function setMatrix(m: Crosspoints) {
  props.cue.matrix = m
}
function setLevels(l: number[]) {
  props.cue.outLevels = l
}
function resetMatrix() {
  props.cue.matrix = []
  props.cue.outLevels = []
}
// channels not known yet (older shows): ask the file
watch(
  () => props.cue.file,
  () => {
    if (!props.cue.fileChannels) show.probeChannels(props.cue)
  },
  { immediate: true },
)

async function replaceFile() {
  const [f] = await pickMediaFiles(props.cue.type, false)
  if (!f) return
  // a file of the computer: no longer the web page's
  delete props.cue.webSource
  show.setCueFile(props.cue, f)
}

// ---------- downloaded from a web page ----------
const web = computed(() => props.cue.webSource)
const job = computed(() => jobOfCue(props.cue))
const webError = computed(() => failureOf(props.cue))
const webMissing = computed(() => !!web.value && (!props.cue.file || show.missingFiles.has(props.cue.file)))
function fromLink() {
  webMedia.dialog = { text: web.value?.url ?? '', cueId: props.cue.id }
}


function addSlice() {
  const s = props.cue.slices
  const last = s.length ? s[s.length - 1].time : props.cue.startAt
  const time = Math.min(fileEnd.value - 0.05, last + Math.max(1, (fileEnd.value - last) / 2))
  s.push({ time: Math.round(time * 100) / 100, playCount: 1 })
}

function sortSlices() {
  props.cue.slices.sort((a, b) => a.time - b.time)
}
</script>

<template>
  <div class="insp">
    <template v-if="section === 'time'">
      <div class="file-row">
        <div class="file-name" :title="cue.file">{{ cue.fileName || t('insp.noFile') }}</div>
        <button @click="replaceFile">{{ t('common.choose') }}</button>
        <button v-if="isTauri" @click="fromLink" :title="t('web.fromLinkHint')">{{ t('web.fromLink') }}</button>
      </div>
      <div v-if="web" class="web-row small">
        <span class="muted">{{ web.site || t('web.page') }}</span>
        <span class="web-url" :title="web.url">{{ web.title || web.url }}</span>
        <template v-if="job">
          <span class="mono">{{ job.state === 'queued' ? t('web.queued') : t('web.downloading', { p: job.percent.toFixed(0) }) }}</span>
          <button @click="cancel(job)">{{ t('common.cancel') }}</button>
        </template>
        <template v-else>
          <span v-if="web.ephemeral" class="warn" :title="t('web.ephemeralHint')">{{ t('web.ephemeralTag') }}</span>
          <button v-if="webMissing || webError" @click="fetchFor(show, cue)">{{ t('web.downloadAgain') }}</button>
        </template>
      </div>
      <div v-if="web && webError && !job" class="warn small web-error">{{ webError }}</div>
      <div v-if="still" class="insp-grid">
        <label>{{ t('insp.stillDuration') }}</label>
        <div class="inline"><TimeInput v-model="cue.endAt" /><span class="muted small">{{ t('insp.stillDurationHint') }}</span></div>
        <label>Fade in</label>
        <TimeInput v-model="cue.fadeIn" />
        <label>Fade out</label>
        <TimeInput v-model="cue.fadeOut" />
      </div>
      <template v-else>
      <div class="muted small" v-if="cue.fileDuration">
        {{ t('insp.fileDuration') }} <span class="mono">{{ formatTime(cue.fileDuration) }}</span> · {{ t('insp.inUse') }}
        <span class="mono">{{ formatTime(effectiveLength) }}</span>
      </div>
      <Waveform v-if="cue.file" :cue="cue" :editable="show.canEdit" />
      <div class="insp-grid">
        <label>{{ t('insp.start') }}</label>
        <TimeInput v-model="cue.startAt" />
        <label>{{ t('insp.end') }}</label>
        <div class="inline"><TimeInput v-model="cue.endAt" /><span class="muted small">{{ t('insp.endHint') }}</span></div>
        <label>Fade in</label>
        <TimeInput v-model="cue.fadeIn" />
        <label>Fade out</label>
        <TimeInput v-model="cue.fadeOut" />
        <template v-if="cue.type === 'video'">
          <label></label>
          <label class="check" :title="t('insp.fadePictureHint')"><input type="checkbox" v-model="cue.fadePicture" /> {{ t('insp.fadePicture') }}</label>
        </template>
        <label>{{ t('insp.playCount') }}</label>
        <div class="inline">
          <input type="number" min="1" max="999" :disabled="infinite" :value="cue.playCount || 1" @change="cue.playCount = Math.max(1, +($event.target as HTMLInputElement).value)" style="width: 70px" />
          <label class="check"><input type="checkbox" v-model="infinite" /> {{ t('insp.infiniteLoop') }}</label>
        </div>
        <label>{{ t('insp.rate') }}</label>
        <div class="inline">
          <input type="number" min="0.03" max="33" step="0.01" v-model.number="cue.rate" style="width: 80px" />
          <label class="check"><input type="checkbox" v-model="cue.preservePitch" /> {{ t('insp.preservePitch') }}</label>
        </div>
      </div>

      <h4>{{ t('insp.slices') }}</h4>
      <p class="muted small">{{ t('insp.slicesHint') }}</p>
      <table v-if="cue.slices.length" class="slices">
        <thead>
          <tr>
            <th>{{ t('insp.sliceFrom') }}</th>
            <th>{{ t('insp.slicePlays') }}</th>
            <th></th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <td class="mono">{{ formatTime(cue.startAt) }}</td>
            <td><input type="number" min="-1" max="999" v-model.number="cue.firstSlicePlayCount" /></td>
            <td></td>
          </tr>
          <tr v-for="(s, i) in cue.slices" :key="i">
            <td><TimeInput v-model="s.time" @update:model-value="sortSlices" /></td>
            <td><input type="number" min="-1" max="999" v-model.number="s.playCount" /></td>
            <td><button class="icon del" :aria-label="t('insp.removeSlice', { n: i + 1 })" :title="t('insp.removeSlice', { n: i + 1 })" @click="cue.slices.splice(i, 1)"><X :size="13" /></button></td>
          </tr>
        </tbody>
      </table>
      <div class="inline">
        <button @click="addSlice" :disabled="!cue.fileDuration"><Plus :size="14" /> {{ t('insp.addSlice') }}</button>
        <span class="muted small">{{ t('insp.slicePlaysHint') }}</span>
      </div>

      <h4>{{ t('env.title') }}</h4>
      <EnvelopeEditor :cue="cue" />
      </template>
    </template>

    <template v-else>
      <!-- a video: where the picture goes first, then its sound -->
      <template v-if="cue.type === 'video'">
        <h4>{{ t('insp.sectionVideo') }}</h4>
        <div class="insp-grid">
          <label>{{ t('insp.target') }}</label>
          <select v-model="cue.target">
            <option value="auto">{{ show.autoTargetLabel(show.listOfCue(cue.id)) }}</option>
            <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
          </select>
          <label>{{ t('insp.fit') }}</label>
          <select v-model="cue.fit">
            <option value="contain">{{ t('insp.fitContain') }}</option>
            <option value="cover">{{ t('insp.fitCover') }}</option>
            <option value="fill">{{ t('insp.fitFill') }}</option>
          </select>
          <label>{{ t('insp.opacity') }}</label>
          <div class="slider">
            <input type="range" min="0" max="1" step="0.01" v-model.number="cue.opacity" />
            <span class="val">{{ Math.round(cue.opacity * 100) }}%</span>
          </div>
          <template v-if="!still">
            <label></label>
            <label class="check"><input type="checkbox" v-model="cue.holdLastFrame" /> {{ t('insp.holdLastFrame') }}</label>
          </template>
          <label>{{ t('geo.title') }}</label>
          <GeometryEditor :target="cue" crop @change="transport.cueGeometryChanged(cue)" />
        </div>
        <h4 v-if="!still">{{ t('insp.sectionAudio') }}</h4>
      </template>
      <!-- the sound: where it goes, then how loud and where in the stereo image -->
      <div v-if="!still" class="insp-grid">
        <label>{{ t('insp.output') }}</label>
        <div class="out-col">
          <BusSelect
            v-model="cue.bus"
            :auto-label="cue.type === 'video' && isWebTarget(show.videoTargetOf(cue), show.show.settings) ? t('insp.outputAutoObs') : t('insp.outputAuto')"
            :embed-label="cue.type === 'video' && isWebTarget(show.videoTargetOf(cue), show.show.settings) ? t('insp.outputEmbed') : undefined"
          />
          <span v-if="cue.type === 'video' && isWebTarget(show.videoTargetOf(cue), show.show.settings) && cue.bus !== 'auto' && cue.bus !== 'embed'" class="muted small">{{ t('insp.outputObsBusHint') }}</span>
        </div>
        <label>{{ t('insp.volume') }}</label>
        <div class="slider">
          <input type="range" min="-60" max="12" step="0.5" v-model.number="cue.volume" @dblclick="cue.volume = 0" />
          <span class="val">{{ formatDb(cue.volume) }}</span>
        </div>
        <label>{{ t('insp.trim') }}</label>
        <div class="slider">
          <input type="range" min="-24" max="12" step="0.5" v-model.number="cue.trim" @dblclick="cue.trim = 0" />
          <span class="val">{{ formatDb(cue.trim) }}</span>
        </div>
        <LoudnessControl :cues="[cue]" />
        <template v-if="outputs === 2">
          <label>{{ t('insp.pan') }}</label>
          <div class="slider">
            <input type="range" min="-1" max="1" step="0.05" v-model.number="cue.pan" @dblclick="cue.pan = 0" />
            <span class="val">{{ cue.pan === 0 ? 'C' : cue.pan < 0 ? `L${Math.round(-cue.pan * 100)}` : `R${Math.round(cue.pan * 100)}` }}</span>
          </div>
        </template>
        <template v-if="patch">
          <label>{{ t('matrix.title') }}</label>
          <div class="matrix-col">
            <MatrixEditor
              :model-value="shownMatrix"
              :levels="shownLevels"
              :row-labels="rowLabels"
              :col-labels="colLabels"
              :corner="t('matrix.corner')"
              @update:model-value="setMatrix"
              @update:levels="setLevels"
              :gangs="cue.outGangs ?? []"
              @update:gangs="cue.outGangs = $event"
            />
            <div class="matrix-foot">
              <span class="muted small">{{ t('matrix.cueHint', { patch: show.patchName(patch.id), n: outputs }) }}</span>
              <button v-if="!isDefaultRouting(cue)" type="button" @click="resetMatrix">{{ t('matrix.reset') }}</button>
            </div>
          </div>
        </template>
      </div>
      <!-- what happens to the media already playing when this one starts -->
      <h4>{{ t('insp.sectionGo') }}</h4>
      <div class="insp-grid">
        <label>{{ t('insp.transition') }}</label>
        <select v-model="cue.transition">
          <option value="default">{{ t('insp.transitionDefault', { mode: transitionLabel(show.show.settings.transition) }) }}</option>
          <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
        </select>
        <template v-if="effectiveTransition === 'crossfade' || effectiveTransition === 'fadeout'">
          <label>{{ t('insp.transitionTime') }}</label>
          <div class="inline">
            <TimeInput v-model="cue.transitionTime" />
            <span class="muted small">{{ t('insp.transitionTimeHint', { time: formatTime(show.show.settings.transitionTime) }) }}</span>
          </div>
        </template>
      </div>
    </template>
  </div>
</template>

<style scoped>
.matrix-col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.matrix-foot {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
/* same colors as button.danger: the × deletes the slice */
.slices .del:hover:not(:disabled) {
  color: #ffb3b5;
  border-color: #6b2a2e;
}
.out-col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.out-col select {
  width: 100%;
}
.file-row {
  display: flex;
  gap: 8px;
  align-items: center;
}
.file-name {
  flex: 1;
  padding: 5px 8px;
  border-radius: var(--radius);
  background: var(--bg);
  border: 1px solid var(--line);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.slices {
  width: 100%;
  border-collapse: collapse;
}
.slices th {
  text-align: left;
  font-weight: 500;
  font-size: 11px;
  color: var(--text-3);
}
.slices td {
  padding: 2px 4px 2px 0;
}
.slices input[type='number'] {
  width: 70px;
}
.web-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: -2px 0 8px;
}
.web-url {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.web-row .warn,
.web-error {
  color: var(--warn);
}
.web-error {
  margin: -4px 0 8px;
  overflow-wrap: anywhere;
}
</style>
