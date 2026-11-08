<script setup lang="ts">
// The Settings: one accordion section open at a time, each its own component in settings/
// (mounted while open: what it asks the app, and polls, happens only then).
import { computed, nextTick, onMounted, ref } from 'vue'
import { useShowStore } from '../stores/show'
import { isTauri } from '../platform'
import { t, localePref, systemLocale } from '../i18n'
import Modal from './dialogs/Modal.vue'
import EffectsChain from './EffectsChain.vue'
import { fx, scanPlugins } from '../engine/effects'
import { nativeAudio } from '../engine/nativeAudio'
import GeneralSection from './settings/GeneralSection.vue'
import AudioSection from './settings/AudioSection.vue'
import EffectsSection from './settings/EffectsSection.vue'
import VideoSection from './settings/VideoSection.vue'
import ControlSection from './settings/ControlSection.vue'
import FilesSection from './settings/FilesSection.vue'
import type { FxDialogTarget } from './settings/shared'

const emit = defineEmits<{ close: []; open: [dialog: 'relink' | 'collect'] }>()
/** 'web': opened from the link import, on Files → Media from the web */
const props = defineProps<{ openAt?: 'web' }>()
const show = useShowStore()
/** a workspace with a passcode, in Show mode: its settings can be looked at, not changed */
const locked = computed(() => show.hasPasscode && !show.canEdit)
const systemLangName = computed(() => (systemLocale() === 'it' ? 'Italiano' : 'English'))

const native = nativeAudio()
/** desktop app: the native engine's sections (effects, devices) */
const nativeOn = computed(() => native.available)
if (native.available && !fx.scanned) void scanPlugins()
if (native.available) native.devices().catch(() => {})

/** the effects dialog of a bus or an input */
const fxDialog = ref<FxDialogTarget | null>(null)

// ---------- accordion: every section closed when the settings open, one open at a time ----------
type Section = 'general' | 'audio' | 'effects' | 'video' | 'control' | 'files'
const openSections = ref(new Set<Section>())
// what earlier versions remembered: no longer used
try {
  localStorage.removeItem('cuerider.settings.open')
} catch {
  /* storage unavailable */
}
// asked for a place: its section open (not remembered), scrolled to it
if (props.openAt === 'web') openSections.value.add('files')
onMounted(async () => {
  if (!props.openAt) return
  await nextTick()
  document.querySelector(`[data-anchor="${props.openAt}"]`)?.scrollIntoView({ block: 'start' })
})
function onToggle(sec: Section, e: Event) {
  const isOpen = (e.target as HTMLDetailsElement).open
  if (isOpen === openSections.value.has(sec)) return
  // one section at a time: opening one closes the others
  if (isOpen) openSections.value = new Set([sec])
  else openSections.value.delete(sec)
}
</script>

<template>
  <Modal :title="t('settings.title')" :width="880" tall @close="emit('close')">
    <template #head>
      <label class="lang">
        <span class="muted">{{ t('settings.language') }}</span>
        <select v-model="localePref">
          <option value="auto">{{ t('settings.languageAuto', { lang: systemLangName }) }}</option>
          <option value="it">Italiano</option>
          <option value="en">English</option>
        </select>
        <span class="pc-tag">{{ t('settings.thisComputer') }}</span>
      </label>
    </template>

    <p v-if="locked" class="locked warn small" role="status">{{ t('passcode.settingsLocked') }}</p>
    <fieldset class="settings-lock" :disabled="locked">
    <div class="settings">
      <!-- ================= General ================= -->
      <details :open="openSections.has('general')" @toggle="onToggle('general', $event)">
        <summary>{{ t('settings.general') }}</summary>
        <GeneralSection v-if="openSections.has('general')" />
      </details>

      <!-- ================= Audio: in setup order ================= -->
      <details :open="openSections.has('audio')" @toggle="onToggle('audio', $event)">
        <summary>{{ t('settings.audio') }}</summary>
        <AudioSection v-if="openSections.has('audio')" />
      </details>

      <!-- ================= Effects ================= -->
      <details v-if="nativeOn" :open="openSections.has('effects')" @toggle="onToggle('effects', $event)">
        <summary>{{ t('settings.effects') }}</summary>
        <EffectsSection v-if="openSections.has('effects')" @edit-fx="fxDialog = $event" />
      </details>

      <!-- ================= Video ================= -->
      <details :open="openSections.has('video')" @toggle="onToggle('video', $event)">
        <summary>{{ t('settings.video') }}</summary>
        <VideoSection v-if="openSections.has('video')" />
      </details>

      <!-- ================= Control: one group per protocol ================= -->
      <details :open="openSections.has('control')" @toggle="onToggle('control', $event)">
        <summary>{{ t('settings.control') }}</summary>
        <ControlSection v-if="openSections.has('control')" />
      </details>

      <!-- ================= Files and media ================= -->
      <details v-if="isTauri" :open="openSections.has('files')" @toggle="onToggle('files', $event)">
        <summary>{{ t('settings.filesSection') }}</summary>
        <FilesSection v-if="openSections.has('files')" @open="emit('open', $event)" />
      </details>
    </div>
    </fieldset>
    <template #actions>
      <span class="muted small foot-note">{{ isTauri ? t('settings.footerSaved') : t('settings.footerBrowser') + ' ' + t('settings.footerSaved') }}</span>
      <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
    </template>
  </Modal>
  <Modal v-if="fxDialog" :title="t('fx.dialogTitle', { name: fxDialog.title })" :width="680" @close="fxDialog = null">
    <EffectsChain :owner="fxDialog.owner" :target="fxDialog.target" />
    <p class="muted small">{{ fxDialog.owner.startsWith('bus:') ? t('fx.busHint') : t('fx.inputHint') }}</p>
  </Modal>
