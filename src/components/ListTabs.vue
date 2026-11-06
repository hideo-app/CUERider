<script setup lang="ts">
import { nextTick, ref } from 'vue'
import { useShowStore } from '../stores/show'
import { t } from '../i18n'

const show = useShowStore()
const renaming = ref<string | null>(null)
const draft = ref('')
const input = ref<HTMLInputElement[]>()

async function startRename(id: string, name: string) {
  if (!show.canEdit) return
  renaming.value = id
  draft.value = name
  await nextTick()
  input.value?.[0]?.select()
}

function commit() {
  if (renaming.value && draft.value.trim()) show.renameList(renaming.value, draft.value.trim())
  renaming.value = null
}
</script>

<template>
  <nav class="tabs">
    <div
      v-for="l in show.lists"
      :key="l.id"
      class="tab"
      :class="{ on: l.id === show.activeList.id, cart: l.kind === 'cart' }"
      @click="show.setActiveList(l.id)"
      @dblclick="startRename(l.id, l.name)"
      :title="t(l.kind === 'cart' ? 'tabs.cartTitle' : 'tabs.listTitle')"
    >
      <span class="ico">{{ l.kind === 'cart' ? '▦' : '☰' }}</span>
      <input v-if="renaming === l.id" ref="input" v-model="draft" @blur="commit" @keydown.enter="commit" @keydown.esc="renaming = null" @click.stop />
      <span v-else>{{ l.name }}</span>
      <template v-if="l.id === show.activeList.id && show.canEdit">
        <button class="mini" @click.stop="show.moveList(l.id, -1)" :title="t('tabs.moveLeft')">‹</button>
        <button class="mini" @click.stop="show.moveList(l.id, 1)" :title="t('tabs.moveRight')">›</button>
        <button v-if="show.lists.length > 1" class="mini" @click.stop="show.deleteList(l.id)" :title="t('tabs.delete')">×</button>
      </template>
    </div>
    <template v-if="show.canEdit">
      <button class="add" @click="show.addList('list')" :title="t('tabs.addList')">＋ {{ t('tabs.list') }}</button>
      <button class="add" @click="show.addList('cart')" :title="t('tabs.addCart')">＋ {{ t('tabs.cart') }}</button>
    </template>
  </nav>
</template>

<style scoped>
.tabs {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  overflow-x: auto;
  min-height: 30px;
}
.tab {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 10px;
  border: 1px solid var(--line);
  border-bottom: none;
  border-radius: 8px 8px 0 0;
  background: var(--bg);
  color: var(--text-2);
  cursor: pointer;
  white-space: nowrap;
}
.tab.on {
  background: var(--bg-2);
  color: var(--text);
  font-weight: 600;
}
.tab.cart .ico {
  color: #b48cf2;
}
.ico {
  color: var(--accent);
}
.tab input {
  width: 130px;
  padding: 1px 4px;
}
.mini {
  padding: 0 5px;
  font-size: 12px;
  border: none;
  background: none;
  color: var(--text-3);
}
.mini:hover {
  color: var(--text);
}
.add {
  margin-left: 6px;
  margin-bottom: 3px;
  padding: 2px 8px;
  font-size: 12px;
  color: var(--text-2);
}
</style>
