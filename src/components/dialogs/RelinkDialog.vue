<script setup lang="ts">
// Missing media files: find them in a folder (by name) or pick them by hand, then relink every cue using them.
import { computed, ref } from 'vue'
import { ArrowRight, CircleCheck, CircleX } from 'lucide-vue-next'
import { useShowStore } from '../../stores/show'
import { confirmDialog, findFilesIn, pickFolder, pickMediaFiles } from '../../platform'
import { missingFiles as checkMissing } from '../../engine/waveform'
import { basename, dirname, resolveFrom, sharedTail } from '../../model/paths'
import { isMediaCue } from '../../types'
import { t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()

/** missing path → how many cues use it (fixed while the dialog is open) */
const rows = (() => {
  const count = new Map<string, number>()
  for (const c of show.allCues) if (isMediaCue(c) && show.missingFiles.has(c.file)) count.set(c.file, (count.get(c.file) ?? 0) + 1)
  return [...count].map(([path, cues]) => ({ path, name: basename(path), cues })).sort((a, b) => a.path.localeCompare(b.path))
})()

/** missing path → chosen new path */
const mapping = ref<Record<string, string>>({})
/** missing path → every candidate found in the searched folder */
const candidates = ref<Record<string, string[]>>({})
const searching = ref(false)
const result = ref('')

const mappedCount = computed(() => rows.filter((r) => mapping.value[r.path]).length)

/** backdrop click, Esc or Cancel: ask before throwing away the files matched so far */
async function onClose() {
  if (mappedCount.value && !(await confirmDialog(t('relink.discard', { n: mappedCount.value })))) return
  emit('close')
}

async function searchFolder() {
  const dir = await pickFolder()
  if (!dir) return
  searching.value = true
  result.value = ''
  try {
    const todo = rows.filter((r) => !mapping.value[r.path])
    const found = await findFilesIn(dir, [...new Set(todo.map((r) => r.name))])
    for (const r of todo) {
      const hits = found[r.name.toLowerCase()]
      if (!hits?.length) continue
      // the candidate sharing most trailing folders with the old path first
      const sorted = [...hits].sort((a, b) => sharedTail(r.path, b) - sharedTail(r.path, a))
      candidates.value[r.path] = sorted
      mapping.value[r.path] = sorted[0]
    }
    result.value = t('relink.searchResult', { found: todo.filter((r) => mapping.value[r.path]).length, total: todo.length })
  } catch (e) {
    show.lastError = String(e)
  } finally {
    searching.value = false
  }
}

/** pick one file by hand; files that were in the same old folder are looked for next to it */
async function choose(path: string) {
  const [f] = await pickMediaFiles('any', false)
  if (!f) return
  mapping.value[path] = f.file
  const oldDir = dirname(path)
  const newDir = dirname(f.file)
  const siblings = rows.filter((r) => r.path !== path && !mapping.value[r.path] && dirname(r.path) === oldDir)
  if (!siblings.length) return
  const guesses = siblings.map((r) => resolveFrom(newDir, r.name))
  const missing = await checkMissing(guesses)
  siblings.forEach((r, i) => {
    if (!missing.has(guesses[i])) mapping.value[r.path] = guesses[i]
  })
}

function apply() {
  const map = new Map(Object.entries(mapping.value).filter(([, to]) => !!to))
  const n = show.relinkFiles(map)
  show.lastInfo = t('relink.done', { n })
  emit('close')
}
</script>

<template>
  <Modal :title="t('relink.title')" :width="720" @close="onClose">
    <p v-if="!rows.length" class="muted">{{ t('relink.none') }}</p>
    <template v-else>
      <p class="muted small">{{ t('relink.intro') }}</p>
      <div class="bar">
        <button @click="searchFolder" :disabled="searching">{{ searching ? t('relink.searching') : t('relink.searchFolder') }}</button>
        <span class="muted small">{{ result }}</span>
      </div>
      <div class="rows">
        <div v-for="r in rows" :key="r.path" class="row" :class="{ ok: !!mapping[r.path] }">
          <div class="what">
            <div class="name">
              <component :is="mapping[r.path] ? CircleCheck : CircleX" class="st" :size="14" />
              {{ r.name }}
              <span class="muted small">· {{ t('relink.cues', { n: r.cues }) }}</span>
            </div>
            <div class="old muted small" :title="r.path">{{ r.path }}</div>
            <select v-if="(candidates[r.path]?.length ?? 0) > 1" v-model="mapping[r.path]" class="small">
              <option v-for="c in candidates[r.path]" :key="c" :value="c">{{ c }}</option>
            </select>
            <div v-else-if="mapping[r.path]" class="new small" :title="mapping[r.path]"><ArrowRight :size="12" /> {{ mapping[r.path] }}</div>
          </div>
          <button @click="choose(r.path)">{{ t('common.choose') }}</button>
        </div>
      </div>
    </template>
    <template #actions>
      <button @click="onClose">{{ t('common.cancel') }}</button>
      <button class="primary" :disabled="!mappedCount" @click="apply">{{ t('relink.apply', { n: mappedCount }) }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.bar {
  display: flex;
  align-items: center;
  gap: 10px;
  margin: 6px 0 10px;
}
.rows {
  display: flex;
  flex-direction: column;
  gap: 6px;
  overflow: auto;
}
.row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border: 1px solid var(--line);
  border-radius: 6px;
}
.what {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.name {
  font-weight: 600;
}
.st {
  color: var(--stop);
  margin-right: 4px;
}
.row.ok .st {
  color: var(--go);
}
.old,
.new {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.old {
  text-decoration: line-through;
}
.new {
  color: var(--go);
}
.small {
  font-size: 11px;
}
select.small {
  max-width: 100%;
}
</style>
