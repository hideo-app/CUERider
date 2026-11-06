<script setup lang="ts">
// As-run log: what went on air on a given day, with filters and CSV export.
import { computed, onMounted, ref, watch } from 'vue'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { asrunDays, asrunFolder, asrunRead, isTauri, openFolder, saveTextFile } from '../../platform'
import { clockOf, dayKey, formatDuration, parseDay, toCsv, type AsRunRow } from '../../model/asrun'
import { fold } from '../../model/search'
import CueTypeIcon from '../CueTypeIcon.vue'
import { intlLocale, t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()
const transport = useTransportStore()

const today = dayKey(new Date())
const days = ref<string[]>([today])
const day = ref(today)
const rows = ref<AsRunRow[]>([])
const type = ref<'' | 'audio' | 'video' | 'text'>('')
const filter = ref('')

async function loadDays() {
  const d = await asrunDays().catch((): string[] => [])
  days.value = d.includes(today) ? d : [today, ...d]
}
async function loadRows() {
  rows.value = parseDay(await asrunRead(day.value).catch(() => ''))
}
onMounted(async () => {
  await loadDays()
  await loadRows()
})
watch(day, loadRows)
// today's log grows while the dialog is open
watch(
  () => transport.asrunVersion,
  () => day.value === today && loadRows(),
)

const shown = computed(() => {
  const q = fold(filter.value.trim())
  return rows.value.filter(
    (r) => (!type.value || r.type === type.value) && (!q || fold(`${r.number} ${r.name} ${r.fileName} ${r.list}`).includes(q)),
  )
})
const totalPlayed = computed(() => shown.value.reduce((s, r) => s + (r.played ?? 0), 0))

function dayLabel(d: string): string {
  const [y, m, dd] = d.split('-').map(Number)
  const text = new Date(y, m - 1, dd).toLocaleDateString(intlLocale.value, { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' })
  return d === today ? `${text} (${t('asrun.today')})` : text
}

function outcome(r: AsRunRow): string {
  return r.how === 'end' ? t('asrun.ended') : r.how === 'stop' ? t('asrun.stopped') : t('asrun.open.row')
}

async function exportCsv() {
  const csv = toCsv(shown.value, {
    headers: t('asrun.csvHeaders').split(';'),
    ended: t('asrun.ended'),
    stopped: t('asrun.stopped'),
    open: t('asrun.open.row'),
    types: { audio: cueTypeLabel('audio'), video: cueTypeLabel('video'), text: cueTypeLabel('text') },
  })
  try {
    if (await saveTextFile(csv, `${t('asrun.title')} ${day.value}.csv`, 'csv')) show.lastInfo = t('asrun.exported')
  } catch (e) {
    show.lastError = String(e)
  }
}

async function openLogFolder() {
  const dir = await asrunFolder()
  if (dir) await openFolder(dir)
}
</script>

<template>
  <Modal :title="t('asrun.title')" :width="980" @close="emit('close')">
    <div class="bar">
      <select v-model="day">
        <option v-for="d in days" :key="d" :value="d">{{ dayLabel(d) }}</option>
      </select>
      <select v-model="type">
        <option value="">{{ t('asrun.allTypes') }}</option>
        <option value="audio">{{ cueTypeLabel('audio') }}</option>
        <option value="video">{{ cueTypeLabel('video') }}</option>
        <option value="text">{{ cueTypeLabel('text') }}</option>
      </select>
      <input v-model="filter" :placeholder="t('asrun.filter')" class="filter" />
      <span class="muted small">{{ t('asrun.summary', { n: shown.length, time: formatDuration(totalPlayed) || '0:00' }) }}</span>
    </div>

    <div class="scroll">
      <p v-if="!shown.length" class="muted empty">{{ t('asrun.empty') }}</p>
      <table v-else>
        <thead>
          <tr>
            <th class="time">{{ t('asrun.colStart') }}</th>
            <th class="time">{{ t('asrun.colEnd') }}</th>
            <th class="time">{{ t('asrun.colDuration') }}</th>
            <th class="num">#</th>
            <th>{{ t('list.colName') }}</th>
            <th>{{ t('asrun.colFile') }}</th>
            <th>{{ t('asrun.colList') }}</th>
            <th>{{ t('asrun.colOutcome') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="r in shown" :key="r.id" :class="{ open: !r.how }">
            <td class="time mono">{{ clockOf(r.t) }}</td>
            <td class="time mono">{{ clockOf(r.end) }}</td>
            <td class="time mono">{{ formatDuration(r.played) }}</td>
            <td class="num mono">{{ r.number }}</td>
            <td class="name"><span class="icon"><CueTypeIcon :type="r.type" /></span> {{ r.name }}</td>
            <td class="muted" :title="r.file">{{ r.fileName }}</td>
            <td class="muted">{{ r.list }}</td>
            <td class="muted">{{ outcome(r) }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <p class="muted small">{{ t('asrun.hint') }}</p>

    <template #actions>
      <button v-if="isTauri" @click="openLogFolder">{{ t('asrun.openFolder') }}</button>
      <button :disabled="!shown.length" @click="exportCsv">{{ t('asrun.export') }}</button>
      <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.bar {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
  margin-bottom: 8px;
}
.filter {
  flex: 1;
  min-width: 160px;
}
.scroll {
  max-height: 60vh;
  overflow: auto;
  border: 1px solid var(--line);
  border-radius: 6px;
}
.empty {
  padding: 20px;
  text-align: center;
}
table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12px;
}
th {
  position: sticky;
  top: 0;
  background: var(--bg-2);
  text-align: left;
  font-weight: 500;
  color: var(--text-3);
  padding: 6px;
  border-bottom: 1px solid var(--line);
}
td {
  padding: 4px 6px;
  border-bottom: 1px solid #23262d;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.time {
  width: 70px;
}
.num {
  width: 44px;
}
.name {
  width: 28%;
}
tr.open td {
  color: var(--warn);
}
.small {
  font-size: 11px;
}
</style>
