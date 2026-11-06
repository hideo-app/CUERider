<script setup lang="ts">
// Ctrl+F: find a cue in every list and cart by number, name, file name, text or notes.
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { searchCues, type SearchHit } from '../../model/search'
import { isMediaCue } from '../../types'
import CueTypeIcon from '../CueTypeIcon.vue'
import { t } from '../../i18n'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()

const query = ref('')
const active = ref(0)
const input = ref<HTMLInputElement>()
const listEl = ref<HTMLElement>()

const hits = computed(() => searchCues(show.lists, query.value, show.activeList.id))
watch(hits, () => (active.value = 0))
watch(active, async (i) => {
  await nextTick()
  listEl.value?.children[i]?.scrollIntoView({ block: 'nearest' })
})

onMounted(() => input.value?.focus())

function detail(h: SearchHit): string {
  const c = h.cue
  if (h.where === 'file' && isMediaCue(c)) return c.fileName
  if (h.where === 'text' && c.type === 'text') return c.text.split('\n')[0]
  if (h.where === 'notes') return c.notes.split('\n')[0]
  return ''
}

function choose(h: SearchHit | undefined, withPlayhead: boolean) {
  if (!h) return
  show.reveal(h.cue.id, withPlayhead)
  emit('close')
}

function onKey(e: KeyboardEvent) {
  const n = hits.value.length
  if (e.key === 'ArrowDown') active.value = n ? (active.value + 1) % n : 0
  else if (e.key === 'ArrowUp') active.value = n ? (active.value - 1 + n) % n : 0
  else if (e.key === 'Enter') choose(hits.value[active.value], e.ctrlKey || e.metaKey)
  else return
  e.preventDefault()
}
</script>

<template>
  <div class="bg" @mousedown.self="emit('close')">
    <div class="palette" role="dialog" aria-modal="true" :aria-label="t('search.label')">
      <input
        ref="input"
        v-model="query"
        :placeholder="t('search.placeholder')"
        :aria-label="t('search.label')"
        role="combobox"
        aria-autocomplete="list"
        aria-controls="search-hits"
        :aria-expanded="hits.length > 0"
        :aria-activedescendant="hits.length ? 'search-hit-' + active : undefined"
        @keydown="onKey"
        spellcheck="false"
      />
      <div v-if="query.trim() && !hits.length" class="none muted" role="status">{{ t('search.none') }}</div>
      <div v-else-if="hits.length" ref="listEl" id="search-hits" class="hits" role="listbox">
        <button
          v-for="(h, i) in hits"
          :key="h.cue.id + h.list.id"
          :id="'search-hit-' + i"
          class="hit"
          role="option"
          tabindex="-1"
          :aria-selected="i === active"
          :class="{ on: i === active }"
          @mousemove="active = i"
          @click="choose(h, $event.ctrlKey || $event.metaKey)"
        >
          <span class="num mono">{{ h.cue.number || '—' }}</span>
          <span class="icon" :title="cueTypeLabel(h.cue.type)"><CueTypeIcon :type="h.cue.type" /></span>
          <span class="name">
            {{ h.cue.name || cueTypeLabel(h.cue.type) }}
            <span v-if="detail(h)" class="muted detail">· {{ detail(h) }}</span>
          </span>
          <span class="list muted">{{ h.list.name }}</span>
        </button>
      </div>
      <div class="hint muted">{{ t('search.hint') }}</div>
    </div>
  </div>
</template>

<style scoped>
.bg {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.4);
  z-index: 50;
  display: flex;
  justify-content: center;
  align-items: flex-start;
  padding: 70px 16px 16px;
}
.palette {
  width: 560px;
  max-width: 100%;
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 10px;
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.5);
}
input {
  font-size: 15px;
  padding: 8px 10px;
}
.hits {
  max-height: 50vh;
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.hit {
  display: grid;
  grid-template-columns: 56px 22px 1fr auto;
  align-items: center;
  gap: 6px;
  text-align: left;
  background: transparent;
  border: none;
  border-radius: 6px;
  padding: 6px 8px;
}
.hit.on {
  background: rgba(0, 144, 255, 0.2);
}
.name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.detail,
.list,
.hint,
.none {
  font-size: 12px;
}
.list {
  max-width: 140px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.none {
  padding: 6px 8px;
}
.hint {
  font-size: 11px;
  padding: 0 2px;
}
</style>
