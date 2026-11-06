<script setup lang="ts">
import { nextTick, ref } from 'vue'
import { LayoutGrid, List, Plus, X } from 'lucide-vue-next'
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

// ---------- drag to reorder (pointer based: HTML5 DnD conflicts with OS file drop in WebView2) ----------
const nav = ref<HTMLElement>()
/** tab being dragged and the position it would land at (index before the move) */
const dragId = ref<string | null>(null)
const dropIndex = ref<number | null>(null)
/** a drag just ended: the click that follows must not switch tabs */
let suppressClick = false

function onTabDown(e: MouseEvent, id: string) {
  if (e.button !== 0 || !show.canEdit || renaming.value) return
  if ((e.target as HTMLElement).closest('button, input')) return
  const sx = e.clientX
  const move = (ev: MouseEvent) => {
    if (!dragId.value) {
      if (Math.abs(ev.clientX - sx) < 5) return
      dragId.value = id
    }
    dropIndex.value = indexAt(ev.clientX)
  }
  const up = () => {
    window.removeEventListener('mousemove', move)
    window.removeEventListener('mouseup', up)
    if (dragId.value && dropIndex.value !== null) {
      show.moveList(dragId.value, dropIndex.value)
      suppressClick = true
      setTimeout(() => (suppressClick = false), 0)
    }
    dragId.value = null
    dropIndex.value = null
  }
  window.addEventListener('mousemove', move)
  window.addEventListener('mouseup', up)
}

/** insertion index for a pointer x: before the first tab whose middle is to the right */
function indexAt(x: number): number {
  const tabs = [...(nav.value?.querySelectorAll<HTMLElement>('.tab') ?? [])]
  const i = tabs.findIndex((el) => {
    const r = el.getBoundingClientRect()
    return x < r.left + r.width / 2
  })
  return i < 0 ? tabs.length : i
}

function onTabClick(id: string) {
  if (!suppressClick) show.setActiveList(id)
}
</script>

<template>
  <nav ref="nav" class="tabs" :class="{ dragging: !!dragId }">
    <div
      v-for="(l, i) in show.lists"
      :key="l.id"
      class="tab"
      :class="{
        on: l.id === show.activeList.id,
        cart: l.kind === 'cart',
        moving: dragId === l.id,
        'drop-before': dragId && dropIndex === i,
        'drop-after': dragId && dropIndex === show.lists.length && i === show.lists.length - 1,
      }"
      @mousedown="onTabDown($event, l.id)"
      @click="onTabClick(l.id)"
      @dblclick="startRename(l.id, l.name)"
      :title="t(l.kind === 'cart' ? 'tabs.cartTitle' : 'tabs.listTitle')"
    >
      <component :is="l.kind === 'cart' ? LayoutGrid : List" class="ico" :size="14" />
      <input v-if="renaming === l.id" ref="input" v-model="draft" @blur="commit" @keydown.enter="commit" @keydown.esc="renaming = null" @click.stop />
      <span v-else>{{ l.name }}</span>
      <template v-if="l.id === show.activeList.id && show.canEdit">
        <button v-if="show.lists.length > 1" class="mini" @click.stop="show.deleteList(l.id)" :title="t('tabs.delete')"><X :size="13" /></button>
      </template>
    </div>
    <template v-if="show.canEdit">
      <button class="add" @click="show.addList('list')" :title="t('tabs.addList')"><Plus :size="13" /> {{ t('tabs.list') }}</button>
      <button class="add" @click="show.addList('cart')" :title="t('tabs.addCart')"><Plus :size="13" /> {{ t('tabs.cart') }}</button>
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
.tab {
  position: relative;
  user-select: none;
}
.tabs.dragging .tab {
  cursor: grabbing;
}
.tab.moving {
  opacity: 0.5;
}
/* where the dragged tab will land */
.tab.drop-before::before,
.tab.drop-after::after {
  content: '';
  position: absolute;
  top: 2px;
  bottom: 0;
  width: 3px;
  border-radius: 2px;
  background: var(--accent);
}
.tab.drop-before::before {
  left: -3px;
}
.tab.drop-after::after {
  right: -3px;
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
