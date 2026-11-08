<script setup lang="ts">
// Settings → Effects: the chains of buses and inputs, CLAP / VST3 plugins, presets.
import { computed, ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { fx, scanPlugins, setExtraPaths } from '../../engine/effects'
import { exportPresets, importPresets } from '../../engine/fxPresets'
import { openTextFile, saveTextFile } from '../../platform'
import { t } from '../../i18n'
import { busPlaceholder, type FxDialogTarget } from './shared'

/** a chain to edit: the Settings open its dialog over them */
const emit = defineEmits<{ editFx: [FxDialogTarget] }>()
const show = useShowStore()
// followed: the show can be replaced while the settings are open (open, undo)
const s = computed(() => show.show.settings)

// effect presets of this computer, to and from a file
const PRESET_FILTER = { name: 'CueRider presets', extensions: ['cuerider-presets', 'json'] }
const presetNote = ref('')
async function exportFxPresets() {
  presetNote.value = (await saveTextFile(exportPresets(), 'effects.cuerider-presets', 'cuerider-presets')) ? t('fx.presetsExported') : ''
}
async function importFxPresets() {
  try {
    const text = await openTextFile(PRESET_FILTER)
    if (text) presetNote.value = t('fx.presetsImported', { n: importPresets(text) })
  } catch (e) {
    presetNote.value = String((e as Error)?.message ?? e)
  }
}
</script>

<template>
  <div class="sec">
    <section class="group">
      <h4 class="group-head">{{ t('settings.grp.chains') }}</h4>
      <!-- the same dialogs as the FX buttons in Audio -->
      <div v-for="(id, i) in show.visibleBuses" :key="id" class="srow">
        <span class="srow-label">{{ s.buses[id].name || busPlaceholder(id, i) }}</span>
        <div class="srow-control">
          <button type="button" class="fx-btn" :class="{ has: s.buses[id].effects?.length }" @click="emit('editFx', { owner: `bus:${id}`, target: s.buses[id], title: busPlaceholder(id, i) })">
            {{ t('fx.button', { n: s.buses[id].effects?.length ?? 0 }) }}
          </button>
        </div>
      </div>
      <div v-for="inp in s.inputs" :key="inp.id" class="srow">
        <span class="srow-label">{{ show.inputName(inp.id) }}</span>
        <div class="srow-control">
          <button type="button" class="fx-btn" :class="{ has: inp.effects?.length }" @click="emit('editFx', { owner: `input:${inp.id}`, target: inp, title: show.inputName(inp.id) })">
            {{ t('fx.button', { n: inp.effects?.length ?? 0 }) }}
          </button>
        </div>
      </div>
      <label class="srow">
        <span class="srow-label">{{ t('fx.alignBusesLabel') }}</span>
        <span class="srow-control">
          <input type="checkbox" :checked="s.alignBuses !== false" @change="s.alignBuses = ($event.target as HTMLInputElement).checked ? undefined : false" />
          <span>{{ t('fx.alignBuses') }}</span>
        </span>
      </label>
    </section>

    <section class="group">
      <h4 class="group-head">{{ t('fx.clapTitle') }} <span class="pc-tag">{{ t('settings.thisComputer') }}</span></h4>
      <p class="group-hint">{{ t('fx.clapHint') }}</p>
      <div class="srow">
        <span class="srow-label">{{ t('settings.status') }}</span>
        <div class="srow-control">
          <span class="status">
            <span class="dot" :class="{ on: !fx.scanning && fx.scanned && fx.plugins.length > 0 }"></span>
            <span>{{ fx.scanning ? t('fx.scanning') : fx.scanned ? t('fx.found', { n: fx.plugins.length }) : t('fx.notScanned') }}</span>
          </span>
          <button type="button" :disabled="fx.scanning" @click="scanPlugins(true)">{{ t('fx.rescan') }}</button>
        </div>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('fx.extraPaths') }}</span>
        <div class="srow-control">
          <input class="paths" :value="fx.extraPaths.join('; ')" :placeholder="t('fx.extraPathsPh')" :aria-label="t('fx.extraPaths')" @change="setExtraPaths(($event.target as HTMLInputElement).value.split(';').map((x) => x.trim()))" />
          <details v-if="fx.scanErrors.length" class="hints scan-errors">
            <summary class="warn small">{{ t('fx.scanErrors', { n: fx.scanErrors.length }) }}</summary>
            <p v-for="e in fx.scanErrors" :key="e.path" class="warn small mono">{{ e.path }}: {{ e.error }}</p>
          </details>
        </div>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('fx.presetsTitle') }}</span>
        <div class="srow-control">
          <button type="button" @click="exportFxPresets">{{ t('fx.presetsExport') }}</button>
          <button type="button" @click="importFxPresets">{{ t('fx.presetsImport') }}</button>
          <span v-if="presetNote" class="small muted">{{ presetNote }}</span>
        </div>
      </div>
    </section>
  </div>
</template>