</template>

<style scoped>
.settings-lock {
  border: 0;
  margin: 0;
  padding: 0;
  min-width: 0;
}
.locked {
  margin: 0 0 8px;
}
.lang {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
}
.settings {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.foot-note {
  margin-right: auto;
  align-self: center;
  line-height: 1.3;
  max-width: 70ch;
}
</style>

<!-- the sections' look (settings/*.vue and WebMediaSettings render inside .settings): not
     scoped, every rule under .settings -->
<style>
/* the content keeps clear of the frame: padding, whatever margins its own parts set */
.settings details {
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--bg);
  padding: 0 14px;
}
.settings summary {
  cursor: pointer;
  padding: 8px 14px;
  margin: 0 -14px;
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-2);
  user-select: none;
}
.settings summary:hover {
  color: var(--text);
}
.settings details[open] > summary {
  border-bottom: 1px solid var(--line);
}
/* device picker + channels: the picker takes what is left, long names are cut */
.settings .native-dev {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 84px;
  gap: 8px;
  min-width: 0;
}
.settings .native-dev .chan {
  width: 100%;
  min-width: 0;
}
.settings .bus-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  line-height: 1.35;
  overflow-wrap: anywhere;
}
/* devices in use: host, name and the buses on it */
.settings .dev-name {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.settings .dev-name .col {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.settings .dev-name .name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.settings .host {
  flex-shrink: 0;
  font-size: 10px;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-2);
  color: var(--text-2);
}
.settings .dev-status {
  display: flex;
  flex-direction: column;
  gap: 2px;
  line-height: 1.35;
}
.settings .fx-btn {
  align-self: flex-start;
}
.settings .fx-btn.has {
  color: var(--accent);
  border-color: var(--accent);
}
.settings .paths {
  flex: 1;
  min-width: 0;
}
.settings .in-meter {
  display: block;
  width: 120px;
  height: 5px;
  border-radius: 3px;
  background: var(--bg-2);
  overflow: hidden;
}
.settings .in-meter span {
  display: block;
  height: 100%;
  background: var(--go);
}
.settings .patch-pick {
  width: 100%;
  min-width: 0;
}
.settings .tbl .expand {
  padding: 0;
  color: var(--text-3);
  transition: transform var(--t-fast);
}
.settings .tbl .expand.open {
  transform: rotate(90deg);
}
.settings .patch-matrix {
  grid-column: 1 / -1;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 4px 0 8px 48px;
  min-width: 0;
}
.settings .tbl .remove {
  justify-self: end;
  padding: 4px;
  color: var(--text-3);
}
.settings .tbl .remove:hover:not(:disabled) {
  color: var(--warn);
}
.settings .cell-name {
  min-width: 0;
  width: 100%;
}
.settings .kind {
  font-size: 11px;
  color: var(--text-2);
}
.settings .details {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
/* plugin scan errors: a plain toggle under the folders field, not a section */
.settings details.hints {
  flex-basis: 100%;
  border: none;
  background: none;
  padding: 0;
}
.settings details.hints > summary {
  padding: 0;
  margin: 0;
  font-size: 12px;
  font-weight: 400;
  text-transform: none;
  letter-spacing: 0;
  border: none;
  color: var(--text-3);
}
.settings details.hints > :not(summary) {
  margin: 6px 0 0;
}
.settings details.scan-errors > summary {
  color: var(--warn, #e0a030);
}
.settings .th {
  font-size: 11px;
  color: var(--text-3);
}
.settings .add-web {
  gap: 6px;
}
/* remote control keys: name · role · link · remove */
.settings .rkeys {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 150px auto 28px;
  gap: 6px 8px;
  align-items: center;
}
.settings .rkey-name {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.settings .rkey-name input {
  flex: 1;
  min-width: 0;
}
.settings .rkey-actions {
  display: flex;
  gap: 4px;
}
.settings .rkeys .remove {
  padding: 4px;
  color: var(--text-3);
}
.settings .rkeys .remove:hover {
  color: var(--warn);
}
.settings .rqr {
  display: flex;
  gap: 12px;
  align-items: flex-start;
}
.settings .rqr-code {
  width: 168px;
  height: 168px;
  flex-shrink: 0;
  background: #fff;
  border-radius: var(--radius);
  overflow: hidden;
}
.settings .rqr-code svg {
  display: block;
  width: 100%;
  height: 100%;
}
.settings .rqr-link {
  word-break: break-all;
  user-select: all;
}
/* a bus that is off: dimmed, still editable */
.settings .off input:not(.on-off),
.settings .off select,
.settings .off .picker,
.settings .off .url {
  opacity: 0.5;
}
.settings .on-off {
  flex-shrink: 0;
  margin: 0;
}
.settings .num {
  width: 16px;
  text-align: center;
  color: var(--text-3);
}
.settings .vol-range {
  width: 140px;
}
.settings .msc-check {
  display: flex;
  align-items: center;
  gap: 6px;
}
.settings .url {
  font-family: var(--mono);
  font-size: 12px;
  background: var(--bg-2);
  border-radius: 4px;
  padding: 3px 6px;
  user-select: all;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  flex: 1;
  min-width: 0;
  max-width: 100%;
}
.settings .midi-ws {
  display: grid;
  grid-template-columns: auto 1fr auto auto;
  gap: 4px 8px;
  align-items: center;
  width: 100%;
}
.settings .dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-3);
}
.settings .dot.on {
  background: var(--go);
}
.settings .col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  align-items: flex-start;
}
.settings .small-btn {
  font-size: 12px;
  padding: 3px 8px;
}
.settings {
  --ctl-h: 30px;
  --ctl-h-sm: 24px;
  --col-switch: 20px;
  --col-num: 24px;
  --col-name: minmax(120px, 180px);
  --col-main: minmax(200px, 2fr);
  --col-state: minmax(140px, 1fr);
  --col-act: 28px;
}
/* one wrapper per section: groups apart by a gap, never by a rule */
.settings > details > .sec {
  display: flex;
  flex-direction: column;
  gap: 20px;
  padding: 12px 0 14px;
  container: sec / inline-size;
}
.settings .group {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.settings .group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 2px;
  /* the modal root is .insp: drop its h4 rule, groups are apart by a gap only */
  border-top: 0;
  padding-top: 0;
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
}
.settings .group-sub {
  margin: 10px 0 0;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-3);
}
.settings .group-hint {
  margin: 0 0 4px;
  font-size: 11px;
  color: var(--text-3);
}
/* kept on this computer, not in the show (the header's language too) */
.settings .pc-tag,
.lang > .pc-tag {
  font-size: 10px;
  font-weight: 500;
  text-transform: none;
  letter-spacing: 0;
  padding: 1px 6px;
  border-radius: 8px;
  background: var(--bg-3);
  color: var(--text-2);
}
/* a setting: label column, control column, one-line hint under the control */
.settings .srow {
  display: grid;
  grid-template-columns: 180px minmax(0, 1fr);
  column-gap: 16px;
  align-items: start;
  min-height: var(--ctl-h);
  padding: 3px 0;
}
.settings .srow.full {
  grid-template-columns: minmax(0, 1fr);
}
.settings .srow-label {
  font-size: 12px;
  line-height: var(--ctl-h);
  color: var(--text-2);
}
.settings .srow-control {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
  min-height: var(--ctl-h);
}
.settings .srow-control > :is(input:not([type='checkbox']):not([type='range']), select, button) {
  height: var(--ctl-h);
  box-sizing: border-box;
}
.settings .srow-control > select {
  max-width: min(100%, 280px);
}
.settings .srow-hint {
  grid-column: 2;
  font-size: 11px;
  color: var(--text-3);
  margin: 0;
}
.settings .srow.full .srow-hint {
  grid-column: 1;
}
.settings label.srow {
  cursor: pointer;
}
.settings .sublabel {
  font-size: 12px;
  color: var(--text-2);
}
.settings .num-input {
  width: 88px;
  text-align: right;
}
.settings .unit {
  font-size: 11px;
  color: var(--text-3);
  margin-left: -2px;
}
.settings .status {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-2);
}
.settings .status .dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-3);
}
.settings .status .dot.on {
  background: var(--go);
}
.settings .status .dot.on + span {
  color: var(--go);
}
.settings .notice {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 10px;
  border-radius: var(--radius);
  background: var(--bg-2);
  border-left: 3px solid var(--text-3);
  font-size: 12px;
}
.settings .notice.ok {
  border-left-color: var(--go);
}
.settings .notice.warn {
  border-left-color: var(--warn);
  color: var(--warn);
  font-size: 12px;
}
.settings .notice > span {
  flex: 1;
  min-width: 0;
}
.settings .ok {
  color: var(--go);
}
.settings .warn {
  color: var(--warn);
}
/* tables: patches, buses, inputs, video outputs, devices in use */
.settings .tbl {
  display: grid;
  gap: 6px 10px;
  align-items: center;
}
.settings .tbl-bus,
.settings .tbl-patch,
.settings .tbl-in {
  grid-template-columns: var(--col-switch) var(--col-num) var(--col-name) var(--col-main) var(--col-state) var(--col-act);
}
.settings .tbl-video {
  grid-template-columns: var(--col-switch) 56px var(--col-name) var(--col-main) var(--col-state) var(--col-act);
}
.settings .tbl-dev {
  grid-template-columns: minmax(0, 2fr) 150px 150px minmax(0, 1fr);
}
.settings .tbl > .tr {
  display: grid;
  grid-template-columns: subgrid;
  grid-column: 1 / -1;
  gap: 6px 10px;
  align-items: center;
}
.settings .tbl .th {
  font-size: 11px;
  color: var(--text-3);
}
.settings .tbl .small-btn,
.settings .rkeys .small-btn,
.settings .midi-ws .small-btn {
  height: var(--ctl-h-sm);
  padding: 0 8px;
  font-size: 12px;
}
.settings .adds {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 6px;
}
.settings .adds .push-right {
  margin-left: auto;
}
/* "How it works": long text at the end of a section, a plain toggle */
.settings details.help {
  border: 0;
  background: none;
  padding: 0;
}
.settings details.help > summary,
.settings details.help[open] > summary {
  padding: 0;
  margin: 0;
  border: 0;
  font-size: 12px;
  font-weight: 400;
  text-transform: none;
  letter-spacing: 0;
  color: var(--text-3);
}
.settings details.help > p {
  margin: 6px 0 0;
  font-size: 11px;
  color: var(--text-3);
}
/* narrow section: labels over controls, state under the device */
@container sec (max-width: 760px) {
  .settings .srow {
    grid-template-columns: minmax(0, 1fr);
    row-gap: 4px;
  }
  .settings .srow-hint {
    grid-column: 1;
  }
  .settings .srow-label {
    line-height: 1.4;
  }
  .settings .tbl-bus,
  .settings .tbl-patch,
  .settings .tbl-in {
    grid-template-columns: var(--col-switch) var(--col-num) minmax(0, 1fr) var(--col-act);
  }
  .settings .tbl-video {
    grid-template-columns: var(--col-switch) 56px minmax(0, 1fr) var(--col-act);
  }
  .settings .tbl .th:nth-child(4),
  .settings .tbl .th:nth-child(5) {
    display: none;
  }
  .settings .tbl .native-dev,
  .settings .tbl .details,
  .settings .tbl .bus-info,
  .settings .tbl .patch-pick {
    grid-column: 3 / 5;
  }
  /* remove stays on the name line */
  .settings .tbl .tr > .remove,
  .settings .tbl .tr > .row-end {
    grid-row: 1;
    grid-column: 4;
  }
  .settings .tbl-dev {
    grid-template-columns: minmax(0, 1fr) 130px 130px;
  }
  .settings .tbl-dev .th:nth-child(4) {
    display: none;
  }
  .settings .tbl-dev .dev-status {
    grid-column: 1 / -1;
  }
}
</style>
