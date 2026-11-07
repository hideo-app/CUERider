<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { Check, ChevronDown, Music, Volume2 } from 'lucide-vue-next'
import { listOutputDevices, onDeviceChange, playTestTone, type OutputDevice } from '../engine/audioEngine'
import { nativeAudio, type NativeDevice } from '../engine/nativeAudio'
import { useShowStore } from '../stores/show'
import { dawAudioDevice, dawInputDevice, DAW_SLOTS, obsAudioDevice, webAudioDevice } from '../types'
import { t } from '../i18n'

const model = defineModel<string>({ required: true })
/**
 * pick among the native engine's devices instead of the browser outputs; `bus`: the audio
 * bus it is for; `input`: capture devices and DAW tracks (audio inputs) instead of outputs
 */
const props = defineProps<{ native?: boolean; bus?: string; input?: boolean }>()

const webDevices = ref<OutputDevice[]>([])
const webDefault = ref('')
const native = nativeAudio()
const show = useShowStore()
/** the app's own devices: a bus playing into a web output's pages or an OBS source */
const virtualDevices = computed(() => {
  const s = show.show.settings
  // inputs: the tracks of the DAW carrying a CueRider Send plugin, by slot
  if (props.input)
    return Array.from({ length: DAW_SLOTS }, (_, i) => {
      const id = dawInputDevice(i + 1)
      const track = native.inputs.status.find((x) => x.device === id && x.name)?.name
      return { id, label: t('device.dawIn', { n: i + 1 }), sub: track ? t('device.dawInTrack', { name: track }) : t('device.dawInSub', { n: i + 1 }) }
    })
  return [
    ...s.webOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: webAudioDevice(o.id), label: t('device.webOutput', { name: show.targetName(o.id) }), sub: t('device.webOutputSub') })),
    ...s.obsOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: obsAudioDevice(o.id), label: t('device.obsSource', { name: show.targetName(o.id) }), sub: t('device.obsSourceSub') })),
    ...(props.bus ? [{ id: dawAudioDevice(props.bus), label: t('device.daw'), sub: t('device.dawSub') }] : []),
  ]
})
// native lists are shared by every picker: a scan in one shows in all
const devices = computed<(OutputDevice & { sub?: string })[]>(() =>
  props.native
    ? [...native.info.devices.filter((d) => !!d.input === !!props.input).map((d) => ({ id: d.id, label: d.name, sub: nativeSub(d) })), ...virtualDevices.value]
    : webDevices.value,
)
/** ASIO drivers are listed by name: channels and rate show once the driver is in use */
function nativeSub(d: NativeDevice): string {
  const st = !d.channels ? native.info.status.find((s) => s.device === d.id && s.ok) : undefined
  const ch = d.channels || st?.channels || 0
  const rate = d.rate || st?.rate || 0
  // driver type first (WASAPI / ASIO), then the format when known
  return [d.host.toUpperCase(), ch ? `${ch} ch · ${rate / 1000} kHz` : ''].filter(Boolean).join(' · ')
}
const systemDefault = computed(() => {
  if (!props.native) return webDefault.value
  const d = native.info.devices.find((x) => x.isDefault && !!x.input === !!props.input)
  return d ? `${d.host.toUpperCase()} · ${d.name}` : ''
})
const loading = ref(true)
const testing = ref<string | null>(null)
const open = ref(false)
const active = ref(0)
const root = ref<HTMLElement>()
const list = ref<HTMLElement>()

interface Option {
  id: string
  label: string
  sub: string
}

const options = computed<Option[]>(() => [
  { id: '', label: t('device.systemDefault'), sub: systemDefault.value },
  ...devices.value.map((d) => ({ id: d.id, label: d.label, sub: d.sub ?? '' })),
])

const missing = computed(() => !!model.value && !loading.value && !devices.value.some((d) => d.id === model.value))
const current = computed<Option>(() =>
  missing.value
    ? { id: model.value, label: t('device.missing'), sub: t('device.missingSub') }
    : (options.value.find((o) => o.id === model.value) ?? options.value[0]),
)

async function refresh() {
  if (props.native) {
    try {
      await native.devices()
    } catch {
      /* the list stays as it was */
    } finally {
      loading.value = false
    }
    return
  }
  const res = await listOutputDevices()
  webDevices.value = res.devices
  webDefault.value = res.systemDefault
  loading.value = false
}

async function toggle() {
  open.value = !open.value
  if (open.value) {
    active.value = Math.max(0, options.value.findIndex((o) => o.id === model.value))
    await nextTick()
    list.value?.children[active.value]?.scrollIntoView({ block: 'nearest' })
  }
}

