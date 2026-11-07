<script setup lang="ts">
// A Fade cue's effect parameters: which parameter of which effect of the target, and the
// value it goes to (built-in effects by key, CLAP plugins by their parameter id).
import { computed, onMounted, watch } from 'vue'
import { Plus, Trash2 } from 'lucide-vue-next'
import type { Cue, FadeCue, FxSlot } from '../../types'
import { isMediaCue } from '../../types'
import { FX_PARAMS, formatFx, fxValue, paramDef, type FxParamDef } from '../../model/effects'
import { fx, fxRefreshInfo, visibleParams } from '../../engine/effects'
import { t, type MessageKey } from '../../i18n'

const props = defineProps<{ cue: FadeCue; target: Cue | null }>()

const chain = computed<FxSlot[]>(() => {
  const c = props.target
  return c && (isMediaCue(c) || c.type === 'mic') ? (c.effects ?? []) : []
})
const owner = computed(() => (props.target ? `cue:${props.target.id}` : ''))

function slotLabel(s: FxSlot, i: number): string {
  return `${i + 1}. ${s.kind === 'clap' ? (s.clap?.name ?? 'CLAP') : t(`fx.kind.${s.kind}` as MessageKey)}`
}

/** the parameters a slot offers: built-in definitions, or what the plugin said it has */
interface Choice {
  key: string
  label: string
  def?: FxParamDef
  min: number
  max: number
  step: number
}
function choices(slotId: string): Choice[] {
  const s = chain.value.find((x) => x.id === slotId)
  if (!s) return []
  if (s.kind !== 'clap') return FX_PARAMS[s.kind].filter((d) => d.unit !== 'on').map((d) => ({ key: d.key, label: paramLabel(d.key), def: d, min: d.min, max: d.max, step: d.step }))
  return visibleParams(fx.info[owner.value]?.[s.id]).map((p) => ({ key: String(p.id), label: p.name, min: p.min, max: p.max, step: (p.max - p.min) / 1000 }))
}
/** a built-in parameter's name (an EQ band's: band · frequency / gain / Q) */
function paramLabel(key: string): string {
  const m = /^(hp|ls|p\d|hs|lp)(Freq|Gain|Q)$/.exec(key)
  if (!m) return t(`fx.p.${key}` as MessageKey)
  const band = m[1].startsWith('p') ? t('fx.band.peak', { n: Number(m[1].slice(1)) }) : t(`fx.band.${m[1]}` as MessageKey)
  const what = m[2] === 'Freq' ? t('fx.eq.freq') : m[2] === 'Gain' ? t('fx.eq.gain') : 'Q'
  return `${band} · ${what}`
}
function choiceOf(slotId: string, key: string): Choice | undefined {
  return choices(slotId).find((c) => c.key === key)
}
function shown(slotId: string, key: string, v: number): string {
  const c = choiceOf(slotId, key)
  return c?.def ? formatFx(v, c.def.unit) : String(Number(v.toFixed(3)))
}

/** where a parameter is now (the target's own value) */
function current(slotId: string, key: string): number {
  const s = chain.value.find((x) => x.id === slotId)
  if (!s) return 0
  if (s.kind !== 'clap') return fxValue(s, key)
  const v = s.params[key]
  return typeof v === 'number' ? v : (fx.info[owner.value]?.[s.id]?.params.find((p) => String(p.id) === key)?.value ?? 0)
}

function add() {
  const s = chain.value[0]
  if (!s) return
  const key = choices(s.id)[0]?.key
  if (!key) return
  props.cue.effects.targets.push({ slot: s.id, param: key, value: current(s.id, key) })
  props.cue.effects.enabled = true
}
function changeSlot(i: number, slotId: string) {
  const tg = props.cue.effects.targets[i]
  tg.slot = slotId
  const key = choices(slotId)[0]?.key ?? ''
  tg.param = key
  tg.value = current(slotId, key)
}
function changeParam(i: number, key: string) {
  const tg = props.cue.effects.targets[i]
  tg.param = key
  tg.value = current(tg.slot, key)
}

