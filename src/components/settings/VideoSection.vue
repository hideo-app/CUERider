<script setup lang="ts">
// Settings → Video: the outputs (windows, NDI, OBS, web pages), defaults, hardware decoding.
import { computed, onMounted, ref } from 'vue'
import { Plus, Trash2 } from 'lucide-vue-next'
import { useShowStore } from '../../stores/show'
import { videoBridge } from '../../engine/videoBridge'
import { isTauri, tauriInvoke } from '../../platform'
import { t } from '../../i18n'
import { isWebTarget, NDI_RATES, NDI_SIZES, type NdiOutput } from '../../types'
import { videoFpsLabel } from '../../utils/format'
import BusSelect from '../BusSelect.vue'
import type { PluginStatus } from './shared'

const show = useShowStore()
// followed: the show can be replaced while the settings are open (open, undo)
const s = computed(() => show.show.settings)

const bridge = videoBridge()
// bridge.version is bumped when an output connects / leaves: URLs and dots read it to refresh
function webUrl(id: string): string {
  void bridge.version.value
  return bridge.webUrl(id)
}
function webConnected(id: string): boolean {
  void bridge.version.value
  return !!bridge.ready[id]
}
const copied = ref('')
async function copyUrl(id: string) {
  await navigator.clipboard.writeText(webUrl(id))
  copied.value = id
  setTimeout(() => (copied.value = ''), 1500)
}

/** every video bus in one table: windows, NDI, OBS, web */
const videoRows = computed(() => {
  const st = s.value
  return [
    ...st.windowOutputs.map((o, i) => ({ kind: 'window' as const, o, placeholder: i === 0 ? t('insp.targetWindow') : t('out.windowN', { n: i + 1 }) })),
    ...st.ndiOutputs.map((o, i) => ({ kind: 'ndi' as const, o, placeholder: t('out.ndiN', { n: i + 1 }) })),
    ...st.obsOutputs.map((o, i) => ({ kind: 'obs' as const, o, placeholder: t('out.obsN', { n: i + 1 }) })),
    ...st.webOutputs.map((o, i) => ({ kind: 'web' as const, o, placeholder: t('webOut.default', { n: i + 1 }) })),
  ]
})

/** NDI: '' = runtime there, else what is missing */
const ndiRuntime = ref('')
/** the CueRider OBS plugin: in the app, installed into OBS from here */
const plugin = ref<PluginStatus | null>(null)
const installing = ref(false)
const pluginError = ref('')
const pluginLine = computed(() => {
  const p = plugin.value
  if (!p) return ''
  if (pluginError.value) return pluginError.value
  if (!p.available) return t('settings.obsPluginMissing')
  if (p.current) return t('settings.obsPluginOk')
  if (p.installed) return t('settings.obsPluginOld')
  return p.obsFound ? t('settings.obsPluginNotInstalled') : t('settings.obsNotFound')
})
async function installPlugin() {
  installing.value = true
  pluginError.value = ''
  try {
    plugin.value = await tauriInvoke<PluginStatus>('obs_plugin_install')
  } catch (e) {
    pluginError.value = String((e as Error)?.message ?? e)
  } finally {
    installing.value = false
  }
}

function setNdiSize(o: { width: number; height: number }, v: string) {
  const [w, h] = v.split('x').map(Number)
  o.width = w
  o.height = h
}
function ndiState(id: string) {
  void bridge.version.value
  return bridge.ndi[id]
}
function ndiLabel(id: string): string {
  const st = ndiState(id)
  if (!st) return ''
  if (st.error) return st.error
  return st.receivers ? t('outputMenu.receivers', { n: st.receivers }) : t('outputMenu.noReceivers')
}

/** the graphics card hardware decoding uses ('' = none) */
const gpu = ref<string | null>(null)

function identify() {
  const names: Record<string, string> = {}
  for (const o of show.videoOutputs) if (o.on) names[o.id] = o.name
  bridge.post({ t: 'identify', text: show.show.name, names })
}

// what this section shows from the app, asked for when it opens
onMounted(() => {
  if (!isTauri) return
  tauriInvoke<string>('video_ndi_runtime')
    .then((e) => (ndiRuntime.value = e))
    .catch(() => {})
  tauriInvoke<PluginStatus>('obs_plugin_status')
    .then((p) => (plugin.value = p))
    .catch(() => {})
  tauriInvoke<string>('video_hardware')
    .then((name) => (gpu.value = name))
    .catch(() => (gpu.value = ''))
})
</script>

