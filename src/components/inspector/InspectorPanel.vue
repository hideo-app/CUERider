<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Play, Square } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { isMediaCue } from '../../types'
import CueTypeIcon from '../CueTypeIcon.vue'
import { t, type MessageKey } from '../../i18n'
import BasicsTab from './BasicsTab.vue'
import TriggersTab from './TriggersTab.vue'
import MediaTab from './MediaTab.vue'
import ActionTab from './ActionTab.vue'
import MultiInspector from './MultiInspector.vue'
import EffectsChain from '../EffectsChain.vue'

const emit = defineEmits<{ pasteProperties: [] }>()

type Tab = 'basics' | 'triggers' | 'time' | 'levels' | 'effects' | 'action' | 'notes'

const show = useShowStore()
const transport = useTransportStore()
const cue = computed(() => show.selected)
const tab = ref<Tab>('basics')
/** the selected cue when it can have effects */
const fxCue = computed(() => (cue.value && (isMediaCue(cue.value) || cue.value.type === 'mic') ? cue.value : null))

const tabs = computed<Tab[]>(() => {
  const c = cue.value
  if (!c) return []
  if (isMediaCue(c)) return ['basics', 'triggers', 'time', 'levels', 'effects', 'notes']
  if (c.type === 'mic') return ['basics', 'triggers', 'action', 'effects', 'notes']
  if (c.type === 'memo') return ['basics', 'triggers', 'notes']
  return ['basics', 'triggers', 'action', 'notes']
})

const actionLabel = computed<MessageKey>(() => {
  switch (cue.value?.type) {
    case 'group':
      return 'insp.tab.mode'
    case 'text':
      return 'insp.tab.text'
    case 'network':
      return 'insp.tab.network'
    case 'midi':
      return 'insp.tab.midi'
    case 'timecode':
      return 'insp.tab.timecode'
    case 'mic':
      return 'insp.tab.mic'
    default:
      return 'insp.tab.action'
  }
})

const TAB_LABEL: Record<Exclude<Tab, 'action'>, MessageKey> = {
  basics: 'insp.tab.basics',
  triggers: 'insp.tab.triggers',
  time: 'insp.tab.time',
  levels: 'insp.tab.levels',
  effects: 'insp.tab.effects',
  notes: 'insp.tab.notes',
}

watch(tabs, (ts) => {
  if (!ts.includes(tab.value)) tab.value = 'basics'
})

/** only this cue's previews: the button must never stop the cue on air */
const previews = computed(() => (cue.value ? transport.running.filter((i) => i.cueId === cue.value!.id && i.preview) : []))
const isRunning = computed(() => previews.value.length > 0)
function audition() {
  if (!cue.value) return
  if (isRunning.value) for (const i of previews.value) transport.stopInstance(i.iid, 0.3)
  else transport.preview(cue.value)
}
</script>

<template>
  <aside class="panel inspector">
    <div class="panel-head">
      <span>{{ t('insp.title') }}</span>
      <div class="spacer"></div>
      <button
        v-if="show.clipboard.length && show.selectedIds.length && show.canEdit"
        class="icon"
        @click="emit('pasteProperties')"
        :title="t('clip.pasteProps') + ' (Ctrl+Shift+V)'"
      >
        {{ t('clip.pasteProps') }}
      </button>
      <template v-if="cue">
        <span class="type-pill"><CueTypeIcon :type="cue.type" /> {{ cueTypeLabel(cue.type) }}</span>
        <button v-if="cue.type !== 'memo'" class="icon" :class="{ stop: isRunning }" @click="audition" :title="isRunning ? t('insp.stop') : t('insp.auditionTitle')">
          <component :is="isRunning ? Square : Play" :size="13" fill="currentColor" /> {{ isRunning ? t('insp.stop') : t('insp.audition') }}
        </button>
      </template>
    </div>

    <fieldset v-if="!cue && show.selectedIds.length > 1" class="body">
      <MultiInspector />
    </fieldset>
    <div v-else-if="!cue" class="empty muted">{{ t('insp.selectCue') }}</div>

    <template v-else>
      <div class="tabs" role="tablist">
        <button v-for="tb in tabs" :key="tb" role="tab" :aria-selected="tab === tb" :class="{ on: tab === tb }" @click="tab = tb">{{ t(tb === 'action' ? actionLabel : TAB_LABEL[tb]) }}<span v-if="tb === 'notes' && cue.notes.trim()" class="has-notes" aria-hidden="true">•</span></button>
      </div>
      <fieldset class="body">
        <BasicsTab v-if="tab === 'basics'" :cue="cue" />
        <TriggersTab v-else-if="tab === 'triggers'" :cue="cue" />
        <MediaTab v-else-if="(tab === 'time' || tab === 'levels') && isMediaCue(cue)" :cue="cue" :section="tab" />
        <ActionTab v-else-if="tab === 'action'" :cue="cue" />
        <div v-else-if="tab === 'effects' && fxCue" class="insp">
          <EffectsChain :owner="`cue:${fxCue.id}`" :target="fxCue" @change="transport.cueFxChanged(fxCue)" />
        </div>
        <div v-else-if="tab === 'notes'" class="insp notes-tab">
          <textarea v-model="cue.notes" :placeholder="t('insp.notesPlaceholder')" :aria-label="t('insp.notes')"></textarea>
        </div>
      </fieldset>
    </template>
  </aside>
