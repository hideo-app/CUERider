<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { groupsOf } from '../../model/clipboard'
import { t, type MessageKey } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()
const transport = useTransportStore()

/** the groups ticked last time, remembered on this computer */
const KEY = 'cuerider.pasteProps'
function loadChoice(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? '[]')
    return Array.isArray(v) ? v : []
  } catch {
    return []
  }
}

const source = computed(() => show.clipboard[0] ?? null)
const groups = computed(() => (source.value ? groupsOf(source.value) : []))
const chosen = ref(new Set(loadChoice()))
watch(
  chosen,
  (v) => {
    try {
      localStorage.setItem(KEY, JSON.stringify([...v]))
    } catch {
      /* private mode */
    }
  },
  // toggles assign a new Set: no deep watch needed
)

function toggle(key: string, on: boolean) {
  const s = new Set(chosen.value)
  if (on) s.add(key)
  else s.delete(key)
  chosen.value = s
}
const setAll = (on: boolean) => (chosen.value = new Set(on ? groups.value.map((g) => g.key) : []))
const picked = computed(() => groups.value.filter((g) => chosen.value.has(g.key)).map((g) => g.key))

function apply() {
  const n = show.pastePropertiesToSelected(picked.value)
  transport.notify(n ? t('clip.pastePropsDone', { n }) : t('clip.pastePropsNothing'), 'info')
  emit('close')
}
</script>

<template>
  <Modal :title="t('clip.pastePropsTitle')" @close="emit('close')">
    <p v-if="!source" class="muted">{{ t('clip.pastePropsEmpty') }}</p>
    <template v-else>
      <p class="from">
        {{ t('clip.pastePropsFrom', { name: source.name || cueTypeLabel(source.type), n: show.selectedIds.length }) }}
      </p>
      <div class="quick">
        <button class="link" @click="setAll(true)">{{ t('clip.all') }}</button>
        <button class="link" @click="setAll(false)">{{ t('clip.none') }}</button>
      </div>
      <div class="groups">
        <label v-for="g in groups" :key="g.key" class="check">
          <input type="checkbox" :checked="chosen.has(g.key)" @change="toggle(g.key, ($event.target as HTMLInputElement).checked)" />
          {{ t(`props.${g.key}` as MessageKey) }}
        </label>
      </div>
    </template>
    <template #actions>
      <button @click="emit('close')">{{ t('common.cancel') }}</button>
      <button class="primary" :disabled="!source || !picked.length || !show.selectedIds.length" @click="apply">{{ t('clip.pastePropsApply') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.from {
  margin: 0 0 6px;
}
.quick {
  display: flex;
  gap: 10px;
  margin-bottom: 6px;
}
.link {
  background: none;
  border: none;
  padding: 0;
  color: var(--accent, #4aa3ff);
  cursor: pointer;
  font-size: 12px;
}
.groups {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 6px 16px;
}
.check {
  display: flex;
  align-items: center;
  gap: 6px;
}
</style>
