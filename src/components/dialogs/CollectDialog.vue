<script setup lang="ts">
// Collect media (QLab "Bundle workspace"): the show + a copy of every media file in a new folder.
import { computed, ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { copyMedia, openFolder, pickFolder, writeShowAt } from '../../platform'
import { basename, isLocalPath, resolveFrom, uniqueName } from '../../model/paths'
import { hasFile, isMediaCue } from '../../types'
import { downloadedName } from '../../engine/webMedia'
import { t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()

const files = [...new Set(show.allCues.filter(hasFile).map((c) => c.file).filter(Boolean).filter(isLocalPath))]
const missing = files.filter((f) => show.missingFiles.has(f))
const toCopy = files.filter((f) => !show.missingFiles.has(f))
/** files downloaded from web pages are named by the site's id in the cache: collected under their title */
const nameOf = new Map<string, string>()
for (const c of show.allCues) if (isMediaCue(c) && c.webSource?.title && c.file) nameOf.set(c.file, downloadedName({ title: c.webSource.title, id: c.webSource.id, path: c.file }))

/** a name that is valid as a folder / file name on every OS */
const safeName = (show.show.name || 'show').replace(/[<>:"/\\|?*\u0000-\u001f]/g, '_').replace(/[. ]+$/, '').trim() || 'show'

const dest = ref('')
const folder = computed(() => (dest.value ? resolveFrom(dest.value, safeName) : ''))
const state = ref<'idle' | 'copying' | 'done'>('idle')
const progress = ref({ done: 0, total: 0, file: '' })
const errors = ref<string[]>([])
const showPath = ref('')

async function chooseDest() {
  const d = await pickFolder()
  if (d) dest.value = d
}

async function start() {
  if (!folder.value) return
  state.value = 'copying'
  const media = resolveFrom(folder.value, 'media')
  const taken = new Set<string>()
  const map = new Map<string, string>()
  const jobs = toCopy.map((from) => {
    const to = resolveFrom(media, uniqueName(nameOf.get(from) ?? basename(from), taken))
    map.set(from, to)
    return { from, to }
  })
  progress.value = { done: 0, total: jobs.length, file: '' }
  try {
    const res = await copyMedia(jobs, (done, total, file) => (progress.value = { done, total, file }))
    errors.value = []
    res.forEach((err, i) => {
      if (!err) return
      errors.value.push(`${basename(jobs[i].from)}: ${err}`)
      map.delete(jobs[i].from) // the collected show keeps pointing at the original
    })
    showPath.value = resolveFrom(folder.value, `${safeName}.cuerider`)
    await writeShowAt(showPath.value, show.serializeFor(showPath.value, map))
    state.value = 'done'
  } catch (e) {
    show.lastError = String(e)
    state.value = 'idle'
  }
}

async function openCollected() {
  emit('close')
  await show.openPath(showPath.value)
}
</script>

<template>
  <Modal :title="t('collect.title')" :width="560" @close="state !== 'copying' && emit('close')">
    <p class="muted small">{{ t('collect.intro') }}</p>

    <template v-if="state !== 'done'">
      <div class="insp-grid">
        <label>{{ t('collect.dest') }}</label>
        <div class="dest">
          <span class="path" :class="{ muted: !dest }" :title="dest">{{ dest || t('collect.noDest') }}</span>
          <button @click="chooseDest" :disabled="state === 'copying'">{{ t('common.choose') }}</button>
        </div>
      </div>
      <p v-if="folder" class="small">{{ t('collect.willCreate', { path: folder }) }}</p>
      <p class="small">{{ t('collect.files', { n: toCopy.length }) }}</p>
      <p v-if="missing.length" class="small warn">{{ t('collect.missing', { n: missing.length }) }}</p>
      <div v-if="state === 'copying'" class="progress">
        <div class="bar"><div :style="{ width: (progress.total ? (progress.done / progress.total) * 100 : 0) + '%' }"></div></div>
        <span class="muted small">{{ t('collect.copying', progress) }}</span>
      </div>
    </template>

    <template v-else>
      <p>{{ t('collect.done', { n: progress.total - errors.length, path: folder }) }}</p>
      <p v-if="errors.length" class="small warn">{{ t('collect.errors', { n: errors.length, first: errors[0] }) }}</p>
    </template>

    <template #actions>
      <template v-if="state === 'done'">
        <button @click="openFolder(folder)">{{ t('collect.openFolder') }}</button>
        <button @click="openCollected">{{ t('collect.openShow') }}</button>
        <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
      </template>
      <template v-else>
        <button @click="emit('close')" :disabled="state === 'copying'">{{ t('common.cancel') }}</button>
        <button class="primary" :disabled="!dest || state === 'copying'" @click="start">{{ t('collect.start') }}</button>
      </template>
    </template>
  </Modal>
</template>

<style scoped>
.dest {
  display: flex;
  gap: 8px;
  align-items: center;
  min-width: 0;
}
.path {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
}
.small {
  font-size: 12px;
  margin: 6px 0;
  word-break: break-all;
}
.warn {
  color: var(--warn);
}
.progress {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin-top: 8px;
}
.bar {
  height: 6px;
  background: var(--bg);
  border-radius: 3px;
  overflow: hidden;
}
.bar > div {
  height: 100%;
  background: var(--accent);
  transition: width 0.2s;
}
</style>