</template>

<style scoped>
.inspector {
  width: 400px;
  flex-shrink: 0;
}
.empty {
  padding: 30px;
  text-align: center;
}
.tabs {
  display: flex;
  flex-shrink: 0;
  gap: 2px;
  padding: 6px 8px 0;
  border-bottom: 1px solid var(--line);
  flex-wrap: wrap;
}
.tabs button {
  border-radius: 6px 6px 0 0;
  border-bottom: none;
  padding: 4px 10px;
  font-size: 12px;
  background: var(--bg);
  color: var(--text-2);
}
.notes-tab {
  flex: 1;
  min-height: 0;
}
.notes-tab textarea {
  flex: 1;
  min-height: 180px;
  resize: vertical;
}
/* a dot on the Notes tab when the cue has notes */
.has-notes {
  margin-left: 4px;
  color: var(--accent);
}
.tabs button.on {
  background: var(--bg-3);
  color: var(--text);
  font-weight: 600;
  box-shadow: inset 0 -2px 0 var(--accent);
}
.body {
  border: none;
  margin: 0;
  min-width: 0;
  padding: 10px 12px 16px;
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.type-pill {
  background: var(--bg-4);
  padding: 2px 8px;
  border-radius: 10px;
  text-transform: none;
  letter-spacing: 0;
  color: var(--text);
}
button.stop {
  background: #3a1d20;
  border-color: #6b2a2e;
}
/* the audition Stop must stay reachable: wrap instead of clipping, and no uppercase tracking on the buttons */
.inspector .panel-head {
  flex-wrap: wrap;
  row-gap: 4px;
}
.inspector .panel-head button {
  text-transform: none;
  letter-spacing: 0;
  flex-shrink: 0;
}
</style>

<style>
/* shared by the inspector tabs */
.insp-grid {
  display: grid;
  /* minmax(0, …): a long select option (target, MIDI port) clips instead of widening the panel */
  grid-template-columns: 110px minmax(0, 1fr);
  gap: 7px 10px;
  align-items: center;
}
.insp-grid > * {
  min-width: 0;
}
.insp-grid select,
.insp .inline select {
  max-width: 100%;
  min-width: 0;
}
/* one even rhythm between the groups of a tab (inspector only: dialogs reuse .insp for their fields) */
.inspector .insp {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.inspector .insp p {
  margin: 0;
}
.inspector .insp h4 {
  margin: 4px 0 0;
}
.insp-grid > label:not(.check) {
  color: var(--text-2);
  font-size: 12px;
}
.insp-grid .check,
.insp .check {
  display: flex;
  align-items: center;
  gap: 6px;
}
.insp h4 {
  margin: 10px 0 2px;
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
  border-top: 1px solid var(--line);
  padding-top: 10px;
}
.insp .inline {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.insp .slider {
  display: flex;
  align-items: center;
  gap: 8px;
}
.insp .slider input[type='range'] {
  flex: 1;
}
.insp .slider .val {
  width: 62px;
  text-align: right;
  font-size: 12px;
  font-family: var(--mono);
}
.insp .small {
  font-size: 11px;
}
.insp .warn {
  color: var(--warn);
  font-size: 11px;
}
.insp textarea {
  width: 100%;
}
</style>