<template>
  <div class="sec">
    <section class="group">
      <h4 class="group-head">{{ t('settings.grp.videoOutputs') }}</h4>
      <div class="tbl tbl-video">
        <span class="th"></span>
        <span class="th">{{ t('settings.busKind') }}</span>
        <span class="th">{{ t('settings.busName') }}</span>
        <span class="th">{{ t('settings.busDetails') }}</span>
        <span class="th">{{ t('settings.status') }}</span>
        <span class="th"></span>
        <div v-for="r in videoRows" :key="r.o.id" class="tr">
          <input type="checkbox" class="on-off" :checked="r.o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="r.o.enabled = ($event.target as HTMLInputElement).checked" />
          <span class="kind" :class="{ off: r.o.enabled === false }">{{ t(`settings.kind.${r.kind}`) }}</span>
          <input v-model="r.o.name" class="cell-name" :class="{ off: r.o.enabled === false }" :placeholder="r.placeholder" :aria-label="t('settings.outputName')" />
          <div class="details" :class="{ off: r.o.enabled === false }">
            <span v-if="r.kind === 'window'"></span>
            <template v-else-if="r.kind === 'ndi' || r.kind === 'obs'">
              <select :value="`${(r.o as NdiOutput).width}x${(r.o as NdiOutput).height}`" :aria-label="t('settings.ndiSize')" @change="setNdiSize(r.o as NdiOutput, ($event.target as HTMLSelectElement).value)">
                <option v-for="[w, h] in NDI_SIZES" :key="w" :value="`${w}x${h}`">{{ w }}×{{ h }}</option>
              </select>
              <select v-model.number="(r.o as NdiOutput).fps" :aria-label="t('settings.ndiFps')">
                <option v-for="f in r.kind === 'ndi' ? NDI_RATES : [25, 30, 50, 60]" :key="f" :value="f">{{ videoFpsLabel(f) }} fps</option>
              </select>
            </template>
            <template v-else-if="webUrl(r.o.id)">
              <code class="url" :title="webUrl(r.o.id)">{{ webUrl(r.o.id) }}</code>
              <button class="small-btn" @click="copyUrl(r.o.id)">{{ copied === r.o.id ? t('settings.copied') : t('settings.copy') }}</button>
            </template>
            <span v-else class="muted small">{{ t('settings.desktopOnly') }}</span>
          </div>
          <span class="muted small bus-info">
            <span v-if="r.kind === 'window'">{{ t('settings.windowHint') }}</span>
            <template v-else-if="r.kind === 'ndi'">
              <span class="status"><span class="dot" :class="{ on: !!ndiState(r.o.id)?.receivers }"></span><span>{{ ndiLabel(r.o.id) }}</span></span>
            </template>
            <template v-else-if="r.kind === 'web' && webUrl(r.o.id)">
              <span class="status"><span class="dot" :class="{ on: webConnected(r.o.id) }"></span><span>{{ webConnected(r.o.id) ? t('settings.connected') : t('settings.notConnected') }}</span></span>
            </template>
            <span v-if="r.o.enabled === false" class="warn">{{ t('settings.outputOffHint') }}</span>
          </span>
          <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeOutput')" :aria-label="t('settings.removeOutput')" @click="show.removeVideoOutput(r.o.id)">
            <Trash2 :size="14" />
          </button>
        </div>
      </div>
      <div class="adds">
        <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addWindowOutput()"><Plus :size="13" /> {{ t('settings.addWindow') }}</button>
        <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addNdiOutput()"><Plus :size="13" /> {{ t('settings.addNdi') }}</button>
        <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addObsOutput()"><Plus :size="13" /> {{ t('settings.addObs') }}</button>
        <button type="button" class="small-btn add-web" @click="show.addWebOutput()"><Plus :size="13" /> {{ t('settings.addWebOutput') }}</button>
        <button type="button" class="small-btn push-right" @click="identify">{{ t('settings.identify') }}</button>
      </div>
      <div v-if="isTauri && ndiRuntime && s.ndiOutputs.length" class="notice warn"><span>{{ ndiRuntime }}</span></div>
      <div v-if="isTauri && plugin && s.obsOutputs.length" class="notice" :class="plugin.current ? 'ok' : ''">
        <span>{{ pluginLine }}</span>
        <button v-if="plugin.available && !plugin.current" type="button" class="small-btn" :disabled="installing" @click="installPlugin">
          {{ plugin.installed ? t('settings.obsPluginUpdate') : t('settings.obsPluginInstall') }}
        </button>
      </div>
    </section>

    <section class="group">
      <h4 class="group-head">{{ t('settings.grp.defaults') }}</h4>
      <div class="srow">
        <span class="srow-label">{{ t('settings.videoTarget') }}</span>
        <div class="srow-control">
          <select v-model="s.videoTarget" :aria-label="t('settings.videoTarget')">
            <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
          </select>
        </div>
        <p class="srow-hint">{{ t('settings.videoTargetHint') }}</p>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.videoBus') }}</span>
        <div class="srow-control">
          <BusSelect
            v-model="s.videoBus"
            :auto-label="isWebTarget(s.videoTarget, s) ? t('insp.outputAutoObs') : t('insp.outputAuto')"
            :embed-label="isWebTarget(s.videoTarget, s) ? t('insp.outputEmbed') : undefined"
          />
        </div>
        <p class="srow-hint">{{ t('settings.videoBusHint') }}</p>
      </div>
    </section>

    <section v-if="isTauri" class="group">
      <h4 class="group-head">{{ t('settings.grp.advanced') }}</h4>
      <label class="srow">
        <span class="srow-label">{{ t('settings.videoDecode') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="s.videoHardwareDecode" /> <span>{{ t('settings.videoHardware') }}</span></span>
        <span class="srow-hint">{{ t('settings.videoHardwareHint') }}</span>
      </label>
      <div v-if="gpu !== null" class="srow">
        <span class="srow-label">{{ t('settings.status') }}</span>
        <div class="srow-control">
          <span class="status">
            <span class="dot" :class="{ on: !!gpu }"></span>
            <span>{{ gpu ? t('settings.videoHardwareGpu', { gpu }) : t('settings.videoHardwareNone') }}</span>
          </span>
        </div>
      </div>
    </section>

    <details class="help">
      <summary>{{ t('settings.howItWorks') }}</summary>
      <p>{{ t('settings.webHint') }}</p>
      <p v-if="isTauri">{{ t('settings.ndiHint') }}</p>
      <p v-if="isTauri">{{ t('settings.obsHint') }}</p>
      <p>{{ t('settings.busAudioHint') }}</p>
      <p v-if="isTauri">{{ t('settings.videoHardwareHelp') }}</p>
    </details>
  </div>
</template>
