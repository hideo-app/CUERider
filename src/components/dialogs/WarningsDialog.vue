<script setup lang="ts">
import { computed } from 'vue'
import { CircleX, Flag } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { t } from '../../i18n'
import Modal from './Modal.vue'
import { isTauri } from '../../platform'

const emit = defineEmits<{ close: []; relink: [] }>()
const show = useShowStore()

const rows = computed(() => {
  const out: { id: string; list: string; label: string; issues: string[]; flagged: boolean }[] = []
  for (const c of show.allCues) {
    const issues = show.issues.get(c.id)
    if (!issues?.length && !c.flagged) continue
    out.push({
      id: c.id,
      list: show.listOfCue(c.id)?.name ?? '',
      label: `${c.number ? c.number + ' · ' : ''}${c.name} (${cueTypeLabel(c.type)})`,
      issues: (issues ?? []).map((i) => t(i.key, i.params)),
      flagged: c.flagged,
    })
  }
  return out
})

function reveal(id: string) {
  const l = show.listOfCue(id)
  if (l) show.setActiveList(l.id)
  show.select(id)
  emit('close')
}
</script>

<template>
  <Modal :title="t('warn.title')" :width="560" @close="emit('close')">
    <p v-if="!rows.length" class="muted">{{ t('warn.none') }}</p>
    <div
      v-for="r in rows"
      :key="r.id"
      class="row"
      role="button"
      tabindex="0"
      @click="reveal(r.id)"
      @keydown.enter.prevent="reveal(r.id)"
      @keydown.space.prevent.stop="reveal(r.id)"
    >
      <div class="head">
        <span class="list muted">{{ r.list }}</span>
        <span class="label">{{ r.label }}</span>
        <span v-if="r.flagged" :title="t('insp.flagged')"><Flag class="flag" :size="14" role="img" aria-hidden="false" :aria-label="t('insp.flagged')" /></span>
      </div>
      <div v-for="(i, k) in r.issues" :key="k" class="issue"><CircleX :size="13" /> {{ i }}</div>
    </div>
    <template #actions>
      <button v-if="isTauri && show.missingFiles.size" @click="emit('relink')">{{ t('relink.open') }}</button>
      <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.row {
  padding: 8px 10px;
  border: 1px solid var(--line);
  border-radius: 6px;
  margin-bottom: 6px;
  cursor: pointer;
}
.row:hover {
  background: var(--bg-3);
}
.head {
  display: flex;
  gap: 8px;
  align-items: center;
}
.label {
  flex: 1;
  font-weight: 600;
}
.list {
  font-size: 11px;
}
.flag {
  color: var(--warn);
}
.issue {
  color: #ffb3b5;
  font-size: 12px;
  margin-top: 3px;
}
</style>
