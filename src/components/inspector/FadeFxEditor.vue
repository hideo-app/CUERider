<script setup lang="ts">
// A Fade cue's effect parameters: which parameter of which effect, and the value it goes to.
// The effects can be the target cue's, or a bus's / an input's (those fade once, whatever
// is playing). Built-in effects by key, CLAP plugins by their parameter id.
import { computed, onMounted, watch } from 'vue'
import { Plus, Trash2 } from 'lucide-vue-next'
import type { Cue, FadeCue, FxFadeTarget, FxSlot } from '../../types'
import { busIds, isMediaCue } from '../../types'
import { FX_PARAMS, formatFx, fxValue, paramDef, type FxParamDef } from '../../model/effects'
import { fx, fxRefreshInfo, visibleParams } from '../../engine/effects'
import { useShowStore } from '../../stores/show'
import { t, type MessageKey } from '../../i18n'

const props = defineProps<{ cue: FadeCue; target: Cue | null }>()
const show = useShowStore()

/** a chain the fade can reach: its owner ('' = the target cue), name, slots */
interface ChainRef {
  owner: string
  /** the owner as the engine knows it (fx info) */
  key: string
  label: string
  list: FxSlot[]
}
const chains = computed<ChainRef[]>(() => {
  const out: ChainRef[] = []
  const c = props.target
  if (c && (isMediaCue(c) || c.type === 'mic') && c.effects?.length) out.push({ owner: '', key: `cue:${c.id}`, label: `${c.number || '—'} · ${c.name}`, list: c.effects })
  const s = show.show.settings
  for (const id of busIds(s)) {
    const list = s.buses[id]?.effects
    if (list?.length) out.push({ owner: `bus:${id}`, key: `bus:${id}`, label: t('fx.fadeBus', { name: show.busName(id) }), list })
  }
  for (const i of s.inputs) if (i.effects?.length) out.push({ owner: `input:${i.id}`, key: `input:${i.id}`, label: t('fx.fadeInput', { name: show.inputName(i.id) }), list: i.effects })
  return out
})

const chainOf = (tg: FxFadeTarget) => chains.value.find((c) => c.owner === (tg.owner ?? ''))
const slotOf = (tg: FxFadeTarget) => chainOf(tg)?.list.find((x) => x.id === tg.slot)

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
function choices(tg: FxFadeTarget): Choice[] {
  const s = slotOf(tg)
  if (!s) return []
  if (s.kind !== 'clap') return FX_PARAMS[s.kind].filter((d) => d.unit !== 'on').map((d) => ({ key: d.key, label: paramLabel(d.key), def: d, min: d.min, max: d.max, step: d.step }))
  return visibleParams(fx.info[chainOf(tg)!.key]?.[s.id]).map((p) => ({ key: String(p.id), label: p.name, min: p.min, max: p.max, step: (p.max - p.min) / 1000 }))
}
/** a built-in parameter's name (an EQ band's: band · frequency / gain / Q) */
function paramLabel(key: string): string {
  const m = /^(hp|ls|p\d|hs|lp)(Freq|Gain|Q)$/.exec(key)
  if (!m) return t(`fx.p.${key}` as MessageKey)
  const band = m[1].startsWith('p') ? t('fx.band.peak', { n: Number(m[1].slice(1)) }) : t(`fx.band.${m[1]}` as MessageKey)
  const what = m[2] === 'Freq' ? t('fx.eq.freq') : m[2] === 'Gain' ? t('fx.eq.gain') : 'Q'
  return `${band} · ${what}`
}
function choiceOf(tg: FxFadeTarget): Choice | undefined {
  return choices(tg).find((c) => c.key === tg.param)
}
function shown(tg: FxFadeTarget): string {
  const c = choiceOf(tg)
  return c?.def ? formatFx(tg.value, c.def.unit) : String(Number(tg.value.toFixed(3)))
}

/** where a parameter is now (its chain's own value) */
function current(tg: FxFadeTarget): number {
  const s = slotOf(tg)
  if (!s) return 0
  if (s.kind !== 'clap') return fxValue(s, tg.param)
  const v = s.params[tg.param]
  return typeof v === 'number' ? v : (fx.info[chainOf(tg)!.key]?.[s.id]?.params.find((p) => String(p.id) === tg.param)?.value ?? 0)
}