// log sliders for frequencies and times
const toLog = (v: number, d: FxParamDef) => (Math.log(Math.max(v, d.min) / d.min) / Math.log(d.max / d.min)) * 1000
const fromLog = (x: number, d: FxParamDef) => d.min * Math.pow(d.max / d.min, x / 1000)
function sliderAttrs(slotId: string, key: string) {
  const c = choiceOf(slotId, key)
  if (c?.def?.log) return { min: 0, max: 1000, step: 1 }
  return { min: c?.min ?? 0, max: c?.max ?? 1, step: c?.step ?? 0.01 }
}
function sliderValue(slotId: string, key: string, v: number) {
  const d = choiceOf(slotId, key)?.def
  return d?.log ? toLog(v, d) : v
}
function onSlider(i: number, raw: number) {
  const tg = props.cue.effects.targets[i]
  const d = paramDef(chain.value.find((x) => x.id === tg.slot)?.kind ?? 'clap', tg.param)
  tg.value = d?.log ? Math.round(fromLog(raw, d) * 100) / 100 : raw
}

/** the values the target has now (Fade's "set from target") */
function setFromTarget() {
  for (const tg of props.cue.effects.targets) tg.value = current(tg.slot, tg.param)
}
defineExpose({ setFromTarget })

onMounted(() => {
  if (owner.value && chain.value.some((s) => s.kind === 'clap')) void fxRefreshInfo(owner.value)
})
watch(owner, (o) => {
  if (o && chain.value.some((s) => s.kind === 'clap')) void fxRefreshInfo(o)
})
</script>

<template>
  <template v-if="chain.length">
    <label class="check"><input type="checkbox" v-model="cue.effects.enabled" /> {{ t('insp.tab.effects') }}</label>
    <div class="fx-fades">
      <div v-for="(tg, i) in cue.effects.targets" :key="i" class="row" :class="{ off: !cue.effects.enabled }">
        <select :value="tg.slot" :disabled="!cue.effects.enabled" @change="changeSlot(i, ($event.target as HTMLSelectElement).value)">
          <option v-for="(s, si) in chain" :key="s.id" :value="s.id">{{ slotLabel(s, si) }}</option>
          <option v-if="!chain.some((s) => s.id === tg.slot)" :value="tg.slot">{{ t('fx.fadeMissing') }}</option>
        </select>
        <select :value="tg.param" :disabled="!cue.effects.enabled" @change="changeParam(i, ($event.target as HTMLSelectElement).value)">
          <option v-for="c in choices(tg.slot)" :key="c.key" :value="c.key">{{ c.label }}</option>
          <option v-if="!choiceOf(tg.slot, tg.param)" :value="tg.param">#{{ tg.param }}</option>
        </select>
        <input
          type="range"
          v-bind="sliderAttrs(tg.slot, tg.param)"
          :value="sliderValue(tg.slot, tg.param, tg.value)"
          :disabled="!cue.effects.enabled"
          @input="onSlider(i, Number(($event.target as HTMLInputElement).value))"
        />
        <span class="val mono">{{ shown(tg.slot, tg.param, tg.value) }}</span>
        <button type="button" class="icon" :title="t('fx.fadeRemove')" :aria-label="t('fx.fadeRemove')" @click="cue.effects.targets.splice(i, 1)"><Trash2 :size="13" /></button>
      </div>
      <div class="row">
        <button type="button" class="small-btn" @click="add"><Plus :size="13" /> {{ t('fx.fadeAdd') }}</button>
        <span v-if="chain.some((s) => s.kind === 'clap' && !fx.info[owner]?.[s.id])" class="muted small">{{ t('fx.fadeClapHint') }}</span>
      </div>
    </div>
  </template>
</template>

<style scoped>
.fx-fades {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.row {
  display: grid;
  grid-template-columns: minmax(90px, 1fr) minmax(90px, 1fr) minmax(80px, 1.2fr) 70px 24px;
  gap: 6px;
  align-items: center;
}
.row:last-child {
  display: flex;
}
.row.off {
  opacity: 0.6;
}
.val {
  font-size: 11px;
  color: var(--text-2);
}
</style>