function choose(o: Option) {
  model.value = o.id
  open.value = false
}

async function test(id: string) {
  testing.value = id
  try {
    await playTestTone(id)
  } finally {
    testing.value = null
  }
}

function onKey(e: KeyboardEvent) {
  // keep the app's global shortcuts (Space = GO…) away from the picker
  e.stopPropagation()
  if (!open.value) {
    if (['Enter', ' ', 'ArrowDown', 'ArrowUp'].includes(e.key)) {
      e.preventDefault()
      toggle()
    }
    return
  }
  const n = options.value.length
  if (e.key === 'ArrowDown') active.value = (active.value + 1) % n
  else if (e.key === 'ArrowUp') active.value = (active.value - 1 + n) % n
  else if (e.key === 'Enter' || e.key === ' ') choose(options.value[active.value])
  else if (e.key === 'Escape') open.value = false
  else return
  e.preventDefault()
  list.value?.children[active.value]?.scrollIntoView({ block: 'nearest' })
}

function onOutside(e: MouseEvent) {
  if (open.value && root.value && !root.value.contains(e.target as Node)) open.value = false
}

let off: (() => void) | null = null
onMounted(() => {
  refresh()
  off = onDeviceChange(refresh)
  document.addEventListener('mousedown', onOutside, true)
})
onBeforeUnmount(() => {
  off?.()
  document.removeEventListener('mousedown', onOutside, true)
})
</script>

<template>
  <div ref="root" class="picker" :class="{ open }">
    <button
      type="button"
      class="trigger"
      :class="{ missing }"
      aria-haspopup="listbox"
      :aria-expanded="open"
      @click="toggle"
      @keydown="onKey"
    >
      <Volume2 class="ico" :size="15" />
      <span class="text">
        <span class="name">{{ current.label }}</span>
        <span class="sub" v-if="current.sub">{{ current.sub }}</span>
      </span>
      <ChevronDown class="chev" :size="14" />
    </button>

    <div v-if="open" class="pop" role="listbox">
      <div ref="list" class="items">
        <div
          v-for="(o, i) in options"
          :key="o.id || 'default'"
          class="item"
          role="option"
          :aria-selected="o.id === model"
          :class="{ on: o.id === model, active: i === active }"
          @mouseenter="active = i"
          @click="choose(o)"
        >
          <span class="check"><Check v-if="o.id === model" :size="14" /></span>
          <span class="text">
            <span class="name">{{ o.label }}</span>
            <span class="sub" v-if="o.sub">{{ o.sub }}</span>
          </span>
          <button v-if="!native" type="button" class="test" :disabled="testing !== null" :title="t('device.testTitle')" @click.stop="test(o.id)">
            <Music :size="13" /> {{ testing === o.id ? '…' : t('device.test') }}
          </button>
        </div>
      </div>
      <div v-if="loading" class="hint">{{ t('device.searching') }}</div>
      <div v-else-if="!devices.length" class="hint">{{ t('device.noOthers') }}</div>

    </div>
  </div>
</template>

<style scoped>
.picker {
  position: relative;
  width: 100%;
}
.trigger {
  width: 100%;
  justify-content: flex-start;
  gap: 10px;
  padding: 6px 10px;
  background: var(--bg);
  text-align: left;
}
.picker.open .trigger,
.trigger:focus-visible {
  border-color: var(--accent);
  outline: none;
}
.trigger.missing {
  border-color: var(--warn);
}
.trigger.missing .name {
  color: var(--warn);
}
.ico {
  font-size: 13px;
  opacity: 0.8;
}
.text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  line-height: 1.25;
}
.name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sub {
  font-size: 11px;
  color: var(--text-2);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chev {
  color: var(--text-2);
  transition: transform 0.12s;
}
.picker.open .chev {
  transform: rotate(180deg);
}
.pop {
  position: absolute;
  top: calc(100% + 4px);
  left: 0;
  right: 0;
  z-index: 20;
  background: var(--bg-3);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.5);
  padding: 4px;
}
.items {
  max-height: 240px;
  overflow: auto;
}
.item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 5px;
  cursor: pointer;
}
.item.active {
  background: var(--bg-4);
}
.item.on .name {
  color: var(--accent);
  font-weight: 600;
}
.check {
  width: 14px;
  color: var(--accent);
  text-align: center;
  flex-shrink: 0;
}
.test {
  font-size: 11px;
  padding: 2px 8px;
  visibility: hidden;
}
.item.active .test,
.test:disabled {
  visibility: visible;
}
.hint {
  font-size: 12px;
  color: var(--text-2);
  padding: 6px 10px;
}
</style>