function add() {
  const c = chains.value[0]
  const s = c?.list[0]
  if (!c || !s) return
  const tg: FxFadeTarget = { ...(c.owner ? { owner: c.owner } : {}), slot: s.id, param: '', value: 0 }
  tg.param = choices(tg)[0]?.key ?? ''
  tg.value = current(tg)
  props.cue.effects.targets.push(tg)
  props.cue.effects.enabled = true
}
/** "owner|slot" of the select */
function changeSlot(i: number, v: string) {
  const tg = props.cue.effects.targets[i]
  const [owner, slot] = v.split('|')
  if (owner) tg.owner = owner
  else delete tg.owner
  tg.slot = slot
  tg.param = choices(tg)[0]?.key ?? ''
  tg.value = current(tg)
}
function changeParam(i: number, key: string) {
  const tg = props.cue.effects.targets[i]
  tg.param = key
  tg.value = current(tg)
}

// log sliders for frequencies and times
const toLog = (v: number, d: FxParamDef) => (Math.log(Math.max(v, d.min) / d.min) / Math.log(d.max / d.min)) * 1000
const fromLog = (x: number, d: FxParamDef) => d.min * Math.pow(d.max / d.min, x / 1000)
function sliderAttrs(tg: FxFadeTarget) {
  const c = choiceOf(tg)
  if (c?.def?.log) return { min: 0, max: 1000, step: 1 }
  return { min: c?.min ?? 0, max: c?.max ?? 1, step: c?.step ?? 0.01 }
}
function sliderValue(tg: FxFadeTarget) {
  const d = choiceOf(tg)?.def
  return d?.log ? toLog(tg.value, d) : tg.value
}
function onSlider(i: number, raw: number) {
  const tg = props.cue.effects.targets[i]
  const d = paramDef(slotOf(tg)?.kind ?? 'clap', tg.param)
  tg.value = d?.log ? Math.round(fromLog(raw, d) * 100) / 100 : raw
}

/** the values the chains have now (Fade's "set from target") */
function setFromTarget() {
  for (const tg of props.cue.effects.targets) tg.value = current(tg)
}
defineExpose({ setFromTarget })

function refresh() {
  for (const c of chains.value) if (c.list.some((s) => s.kind === 'clap')) void fxRefreshInfo(c.key)
}
onMounted(refresh)
watch(() => chains.value.map((c) => c.key).join(), refresh)
</script>

<template>
  <template v-if="chains.length">
    <label class="check"><input type="checkbox" v-model="cue.effects.enabled" /> {{ t('insp.tab.effects') }}</label>
    <div class="fx-fades">
      <div v-for="(tg, i) in cue.effects.targets" :key="i" class="row" :class="{ off: !cue.effects.enabled }">
        <select :value="`${tg.owner ?? ''}|${tg.slot}`" :disabled="!cue.effects.enabled" @change="changeSlot(i, ($event.target as HTMLSelectElement).value)">
          <optgroup v-for="c in chains" :key="c.owner" :label="c.label">
            <option v-for="(s, si) in c.list" :key="s.id" :value="`${c.owner}|${s.id}`">{{ slotLabel(s, si) }}</option>
          </optgroup>
          <option v-if="!slotOf(tg)" :value="`${tg.owner ?? ''}|${tg.slot}`">{{ t('fx.fadeMissing') }}</option>
        </select>
        <select :value="tg.param" :disabled="!cue.effects.enabled" @change="changeParam(i, ($event.target as HTMLSelectElement).value)">
          <option v-for="c in choices(tg)" :key="c.key" :value="c.key">{{ c.label }}</option>
          <option v-if="!choiceOf(tg)" :value="tg.param">#{{ tg.param }}</option>
        </select>
        <input type="range" v-bind="sliderAttrs(tg)" :value="sliderValue(tg)" :disabled="!cue.effects.enabled" @input="onSlider(i, Number(($event.target as HTMLInputElement).value))" />
        <span class="val mono">{{ shown(tg) }}</span>
        <button type="button" class="icon" :title="t('fx.fadeRemove')" :aria-label="t('fx.fadeRemove')" @click="cue.effects.targets.splice(i, 1)"><Trash2 :size="13" /></button>
      </div>
      <div class="row">
        <button type="button" class="small-btn" @click="add"><Plus :size="13" /> {{ t('fx.fadeAdd') }}</button>
        <span v-if="chains.some((c) => c.list.some((s) => s.kind === 'clap' && !fx.info[c.key]?.[s.id]))" class="muted small">{{ t('fx.fadeClapHint') }}</span>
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
