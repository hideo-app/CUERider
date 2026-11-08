<script setup lang="ts">
// The program's log: this session's errors and notices, newest first
import { computed, onMounted, ref } from 'vue'
import { CircleAlert, Info } from 'lucide-vue-next'
import { appLog, clearLog, logText, logTime, markLogSeen, type LogLevel } from '../../engine/appLog'
import { t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()

const filter = ref<LogLevel | 'all'>('all')
const shown = computed(() => {
  const list = filter.value === 'all' ? appLog.entries : appLog.entries.filter((e) => e.level === filter.value)
  return [...list].reverse()
})
const count = (l: LogLevel) => appLog.entries.filter((e) => e.level === l).length
const copied = ref(false)

onMounted(markLogSeen)

async function copy() {
  try {
    await navigator.clipboard.writeText(logText(shown.value.slice().reverse()))
    copied.value = true
    setTimeout(() => (copied.value = false), 1500)
  } catch {
    /* no clipboard */
  }
}
</script>

<template>
  <Modal :title="t('log.title')" :width="760" tall @close="emit('close')">
    <div class="bar">
      <div class="seg" role="radiogroup" :aria-label="t('log.filter')">
        <button :class="{ on: filter === 'all' }" role="radio" :aria-checked="filter === 'all'" @click="filter = 'all'">{{ t('log.all') }} {{ appLog.entries.length }}</button>
        <button :class="{ on: filter === 'error' }" role="radio" :aria-checked="filter === 'error'" @click="filter = 'error'">{{ t('log.errors') }} {{ count('error') }}</button>
        <button :class="{ on: filter === 'info' }" role="radio" :aria-checked="filter === 'info'" @click="filter = 'info'">{{ t('log.info') }} {{ count('info') }}</button>
      </div>
      <span class="muted small">{{ t('log.hint') }}</span>
    </div>
    <ol v-if="shown.length" class="entries">
      <li v-for="e in shown" :key="e.id" :class="e.level">
        <span class="time mono">{{ logTime(e.at) }}</span>
        <component :is="e.level === 'error' ? CircleAlert : Info" class="ico" :size="14" :aria-label="e.level === 'error' ? t('log.errors') : t('log.info')" />
        <span class="text">{{ e.text }}</span>
      </li>
    </ol>
    <p v-else class="muted empty">{{ t('log.empty') }}</p>

    <template #actions>
      <button :disabled="!appLog.entries.length" @click="clearLog">{{ t('log.clear') }}</button>
      <button :disabled="!shown.length" @click="copy">{{ copied ? t('remote.copied') : t('log.copy') }}</button>
      <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.bar {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.seg {
  display: flex;
}
.seg button {
  border-radius: 0;
  padding: 3px 10px;
  font-size: 12px;
}
.seg button:first-child {
  border-radius: 6px 0 0 6px;
}
.seg button:last-child {
  border-radius: 0 6px 6px 0;
}
.seg button.on {
  background: var(--accent-strong);
  border-color: var(--accent-strong);
  color: #fff;
}
.entries {
  list-style: none;
  margin: 0;
  padding: 0;
  overflow: auto;
  flex: 1 1 auto;
  min-height: 0;
  border: 1px solid var(--line);
  border-radius: 6px;
}
.entries li {
  display: grid;
  grid-template-columns: auto 16px minmax(0, 1fr);
  gap: 8px;
  align-items: start;
  padding: 6px 10px;
  border-top: 1px solid var(--line);
  font-size: 12px;
}
.entries li:first-child {
  border-top: none;
}
.time {
  color: var(--text-2);
}
.ico {
  margin-top: 1px;
}
.error .ico {
  color: var(--stop);
}
.info .ico {
  color: var(--accent);
}
.text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;
}
.empty {
  text-align: center;
  padding: 24px 0;
}
</style>
